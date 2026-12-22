// Drives upstream's own `CodexChatGptAuth.ts` against a scripted sign-in on this
// machine and writes down, per step, what came of it, the states a client saw,
// what the sign-in was asked and what was saved. Run by regenerate.sh.
//
// A step is `[what, ...arguments]`; `tests/it/chatgpt.rs` runs the same steps
// against a sign-in of its own. `there` in front of a step is about the server
// that a login is handed to.
import * as NodeCryptoApi from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeHttp from "node:http";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import { EnvironmentId, ProviderInstanceId, ProviderSetupError } from "@t3tools/contracts";
import { providerAuthReturnUrl } from "@t3tools/shared/providerAuthReturnUrl";
import { codexCallbackUrl } from "@t3tools/shared/codexAuthHandoff";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import { TestClock } from "effect/testing";
import { FetchHttpClient } from "effect/http";

import * as ServerSecretStore from "./src/auth/ServerSecretStore.ts";
import * as ServerEnvironment from "./src/environment/ServerEnvironment.ts";
import { makeCodexChatGptAuth } from "./src/provider/CodexChatGptAuth.ts";
import { subscribeChatGptHandoff } from "./src/provider/CodexChatGptHandoff.ts";

const [out] = process.argv.slice(2);
const instanceId = ProviderInstanceId.make("codex-work");
const environmentId = EnvironmentId.make("6f0a5a1e-0000-4000-8000-000000000001");
const issuer = "https://auth.test";
const all = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const back = "http://localhost:7001/settings/agents?instanceId=codex-work&token=x#there";
const minute = 60_000;
const other = "chatgpt-change-account";
const saved = (client) => `chatgpt-profile:${client}`;

const b64 = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
const pair = NodeCryptoApi.generateKeyPairSync("rsa", { modulusLength: 2048 });
const publicKey = { ...pair.publicKey.export({ format: "jwk" }), kid: "main", alg: "RS256", use: "sig" };
const sign = (claims, header = {}) => {
  const text = `${b64({ alg: "RS256", kid: "main", ...header })}.${b64(claims)}`;
  const signature = NodeCryptoApi.sign("sha256", Buffer.from(text), pair.privateKey);
  return `${text}.${signature.toString("base64url")}`;
};
const claims = {
  iss: issuer,
  aud: "oaiapp_moved",
  sub: "user-moved",
  email: "moved@example.test",
  exp: 4_102_444_800,
};
const good = sign(claims);
// Whether they hold depends on the key above, so they are written down too.
const tokens = {
  good,
  "no email": sign({ ...claims, email: undefined }),
  "a list of audiences": sign({ ...claims, aud: ["another", "oaiapp_moved"] }),
  "another subject": sign({ ...claims, sub: "user-else" }),
  "another audience": sign({ ...claims, aud: "oaiapp_else" }),
  "another issuer": sign({ ...claims, iss: "https://else.test" }),
  expired: sign({ ...claims, exp: -10 }),
  "just expired": sign({ ...claims, exp: -4 }),
  "without an end": sign({ ...claims, exp: undefined }),
  "not yet": sign({ ...claims, nbf: 60 }),
  "nearly now": sign({ ...claims, nbf: 4 }),
  "an unknown key": sign(claims, { kid: "gone" }),
  "no key named": sign(claims, { kid: undefined }),
  "another algorithm": sign(claims, { alg: "HS256" }),
  "no signature": `${b64({ alg: "none" })}.${b64(claims)}.`,
  "changed claims": good.replace(/\.[^.]+\./, `.${b64({ ...claims, exp: 4_102_444_801 })}.`),
  "not a token": "abc",
};
const moved = (token = "good", registration = {}, credentials = {}) => [
  "import",
  token,
  registration,
  credentials,
];

// A field that is not there at all.
const absent = "absent";
const without = (fields) =>
  Object.fromEntries(
    Object.entries(fields).map(([name, value]) => [name, value === absent ? undefined : value]),
  );

const cases = {
  "the first sign-in": [
    ["access"],
    ["start", null, null, back],
    ["return", { state: "stray" }],
    ["return", { path: "/elsewhere" }],
    ["return", { code: "" }],
    ["return", {}],
    ["return", {}],
    ["records"],
    ["access"],
    ["start", null, "server"],
    ["return", { client_id: null }],
    ["restart"],
  ],
  "the address pasted from the client's browser": [
    ["start", "chatgpt", "client", back],
    ["paste", { state: "stray" }],
    ["paste", { origin: "http://localhost:1" }],
    ["paste", { client_id: "someone" }],
    ["paste", {}],
    ["records"],
    ["start", "chatgpt", "client"],
    ["cancel"],
  ],
  "pasted although the browser came back": [
    ["start", "chatgpt", "server", "https://elsewhere.test/welcome"],
    ["paste", {}],
  ],
  "declined, and an error": [
    ["start", null, "server", back],
    ["return", { code: null, error: "access_denied" }],
    ["start", null, "server", "http://127.0.0.1:7001/welcome?a=b#agents:codex"],
    ["return", { code: null, error: "server_error" }],
    ["records"],
  ],
  "no client named": [["start", null, "server"], ["return", { client_id: null }], ["records"]],
  "another client than asked for": [
    ["start", null, "server"],
    ["return", {}],
    ["start", null, "server"],
    ["return", { client_id: "oaiapp_else" }],
    ["records"],
  ],
  "a code that is too old leaves a registration": [
    ["server", { codeError: "invalid_grant" }],
    ["start", null, "server"],
    ["return", {}],
    ["records"],
    ["remove", saved("oaiapp_gone")],
    ["remove", "chatgpt"],
    ["remove", saved("oaiapp_first")],
    ["records"],
  ],
  "a registration that is not finished, beside others": [
    ["start", null, "server"],
    ["return", {}],
    ["server", { codeError: "invalid_grant" }],
    ["start", other, "server"],
    ["return", { client_id: "oaiapp_second" }],
    ["remove", saved("oaiapp_first")],
    ["remove", saved("oaiapp_second")],
    ["records"],
  ],
  "the tokens are refused": [
    ...["invalid_client", "temporarily_unavailable", "access_denied", "something"].flatMap(
      (codeError) => [["server", { codeError }], ["start", null, "server"], ["return", {}]],
    ),
    ["server", { codeError: undefined, status: 503 }],
    ["start", null, "server"],
    ["return", {}],
    ["server", { status: 404 }],
    ["start", null, "server"],
    ["return", {}],
    ["records"],
  ],
  "tokens that are not right": [
    ...[
      { access_token: "" },
      { expires_in: 0 },
      { expires_in: 1.5 },
      { scope: null },
      { id_token: null },
      { id_token: absent },
      { id_token: "" },
      { refresh_token: null },
      { earliest_refresh_at: null },
      { token_type: "DPoP" },
      { refresh_token: "" },
      { earliest_refresh_at: true },
    ].flatMap((answer) => [["server", { answer }], ["start", null, "server"], ["return", {}]]),
    ["records"],
  ],
  "an identity that is not right": [
    ...[{ nonce: "else" }, { iss: "https://else.test" }, { aud: "oaiapp_else" }, { exp: -60 }].flatMap(
      (claims) => [["server", { claims }], ["start", null, "server"], ["return", {}]],
    ),
    ["records"],
  ],
  "an account without an email or a refresh token": [
    ["server", { claims: { email: absent }, answer: { refresh_token: absent } }],
    ["start", null, "server"],
    ["return", {}],
    ["records"],
    ["advance", 58 * minute],
    ["access"],
    ["advance", 2 * minute],
    ["access"],
    ["records"],
  ],
  "sharing is not allowed": [
    ["server", { scope: "openid profile email" }],
    ["start", null, "server"],
    ["return", {}],
    ["records"],
    ["access"],
    ["server", { scope: all }],
    ["start", null, "server"],
    ["return", {}],
    ["access"],
  ],
  "sharing is not allowed for a second account": [
    ["start", null, "server"],
    ["return", {}],
    ["server", { scope: "openid", claims: { sub: "user-2", email: "2@example.test" } }],
    ["start", other, "server"],
    ["return", { client_id: "oaiapp_second" }],
    ["records"],
    ["access"],
    ["start", saved("oaiapp_second"), "server"],
    ["cancel"],
  ],
  "a second account and back": [
    ["start", null, "server"],
    ["return", {}],
    ["server", { claims: { sub: "user-2", email: "2@example.test" } }],
    ["start", other, "server"],
    ["return", { client_id: "oaiapp_second" }],
    ["records"],
    ["server", { claims: {} }],
    ["start", saved("oaiapp_first"), "server"],
    ["return", {}],
    ["logout"],
    ["records"],
    ["start", saved("oaiapp_gone"), "server"],
  ],
  "another person signs in with a saved account": [
    ["start", null, "server"],
    ["return", {}],
    ["server", { claims: { sub: "user-2" } }],
    ["start", null, "server"],
    ["return", {}],
    ["start", other, "server"],
    ["return", { client_id: "oaiapp_first" }],
    ["records"],
  ],
  "tokens are renewed": [
    ["start", null, "server"],
    ["return", {}],
    ["advance", 57 * minute - 1],
    ["access"],
    ["advance", 1],
    ["access"],
    ["access"],
    ["records"],
    ["advance", 58 * minute],
    ["server", { refreshError: "temporarily_unavailable", status: 503 }],
    ["access"],
    ["advance", 2 * minute],
    ["access"],
    ["server", { refreshError: undefined, status: undefined }],
    ["access"],
    ["advance", 58 * minute],
    ["server", { answer: { refresh_token: null } }],
    ["access"],
    ["server", { answer: { refresh_token: absent } }],
    ["access"],
    ["server", { answer: { token_type: "mac" } }],
    ["access"],
    ["server", { answer: {}, scope: "openid" }],
    ["access"],
    ["records"],
  ],
  "a renewal that has to wait": [
    ["server", { answer: { earliest_refresh_at: 3_590 } }],
    ["start", null, "server"],
    ["return", {}],
    ["advance", 58 * minute],
    ["access"],
    ["server", { answer: { earliest_refresh_at: "1970-01-01T01:59:30Z" } }],
    ["advance", minute + 55_000],
    ["access"],
    ["records"],
    ["advance", 60 * minute],
    ["access"],
  ],
  ...Object.fromEntries(
    ["invalid_grant", "refresh_token_reused", "invalid_client", "invalid_request"].map(
      (refreshError) => [
        `a renewal is refused: ${refreshError}`,
        [
          ["start", null, "server"],
          ["return", {}],
          ["advance", 58 * minute],
          ["server", { refreshError }],
          ["access"],
          ["records"],
        ],
      ],
    ),
  ),
  "signed out, and signed in again": [
    ["logout"],
    ["start", null, "server"],
    ["return", {}],
    ["logout"],
    ["records"],
    ["start", null, "server"],
    ["return", {}],
    ["server", { revocation: 400 }],
    ["logout"],
    ["records"],
  ],
  "signed out while a sign-in waits": [["start", null, "server"], ["logout"], ["records"]],
  "the sign-in cannot be reached": [
    ["server", { discovery: 503 }],
    ["start", null, "server"],
    ["access"],
    ["server", { discovery: 404 }],
    ["start", null, "server"],
    ["server", { discovery: undefined }],
    ["start", null, "server"],
    ["server", { keys: 500 }],
    ["return", {}],
  ],
  "saved by an older version": [
    [
      "save",
      {
        clientId: "oaiapp_old",
        accessToken: "old",
        refreshToken: "old-refresh",
        expiresAt: 3_600_000,
        earliestRefreshAt: null,
        scopes: all.split(" "),
        subject: "user-1",
        email: "1@example.test",
      },
      { clientId: "oaiapp_old", redirectUri: "http://localhost:1455/auth/callback" },
    ],
    ["restart"],
    ["access"],
    ["start", null, "server"],
    ["return", { client_id: "oaiapp_new" }],
    ["records"],
    ["logout"],
    ["records"],
  ],
  "an old one is signed out": [
    [
      "save",
      {
        clientId: "oaiapp_old",
        accessToken: "old",
        refreshToken: null,
        expiresAt: 3_600_000,
        earliestRefreshAt: null,
        scopes: [],
        subject: "user-1",
        email: null,
      },
      { clientId: "oaiapp_old" },
    ],
    ["access"],
    ["logout"],
    ["records"],
    ["start", null, "server"],
    ["return", {}],
  ],
  "what is saved is broken": [
    ["save", { sessions: 1 }, { profiles: [{ clientId: "else" }], lastClientId: null }],
    ["restart"],
    ["access"],
    ["start", null, "server"],
    ["logout"],
    ["reconnect", "chatgpt"],
  ],
  "what another server needs": [
    ["reconnect", "chatgpt"],
    ["reconnect", other],
    ["reconnect", saved("oaiapp_first")],
    ["export"],
    ["start", null, "server"],
    ["return", {}],
    ["reconnect", "chatgpt"],
    ["reconnect", saved("oaiapp_first")],
    ["reconnect", other],
    ["export"],
    ["logout"],
    ["reconnect", "chatgpt"],
    ["export"],
  ],
  "a login from another server": [
    ...Object.keys(tokens)
      .filter((name) => name !== "good" && name !== "no email")
      .map((name) => moved(name)),
    ["records"],
    moved("no email"),
    moved("no email", { email: null }, { email: null }),
    moved("good", { clientId: "oaiapp_else" }),
    moved("good", { subject: "user-else" }),
    moved("good", { email: "else@example.test" }),
    moved("good", {}, { subject: "user-else" }),
    moved("good", {}, { issuer: "https://else.test" }),
    moved("good", {}, { scopes: ["openid"] }),
    moved("good", {}, { expiresAt: 0 }),
    ["records"],
    moved(),
    ["records"],
    ["access"],
    ["logout"],
    ["save", null, { clientId: "oaiapp_moved", subject: "user-else" }],
    moved(),
    ["records"],
  ],
  "a login from another server during a sign-in": [
    ["start", null, "server"],
    ["return", {}],
    ["sessions", "fail"],
    moved(),
    ["start", null, "server"],
    ["records"],
    ["sessions", "end"],
    moved(),
    ["records"],
  ],
  "a sign-in for another server": [
    ["hand off", null, back],
    ["return", {}],
    ["records"],
    ["hand off", { clientId: "oaiapp_first", subject: "user-1", idTokenHint: "hint" }, back],
    ["return", {}],
    ["hand off", null, back],
    ["return", { code: null, error: "access_denied" }],
  ],
};

const answerTo = (response, status, body) => {
  response.writeHead(status, { "content-type": "application/json", connection: "close" });
  response.end(body === undefined ? "" : JSON.stringify(body));
};

const run = (steps) =>
  Effect.gen(function* () {
    // What the sign-in does, and what it was asked since the last step.
    let does = { scope: all, claims: {}, answer: {} };
    let asked = [];
    let authorization;
    let refreshes = 0;
    const server = yield* Effect.acquireRelease(
      Effect.promise(
        () =>
          new Promise((resolve) => {
            const server = NodeHttp.createServer(async (request, response) => {
              let text = "";
              for await (const chunk of request) text += chunk;
              const origin = `http://127.0.0.1:${server.address().port}`;
              const form = Object.fromEntries(new URLSearchParams(text));
              if (request.url !== "/discovery" || does.discovery)
                asked.push([request.url, ...(text ? [form] : [])]);
              switch (request.url) {
                case "/discovery":
                  return answerTo(response, does.discovery ?? 200, {
                    issuer,
                    authorization_endpoint: "https://auth.test/authorize",
                    token_endpoint: `${origin}/token`,
                    jwks_uri: `${origin}/keys`,
                    revocation_endpoint: `${origin}/revoke`,
                  });
                case "/keys":
                  return answerTo(response, does.keys ?? 200, { keys: [publicKey] });
                case "/revoke":
                  return answerTo(response, does.revocation ?? 200);
              }
              const renews = form.grant_type === "refresh_token";
              const error = renews ? does.refreshError : does.codeError;
              if (error || does.status)
                return answerTo(response, does.status ?? 400, error ? { error } : {});
              if (renews) refreshes += 1;
              else {
                const hash = NodeCryptoApi.createHash("sha256").update(form.code_verifier);
                const fits = hash.digest("base64url") === authorization.get("code_challenge");
                const same = form.redirect_uri === authorization.get("redirect_uri");
                form.code_verifier = fits ? "fits" : "does not fit";
                form.redirect_uri = same ? "same" : "another";
              }
              answerTo(response, 200, {
                access_token: `access-${refreshes}`,
                refresh_token: `refresh-${refreshes}`,
                token_type: "Bearer",
                expires_in: 3600,
                scope: does.scope,
                ...(renews
                  ? {}
                  : {
                      id_token: sign({
                        iss: issuer,
                        aud: form.client_id,
                        sub: "user-1",
                        email: "1@example.test",
                        exp: 4_102_444_800,
                        nonce: authorization.get("nonce"),
                        ...without(does.claims),
                      }),
                    }),
                ...without(does.answer),
              });
            });
            server.listen(0, "127.0.0.1", () => resolve(server));
          }),
      ),
      (server) =>
        Effect.promise(
          () =>
            new Promise((resolve) => {
              server.closeAllConnections();
              server.close(resolve);
            }),
        ),
    );
    const origin = `http://127.0.0.1:${server.address().port}`;
    const endpoints = { discoveryUrl: `${origin}/discovery`, resource: "https://api.test/v1" };

    const files = new Map();
    const secrets = ServerSecretStore.ServerSecretStore.of({
      get: (name) => Effect.sync(() => Option.fromUndefinedOr(files.get(name))),
      set: (name, bytes) => Effect.sync(() => void files.set(name, bytes)),
      remove: (name) => Effect.sync(() => void files.delete(name)),
    });
    const identity = ServerEnvironment.ServerEnvironmentIdentity.of({
      getEnvironmentId: Effect.succeed(environmentId),
    });

    // Without what differs from run to run.
    const plain = (value, key) => {
      if (Array.isArray(value)) return value.map((one) => plain(one));
      if (value !== null && typeof value === "object")
        return Object.fromEntries(Object.entries(value).map(([key, one]) => [key, plain(one, key)]));
      if (typeof value !== "string") return value;
      if (key === "flowId" || key === "id" && !value.includes("chatgpt")) return "flow";
      if (["idToken", "idTokenHint", "id_token_hint"].includes(key) && value.includes("."))
        return Object.values(tokens).includes(value) ? "the token given" : "a token";
      if (key === "url" || key === "authorizationUrl") {
        const url = new URL(value);
        const fields = Object.fromEntries(url.searchParams);
        for (const name of ["state", "nonce", "code_challenge"])
          fields[name] = `${fields[name].length} characters`;
        // Here the server goes by its own name.
        if (fields.agent_name_hint) fields.agent_name_hint = "talia";
        return { at: `${url.origin}${url.pathname}`, ...plain(fields) };
      }
      return value.replace(/(http:\/\/127\.0\.0\.1):\d+(?=\/auth)/g, "$1:PORT");
    };
    const outcome = (effect) =>
      effect.pipe(
        Effect.exit,
        Effect.map((exit) => {
          if (Exit.isSuccess(exit)) {
            const { methods: _, ...answer } = exit.value?.phase ? exit.value : { answer: exit.value };
            return plain(exit.value?.phase ? answer : (exit.value ?? null));
          }
          const { operation, detail } = Cause.squash(exit.cause);
          return { refused: operation, detail };
        }),
      );

    let states = [];
    let waitsFor;
    let methods = "";
    const short = (state) => {
      const plainly = plain(state);
      const told = JSON.stringify(plainly.methods);
      if (told !== undefined && told === methods) plainly.methods = "as before";
      else if (told !== undefined) methods = told;
      return plainly;
    };
    const heard = (state) => {
      states.push(state.phase === "auth" ? { ...state, state: short(state.state) } : short(state));
      const seen = state.phase === "auth" ? state.state : state;
      if (seen.interaction) authorization = new URL(seen.interaction.url).searchParams;
      waitsFor?.(state.phase === "finished" ? "succeeded" : seen.phase);
    };
    // Runs `task` until the client has seen one of `phases`.
    const until = (phases, task) => {
      const seen = new Promise((resolve) => {
        waitsFor = (phase) => phases.includes(phase) && resolve();
      });
      return task.pipe(Effect.tap(() => Effect.promise(() => seen)));
    };
    const settled = Effect.promise(async () => {
      for (let turn = 0; turn < 50; turn++) await new Promise((done) => setImmediate(done));
    });
    const over = ["succeeded", "failed", "cancelled"];

    const provided = (effect) =>
      effect.pipe(
        Effect.provideService(ServerSecretStore.ServerSecretStore, secrets),
        Effect.provideService(ServerEnvironment.ServerEnvironmentIdentity, identity),
      );
    let auth;
    const open = Effect.gen(function* () {
      auth = yield* provided(makeCodexChatGptAuth({ instanceId, ...endpoints }));
      yield* settled;
      yield* auth.controller.subscribe("own").pipe(
        Stream.runForEach((state) => Effect.sync(() => heard(state))),
        Effect.forkScoped,
      );
      yield* settled;
    });
    yield* open;

    // The address the browser comes back to.
    const returned = (change) => {
      const { path = "/auth/callback", origin: at, ...fields } = change;
      const url = new URL(authorization.get("redirect_uri"));
      const known = authorization.get("client_id") !== "dynamic_agent_client";
      const query = {
        code: "the-code",
        state: authorization.get("state"),
        client_id: known ? null : "oaiapp_first",
        ...fields,
      };
      const kept = Object.entries(query).filter(([, value]) => value !== null);
      return `${at ?? url.origin}${path}?${new URLSearchParams(kept)}`;
    };
    let sessions = "end";
    const stopSessions = Effect.suspend(() => {
      asked.push(["the sessions end"]);
      return sessions === "fail"
        ? Effect.fail(
            new ProviderSetupError({
              instanceId,
              operation: "stopSessions",
              detail: "They do not.",
            }),
          )
        : Effect.void;
    });
    let flowId;

    const does_ = {
      server: (change) => Effect.sync(() => void Object.assign(does, change)),
      sessions: (what) => Effect.sync(() => void (sessions = what)),
      advance: (ms) => TestClock.adjust(ms),
      restart: () => open,
      save: (one, registration) =>
        Effect.sync(() => {
          const names = ["codex-chatgpt", "codex-chatgpt-registration"].map((driver) => {
            const hash = NodeCryptoApi.createHash("sha256");
            return `provider-auth-${hash.update(`${driver.length}:${driver}${instanceId}`).digest("hex")}`;
          });
          [one, registration].forEach((content, at) => {
            if (content) files.set(names[at], new TextEncoder().encode(JSON.stringify(content)));
          });
        }),
      records: () =>
        Effect.sync(() =>
          Object.fromEntries(
            [...files]
              .map(([name, bytes]) => [name, plain(JSON.parse(new TextDecoder().decode(bytes)))])
              .toSorted(([one], [other]) => (one < other ? -1 : 1)),
          ),
        ),
      access: () => auth.access,
      logout: () => auth.controller.logout(stopSessions),
      remove: (id) => auth.controller.removeMethod(id),
      reconnect: (id) => auth.controller.reconnectProfile(id),
      export: () => auth.exportProfile,
      import: (token, registration, credentials) =>
        auth.controller.importProfile(
          {
            registration: {
              clientId: "oaiapp_moved",
              subject: "user-moved",
              email: "moved@example.test",
              connectionLabel: "Connection 1",
              redirectUri: "http://127.0.0.1:50000/auth/callback",
              idTokenHint: "hint",
              ...registration,
            },
            credentials: {
              clientId: "oaiapp_moved",
              accessToken: "moved-access",
              refreshToken: "moved-refresh",
              idToken: tokens[token],
              issuer,
              expiresAt: 3_600_000,
              earliestRefreshAt: null,
              scopes: all.split(" "),
              subject: "user-moved",
              email: "moved@example.test",
              ...credentials,
            },
          },
          stopSessions,
        ),
      start: (method, mode, returnUrl) =>
        until(
          ["waiting", ...over],
          auth.controller
            .start("own", stopSessions, method ?? undefined, returnUrl, mode ?? undefined)
            .pipe(Effect.tap((state) => Effect.sync(() => void (flowId = state.flowId)))),
        ),
      cancel: () => auth.controller.cancel("own", flowId),
      paste: (change) => {
        const callbackUrl = returned(change);
        const good = Object.keys(change).length === 0;
        const task = auth.controller.complete("own", { instanceId, flowId, callbackUrl });
        // What it answers depends on how far the check has come by then.
        return good ? until(over, task.pipe(Effect.as(null))) : task;
      },
      return: (change) => {
        const task = Effect.promise(async () => {
          const { state, path, code } = change;
          const counts = !state && !path && code !== "";
          const seen = counts
            ? new Promise((resolve) => {
                waitsFor = (phase) => over.includes(phase) && resolve();
              })
            : undefined;
          let response;
          try {
            response = await fetch(returned(change), { headers: { connection: "close" } });
          } catch {
            return "nobody answers";
          }
          const page = await response.text();
          if (response.status === 200) await seen;
          const link = /<a href="([^"]*)"/.exec(page)?.[1] ?? null;
          const goes = page.includes('http-equiv="refresh"');
          return { status: response.status, link, goes };
        });
        return task;
      },
      "hand off": (profile, returnUrl) =>
        until(
          ["waiting"],
          provided(
            Stream.runForEach(
              subscribeChatGptHandoff(
                { instanceId, environmentId, attemptId: "one", returnUrl, profile },
                "own",
                endpoints,
              ).pipe(
                Stream.provideService(ServerSecretStore.ServerSecretStore, secrets),
                Stream.provideService(ServerEnvironment.ServerEnvironmentIdentity, identity),
              ),
              (state) => Effect.sync(() => heard(state)),
            ),
          ).pipe(Effect.forkScoped, Effect.as(null)),
        ),
    };

    const answered = [];
    const drain = () => {
      const taken = { states, asked: plain(asked) };
      states = [];
      asked = [];
      return taken;
    };
    answered.push({ step: ["open"], answer: null, ...drain() });
    for (const step of steps) {
      const [what, ...args] = step;
      const answer = yield* outcome(Effect.suspend(() => does_[what](...args)));
      yield* settled;
      answered.push({ step, answer: answer ?? null, ...drain() });
    }
    return answered;
  }).pipe(
    Effect.scoped,
    Effect.provide(Layer.mergeAll(NodeCrypto.layer, FetchHttpClient.layer, TestClock.layer())),
    Effect.runPromise,
  );

const recorded = [];
for (const [name, steps] of Object.entries(cases)) recorded.push({ name, steps: await run(steps) });

const pages = [
  back,
  "http://localhost:7001/welcome?instanceId=a#agents:codex-work",
  "http://localhost:7001/welcome#agents:",
  "http://localhost:7001/settings",
  "http://localhost:7001/settingsx",
  "http://localhost:7001/",
  "https://127.0.0.1/settings/a?machine=1&project=a%20b&x=1&checkout=c&environmentId=e",
  "https://127.0.0.1/settings/a?machine=1&project=a%20b",
  "http://[::1]:80/welcome",
  "http://0.0.0.0:7001/welcome",
  "http://user@localhost/welcome",
  "http://localhost.test/welcome",
  "https://app.t3.codes/welcome",
  "http://app.t3.codes/welcome",
  "https://app.t3.codes:8443/welcome",
  "t3code://app/welcome#agents:codex",
  "t3code-dev://app/settings/agents?instanceId=a&instanceId=b",
  "t3code://other/welcome",
  "javascript:alert(1)",
  "/welcome",
  "",
].map((page) => [page, providerAuthReturnUrl(page) ?? null]);

const redirect = "http://127.0.0.1:51234/auth/callback";
const at = "127.0.0.1:51234/auth/callback";
const addresses = [
  `${redirect}?code=a&state=s`,
  ` ${redirect}?code=a&state=s\n`,
  `${at}?code=a&state=s`,
  `${redirect}?code=a&state=s&client_id=oaiapp_a-b_1`,
  `${redirect}?code=a&state=s&client_id=oaiapp_`,
  `${redirect}?code=a&state=s&client_id=oaiapp_a&client_id=oaiapp_a`,
  `${redirect}?code=a&state=s&client_id=app_a`,
  `${redirect}?error=access_denied&state=s`,
  `${redirect}?error=a&code=a&state=s`,
  `${redirect}?code=a&code=b&state=s`,
  `${redirect}?code=&state=s`,
  `${redirect}?code=a&state=s&state=s`,
  `${redirect}?code=a`,
  `${redirect}?state=s`,
  `${redirect}?code=a&state=t`,
  `${redirect}?code=a&state=s#`,
  `${redirect}?code=a&state=s#x`,
  `http://localhost:51234/auth/callback?code=a&state=s`,
  `https://${at}?code=a&state=s`,
  `http://127.0.0.1:51235/auth/callback?code=a&state=s`,
  `http://a@${at}?code=a&state=s`,
  `${redirect}/?code=a&state=s`,
  `${redirect}?code=${"a".repeat(17_000)}&state=s`,
  "",
  "the code",
].map((address) => {
  try {
    return [address, codexCallbackUrl(address, redirect, "s").toString()];
  } catch {
    return [address, null];
  }
});

const keys = await Effect.gen(function* () {
  const auth = yield* makeCodexChatGptAuth({ instanceId }).pipe(
    Effect.provideService(ServerSecretStore.ServerSecretStore, {
      get: () => Effect.succeed(Option.none()),
      remove: () => Effect.void,
    }),
    Effect.provideService(ServerEnvironment.ServerEnvironmentIdentity, {
      getEnvironmentId: Effect.succeed(environmentId),
    }),
  );
  const records = [
    { clientId: "oaiapp_a", subject: "user-1", idToken: "a.b.c" },
    { clientId: "oaiapp_a", subject: 'ü"\u2028' },
  ];
  return yield* Effect.forEach(records, (record) =>
    auth.profileKey(record).pipe(Effect.map((key) => ({ ...record, key }))),
  );
}).pipe(
  Effect.scoped,
  Effect.provide(Layer.mergeAll(NodeCrypto.layer, FetchHttpClient.layer)),
  Effect.runPromise,
);

// A line per step.
const lines = recorded.map(
  ({ name, steps }) =>
    ` {"name":${JSON.stringify(name)},"steps":[\n${steps.map((step) => `  ${JSON.stringify(step)}`).join(",\n")}\n ]}`,
);
const list = (values) => values.map((value) => `  ${JSON.stringify(value)}`).join(",\n");
NodeFS.writeFileSync(
  out,
  `{"publicKey":${JSON.stringify(publicKey)},
 "tokens":${JSON.stringify(tokens)},
 "profileKeys":${JSON.stringify(keys)},
 "pages":[\n${list(pages)}\n ],
 "addresses":[\n${list(addresses)}\n ],
 "cases":[\n${lines.join(",\n")}\n ]}\n`,
);
