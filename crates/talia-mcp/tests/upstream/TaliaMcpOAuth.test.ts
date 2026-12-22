// Records what upstream's `McpClientOAuth` sends to a fake OAuth server and
// what it answers its caller, for each scenario of `oauth-scenarios.json`.
// `record.sh` copies this beside upstream's sources and runs it.
// oxlint-disable effecttsgo/node-builtin-import
import * as NodeCrypto_ from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeHttp from "node:http";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { it } from "@effect/vitest";
import type { ResolvedMcpServer } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { FetchHttpClient } from "effect/http";

import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import * as ServerConfig from "../config.ts";
import * as McpClientOAuth from "./McpClientOAuth.ts";

const scenarios = JSON.parse(
  NodeFS.readFileSync(`${process.env.TALIA_MCP_HERE}/oauth-scenarios.json`, "utf8"),
) as Array<any>;
const recorded: Record<string, unknown> = {};

const startServer = (served: any) =>
  new Promise<{ base: string; other: string; requests: Array<any>; close: () => void }>(
    (resolve) => {
      const requests: Array<any> = [];
      let base = "";
      let other = "";
      const filled = (value: unknown) =>
        JSON.parse(
          JSON.stringify(value)
            .replaceAll("BASE", base)
            .replaceAll("OTHER", other)
            .replaceAll("PADDING", "x".repeat(300_000)),
        );
      const server = NodeHttp.createServer((request, response) => {
        let body = "";
        request.on("data", (chunk) => (body += chunk));
        request.on("end", () => {
          const path = (request.url ?? "").split("?")[0]!;
          const type = request.headers["content-type"] ?? null;
          requests.push({
            method: request.method,
            host: (request.headers.host ?? "").startsWith("localhost") ? "OTHER" : "BASE",
            path: request.url,
            authorization: request.headers.authorization ?? null,
            type,
            body:
              type === "application/json"
                ? JSON.parse(body)
                : type === "application/x-www-form-urlencoded"
                  ? [...new URLSearchParams(body)]
                  : body,
          });
          const json = (status: number, value: unknown) => {
            response.writeHead(status, { "content-type": "application/json" });
            response.end(JSON.stringify(value));
          };
          const now = filled(served);
          if (request.method === "GET" && Object.hasOwn(now.documents, path)) {
            return json(200, now.documents[path]);
          }
          if (request.method === "GET" && path === "/mcp" && now.challenge !== null) {
            response.writeHead(401, { "www-authenticate": now.challenge });
            return response.end();
          }
          if (request.method === "POST" && path === "/register") {
            return json(now.register.status, now.register.body);
          }
          if (request.method === "POST" && path.startsWith("/token")) {
            const grant = new URLSearchParams(body).get("grant_type")!;
            return json(now[grant].status, now[grant].body);
          }
          return json(404, {});
        });
      });
      server.listen(0, "127.0.0.1", () => {
        const { port } = server.address() as { port: number };
        base = `http://127.0.0.1:${port}`;
        other = `http://localhost:${port}`;
        resolve({ base, other, requests, close: () => server.close() });
      });
    },
  );

const layer = McpClientOAuth.layer.pipe(
  Layer.provideMerge(ServerSecretStore.layer),
  Layer.provideMerge(ServerConfig.layerTest(process.cwd(), { prefix: "t3-talia-oauth-" })),
  Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer, FetchHttpClient.layer)),
);

for (const scenario of scenarios) {
  it.live(scenario.name, () =>
    Effect.gen(function* () {
      const served = structuredClone(scenario.fake);
      const mock = yield* Effect.acquireRelease(
        Effect.promise(() => startServer(served)),
        (server) => Effect.sync(server.close),
      );
      const oauth = yield* McpClientOAuth.McpClientOAuth;
      const filled = (value: string) =>
        value.replaceAll("BASE", mock.base).replaceAll("OTHER", mock.other);
      let described = scenario.server;
      let url = filled("BASE/mcp");
      const server = (): ResolvedMcpServer => {
        const client = described.oauth;
        return {
          name: described.name,
          transport: {
            type: "http",
            url,
            headers: [],
            ...(client === undefined
              ? {}
              : {
                  oauth: JSON.parse(
                    filled(
                      JSON.stringify({
                        ...client,
                        ...(client.clientSecret === undefined
                          ? {}
                          : { clientSecret: { value: client.clientSecret, sensitive: true } }),
                      }),
                    ),
                  ),
                }),
          },
        };
      };
      let approval: URL | undefined;
      const secrets: Array<[string, string]> = [];
      /** What differs from run to run, replaced by its name. */
      const named = (value: unknown) => {
        let text = JSON.stringify(value);
        for (const [secret, name] of secrets) text = text.replaceAll(secret, name);
        return JSON.parse(
          text
            .replaceAll(mock.base, "BASE")
            .replaceAll(mock.other, "OTHER")
            .replaceAll(encodeURIComponent(mock.base), "BASE")
            .replaceAll(encodeURIComponent(mock.other), "OTHER")
            // The port of a redirect nobody listens on, also of a start that failed.
            .replace(/127\.0\.0\.1(:|%3A)\d+(\/|%2F)callback/g, "127.0.0.1$1PORT$2callback"),
        );
      };
      const failed = (error: McpClientOAuth.McpClientOAuthError) =>
        Effect.succeed({
          error: error.detail,
          ...(error.untrusted ? { untrusted: true } : {}),
        });
      const results: Array<unknown> = [];
      for (const step of scenario.steps) {
        const [kind, argument] =
          typeof step === "string" ? [step, undefined] : Object.entries(step)[0]!;
        if (kind === "server") described = argument;
        else if (kind === "url") url = filled(argument as string);
        else if (kind === "fake") Object.assign(served, argument);
        else if (kind === "status") results.push((yield* oauth.status(server())) ?? null);
        else if (kind === "holdsToken") results.push(yield* oauth.holdsToken(server()));
        else if (kind === "accessToken") {
          results.push(
            (yield* oauth.accessToken(server(), argument as string | undefined)) ?? null,
          );
        } else if (kind === "signOut") {
          results.push(yield* oauth.signOut(server()).pipe(Effect.as("ok"), Effect.catch(failed)));
        } else if (kind === "start") {
          results.push(
            yield* oauth.start(server()).pipe(
              Effect.map(({ authorizationUrl }) => {
                approval = new URL(authorizationUrl);
                const params = approval.searchParams;
                const redirect = new URL(params.get("redirect_uri")!);
                secrets.push(
                  [redirect.port, "PORT"],
                  [params.get("state")!, "STATE"],
                  [params.get("code_challenge")!, "CHALLENGE"],
                );
                return { authorizationUrl };
              }),
              Effect.catch(failed),
            ),
          );
        } else if (kind === "complete") {
          const params = approval!.searchParams;
          const redirect = params.get("redirect_uri")!;
          const state = params.get("state")!;
          const pasted =
            argument === "approved"
              ? `${redirect}?code=c&state=${state}`
              : (argument as string)
                  .replace("BARE_REDIRECT", redirect.replace("http://", ""))
                  .replace("REDIRECT", redirect)
                  .replace("STATE", state);
          const before = mock.requests.length;
          results.push(
            yield* oauth.complete(server(), pasted).pipe(Effect.as("ok"), Effect.catch(failed)),
          );
          // The verifier is checked against the challenge, then named.
          for (const request of mock.requests.slice(before)) {
            const verifier = request.body.find?.(([name]: [string]) => name === "code_verifier");
            if (verifier === undefined) continue;
            const challenge = NodeCrypto_.createHash("sha256")
              .update(verifier[1])
              .digest("base64url");
            if (challenge !== params.get("code_challenge")) throw new Error("wrong verifier");
            verifier[1] = "VERIFIER";
          }
        }
      }
      recorded[scenario.name] = named({ results, requests: mock.requests });
    }).pipe(Effect.scoped, Effect.provide(layer)),
  );
}

it.live("is written", () =>
  Effect.sync(() => {
    NodeFS.mkdirSync(`${process.env.TALIA_DUMP_DIR}/wire`, { recursive: true });
    NodeFS.writeFileSync(
      `${process.env.TALIA_DUMP_DIR}/wire/oauth.json`,
      `${JSON.stringify(recorded, null, 1)}\n`,
    );
  }),
);
