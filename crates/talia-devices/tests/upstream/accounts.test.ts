// Records what upstream asks of Expo and of a Simlock gateway when a panel
// checks a credential, for tests/it/accounts.rs. record-accounts.sh copies this
// file into a private upstream checkout and runs it there. Nothing is sent: the
// HTTP client is the fake below, which notes each request and answers it.
import { it } from "@effect/vitest";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as Effect from "effect/Effect";
import * as Redacted from "effect/Redacted";
import * as HttpClient from "effect/http/HttpClient";
import * as HttpClientError from "effect/http/HttpClientError";
import * as HttpClientResponse from "effect/http/HttpClientResponse";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { makeExpoApi, resolveExpoCredential } from "./ExpoApi.ts";
import * as SimlockDeviceHost from "./SimlockDeviceHost.ts";

interface Answer {
  readonly status?: number;
  readonly body?: string;
  /** No answer at all. */
  readonly unreachable?: boolean;
}

interface Sent {
  method: string;
  url: string;
  headers: Record<string, string>;
  body: unknown;
}

const fake = (answer: Answer, sent: Array<Sent>) =>
  HttpClient.make((request) =>
    Effect.suspend(() => {
      const body = request.body;
      sent.push({
        method: request.method,
        url: request.url,
        headers: { ...request.headers },
        body:
          body._tag === "Uint8Array" ? JSON.parse(new TextDecoder().decode(body.body)) : null,
      });
      if (answer.unreachable)
        return Effect.fail(
          new HttpClientError.HttpClientError({
            reason: new HttpClientError.TransportError({ request }),
          }),
        );
      return Effect.succeed(
        HttpClientResponse.fromWeb(
          request,
          new Response(answer.body ?? "", {
            status: answer.status ?? 200,
            headers: { "content-type": "application/json" },
          }),
        ),
      );
    }),
  );

const account = (name: string, apps: ReadonlyArray<{ id: string; fullName: string }>) => ({
  name,
  appsPaginated: { edges: apps.map((node) => ({ node })) },
});

const json = (value: unknown) => JSON.stringify(value);

const user = json({
  data: {
    meActor: {
      __typename: "User",
      username: "ada",
      accounts: [
        account("ada", [{ id: "app-1", fullName: "@ada/one" }]),
        account("team", [{ id: "app-2", fullName: "@team/two" }]),
      ],
    },
  },
});

const gqlError = (message: string, extensions?: Record<string, unknown>) => ({
  message,
  ...(extensions ? { extensions } : {}),
});

const viewerCases: ReadonlyArray<{ name: string; answer: Answer }> = [
  { name: "user", answer: { body: user } },
  {
    name: "sso user",
    answer: { body: json({ data: { meActor: { __typename: "SSOUser", username: "sso", accounts: [] } } }) },
  },
  {
    name: "robot",
    answer: { body: json({ data: { meActor: { __typename: "Robot", firstName: "Builder", accounts: [] } } }) },
  },
  {
    name: "nameless robot",
    answer: { body: json({ data: { meActor: { __typename: "Robot", firstName: null, accounts: [] } } }) },
  },
  { name: "no actor", answer: { body: json({ data: { meActor: null } }) } },
  { name: "not json", answer: { body: "<html>" } },
  { name: "another shape", answer: { body: json({ data: { meActor: { accounts: 3 } } }) } },
  { name: "unreachable", answer: { unreachable: true } },
  { name: "401", answer: { status: 401, body: "no" } },
  { name: "403", answer: { status: 403, body: json({ errors: [gqlError("go away")] }) } },
  { name: "404", answer: { status: 404, body: "" } },
  { name: "429", answer: { status: 429, body: json({ errors: [gqlError("slow down", { errorType: "USER" })] }) } },
  { name: "500", answer: { status: 500, body: "boom" } },
  {
    name: "user error",
    answer: { body: json({ data: null, errors: [gqlError("No such account", { errorType: "USER" })] }) },
  },
  {
    name: "user error without data",
    answer: { body: json({ errors: [gqlError("No such account", { errorType: "USER" })] }) },
  },
  {
    name: "400 user error",
    answer: { status: 400, body: json({ errors: [gqlError("bad", { errorType: "USER" })] }) },
  },
  {
    name: "400 internal",
    answer: { status: 400, body: json({ errors: [gqlError("bad", { errorCode: "INTERNAL_SERVER_ERROR" })] }) },
  },
  {
    name: "server fault",
    answer: { body: json({ data: null, errors: [gqlError("Expo broke", { isTransient: true })] }) },
  },
  {
    name: "errors without extensions",
    answer: { body: json({ errors: [gqlError("first"), gqlError("second")] }) },
  },
];

/** What `DeviceService.easAccount` tells the browser about an Expo error. */
const reason = (error: { _tag: string; status?: number; rejected?: boolean; message: string }) =>
  error._tag === "ExpoApiError"
    ? error.status === 401 || error.status === 403
      ? `Expo rejected the credential (HTTP ${error.status}).`
      : error.rejected
        ? "Expo refused the account check."
        : "Could not complete the Expo account check."
    : error.message;

const credentialCases: ReadonlyArray<{
  name: string;
  saved: string;
  env?: string;
  state?: string;
}> = [
  { name: "saved", saved: "  saved-token  ", env: "env-token", state: json({ auth: { sessionSecret: "s" } }) },
  { name: "env", saved: " ", env: " env-token ", state: json({ auth: { sessionSecret: "s" } }) },
  { name: "eas login", saved: "", env: "  ", state: json({ auth: { sessionSecret: ' {"id":"s"} ' } }) },
  { name: "signed out", saved: "", state: json({ auth: null }) },
  { name: "empty secret", saved: "", state: json({ auth: { sessionSecret: " " } }) },
  { name: "broken state", saved: "", state: "{" },
  { name: "no state", saved: "" },
  { name: "unusable saved", saved: "two words" },
  { name: "unusable env", saved: "", env: "line\nbreak" },
  { name: "unusable session", saved: "", state: json({ auth: { sessionSecret: "é" } }) },
];

const gateway = "http://gateway.example:4700";
const machine = {
  AGENT_DEVICE_DAEMON_BASE_URL: " http://gateway.example:4700/v1/agent-device/ ",
  AGENT_DEVICE_DAEMON_AUTH_TOKEN: " machine-token ",
};

const environments: ReadonlyArray<Record<string, string>> = [
  machine,
  {},
  { ...machine, AGENT_DEVICE_DAEMON_AUTH_TOKEN: " " },
  { ...machine, AGENT_DEVICE_DAEMON_BASE_URL: "http://gateway.example:4700" },
  { ...machine, AGENT_DEVICE_DAEMON_BASE_URL: "nonsense/v1/agent-device" },
  { ...machine, AGENT_DEVICE_DAEMON_BASE_URL: "https://Gateway.Example:443/base/v1/agent-device" },
];

const tokenCases: ReadonlyArray<{
  url: string;
  saved?: { gatewayUrl: string; agentToken: string };
  env: number;
}> = [
  { url: gateway, env: 0 },
  { url: `${gateway}/other/path`, env: 0 },
  { url: "http://GATEWAY.example:4700", env: 0 },
  { url: "http://gateway.example:4701", env: 0 },
  { url: "https://gateway.example:4700", env: 0 },
  { url: "http://gateway.example.evil:4700", env: 0 },
  { url: "http://gateway.example:4700@evil.example", env: 0 },
  { url: "gateway.example:4700", env: 0 },
  { url: "not a url", env: 0 },
  { url: gateway, env: 1 },
  { url: gateway, env: 2 },
  { url: gateway, env: 3 },
  { url: "https://gateway.example", env: 5 },
  { url: gateway, saved: { gatewayUrl: `${gateway}/`, agentToken: "saved-token" }, env: 0 },
  { url: gateway, saved: { gatewayUrl: "http://elsewhere.example", agentToken: "saved-token" }, env: 0 },
  { url: gateway, saved: { gatewayUrl: gateway, agentToken: "" }, env: 0 },
  { url: "http://elsewhere.example", saved: { gatewayUrl: gateway, agentToken: "saved-token" }, env: 0 },
  { url: "not a url", saved: { gatewayUrl: "not a url", agentToken: "saved-token" }, env: 1 },
];

const identityCases: ReadonlyArray<{ name: string; answer: Answer }> = [
  { name: "agent", answer: { body: json({ name: "laptop", role: "agent", more: 1 }) } },
  { name: "admin", answer: { body: json({ name: "root", role: "admin" }) } },
  { name: "401", answer: { status: 401 } },
  { name: "403", answer: { status: 403 } },
  { name: "404", answer: { status: 404 } },
  { name: "500", answer: { status: 500 } },
  { name: "not json", answer: { body: "<html>" } },
  { name: "another shape", answer: { body: json({ name: "x" }) } },
  { name: "unreachable", answer: { unreachable: true } },
];

it.effect("records what upstream asks of Expo and a Simlock gateway", () =>
  Effect.gen(function* () {
    const home = NodeFS.mkdtempSync(NodePath.join(process.env.TMPDIR!, "expo-"));
    const credentials = [];
    for (const item of credentialCases) {
      const own = NodePath.join(home, String(credentials.length));
      NodeFS.mkdirSync(NodePath.join(own, ".expo"), { recursive: true });
      if (item.state !== undefined)
        NodeFS.writeFileSync(NodePath.join(own, ".expo", "state.json"), item.state);
      const result = yield* resolveExpoCredential(item.saved).pipe(
        Effect.map((found) => ({
          source: found.source,
          header: found.header.name,
          value: Redacted.value(found.header.value),
        })),
        Effect.catch((error) => Effect.succeed({ error: error.message })),
        Effect.provideService(HostProcess.Environment, item.env ? { EXPO_TOKEN: item.env } : {}),
        Effect.provideService(HostProcess.HomeDirectory, own),
      );
      credentials.push({ ...item, result });
    }

    const credential = {
      source: "settings" as const,
      header: { name: "authorization" as const, value: Redacted.make("Bearer saved-token") },
    };
    const viewer = [];
    for (const item of viewerCases) {
      const sent: Array<Sent> = [];
      const result = yield* makeExpoApi(fake(item.answer, sent), credential).viewer.pipe(
        Effect.map((found) => ({
          account: { signedInAs: found.name, credentialSource: "settings", apps: found.apps },
        })),
        Effect.catch((error) =>
          Effect.succeed({ reason: reason(error), detail: error.detail ?? null }),
        ),
      );
      viewer.push({ ...item, sent, result });
    }

    const tokens = [];
    for (const item of tokenCases) {
      const found = yield* SimlockDeviceHost.resolveSimlockToken(
        { read: () => Effect.succeed([]), label: (id: string) => Effect.succeed(id) } as never,
        item.url,
        item.saved as never,
        environments[item.env]!,
      );
      tokens.push({
        ...item,
        machine: SimlockDeviceHost.machineSimlockToken(environments[item.env]!),
        found,
      });
    }

    const identity = [];
    for (const item of identityCases) {
      const sent: Array<Sent> = [];
      const result = yield* SimlockDeviceHost.simlockIdentity(`${gateway}/`, "agent-token").pipe(
        Effect.map((found) => ({ identity: found })),
        Effect.catch((cause) =>
          Effect.succeed({
            reason: SimlockDeviceHost.describeGatewayFailure(cause, gateway, "this machine"),
          }),
        ),
        Effect.provideService(HttpClient.HttpClient, fake(item.answer, sent)),
      );
      identity.push({ ...item, sent, result });
    }

    NodeFS.writeFileSync(
      process.env.TALIA_OUT!,
      `${JSON.stringify({ credentials, viewer, environments, tokens, identity }, null, 2)}\n`,
    );
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
);
