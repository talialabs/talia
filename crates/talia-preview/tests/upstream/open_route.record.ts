// What upstream's `POST /api/preview/open` answers: its own route, body limit and
// error shapes, on a real socket, behind a middleware that signs in with the scopes
// a case names. `tests/it/open_route.rs` asks talia the same.
import { writeFileSync } from "node:fs";
import * as NodeHttp from "node:http";
import * as path from "node:path";

import { load } from "./resolve.ts";

const Effect = await import("effect/Effect");
const Layer = await import("effect/Layer");
const ManagedRuntime = await import("effect/ManagedRuntime");
const Etag = await import("effect/http/Etag");
const HttpPlatform = await import("effect/http/HttpPlatform");
const HttpRouter = await import("effect/http/HttpRouter");
const HttpApi = await import("effect/http-api/HttpApi");
const HttpApiBuilder = await import("effect/http-api/HttpApiBuilder");
const NodeHttpServer = await import("@effect/platform-node/NodeHttpServer");
const NodeServices = await import("@effect/platform-node/NodeServices");
const contracts = await load("packages/contracts/src/index.ts");
const ServerHttp = await load("apps/server/src/http.ts");
const PreviewHttp = await load("apps/server/src/preview/http.ts");
const ThreadBrowser = await load("apps/server/src/preview/ThreadBrowser.ts");

let scopes: ReadonlyArray<string> = [];
const api = HttpApi.make("environment").add(contracts.EnvironmentHttpApi.groups.preview);
const routes = HttpApiBuilder.layer(api).pipe(
  Layer.provide(PreviewHttp.layer),
  Layer.provide(
    Layer.succeed(ThreadBrowser.ThreadBrowser, {
      open: () => Effect.succeed("app" as const),
    }),
  ),
  Layer.provide(
    Layer.succeed(contracts.EnvironmentAuthenticatedAuth, (effect: any) =>
      Effect.suspend(() =>
        effect.pipe(
          Effect.provideService(contracts.EnvironmentAuthenticatedPrincipal, {
            sessionId: contracts.AuthSessionId.make("cli-session"),
            subject: "cli",
            method: "bearer-access-token",
            scopes: new Set(scopes),
          }),
        ),
      ),
    ),
  ),
  Layer.provide(ServerHttp.layerApiBodyLimit),
);

const server = NodeHttp.createServer();
const runtime = ManagedRuntime.make(
  HttpRouter.serve(routes, { disableLogger: true, disableListenLog: true }).pipe(
    Layer.provideMerge(NodeHttpServer.layer(() => server, { port: 0, host: "127.0.0.1" })),
    Layer.provideMerge(HttpPlatform.layer),
    Layer.provideMerge(Etag.layerWeak),
    Layer.provideMerge(NodeServices.layer),
  ),
);
await runtime.runPromise(Effect.void);
const port = (server.address() as { port: number }).port;

interface Case {
  readonly name: string;
  /** Left out: no header is sent. */
  readonly contentType?: string;
  readonly body: string;
  /** Spaces put after the body. */
  readonly padding?: number;
  readonly scope?: string;
}

const ask = (url: string) => JSON.stringify({ threadId: "t1", url });
const json = "application/json";
const opened = ask("http://localhost:1/login/device?code=AB&next=/");
const cases: Array<Case> = [
  { name: "opens", contentType: json, body: opened },
  { name: "trims", contentType: json, body: ask("  https://github.com/login/device ") },
  { name: "a charset", contentType: "Application/JSON; charset=utf-8", body: opened },
  { name: "no content type", body: opened },
  { name: "an empty content type", contentType: "", body: opened },
  { name: "text/plain", contentType: "text/plain", body: opened },
  { name: "too large", contentType: json, body: opened, padding: 1024 * 1024 },
  { name: "without the scope", contentType: json, body: opened, scope: "orchestration:read" },
  { name: "file", contentType: json, body: ask("file:///etc/passwd") },
  { name: "javascript", contentType: json, body: ask("javascript:alert(1)") },
  { name: "data", contentType: json, body: ask("data:text/html,x") },
  { name: "no scheme", contentType: json, body: ask("example.com") },
  { name: "blank", contentType: json, body: ask("  ") },
  { name: "too long", contentType: json, body: ask(`http://localhost/${"a".repeat(2048)}`) },
  { name: "an array", contentType: json, body: `["t1","http://localhost/"]` },
  { name: "no thread", contentType: json, body: `{"url":"http://localhost/"}` },
  { name: "not JSON", contentType: json, body: "{" },
  { name: "refused before the scope", contentType: json, body: "{", scope: "orchestration:read" },
];

const send = (test: Case) =>
  new Promise<unknown>((resolve, reject) => {
    scopes = [test.scope ?? "preview:operate"];
    const body = Buffer.from(test.body + " ".repeat(test.padding ?? 0));
    const headers: Record<string, string> = { "content-length": String(body.length) };
    if (test.contentType !== undefined) headers["content-type"] = test.contentType;
    let answered = false;
    const request = NodeHttp.request(
      { port, host: "127.0.0.1", path: "/api/preview/open", method: "POST", headers, agent: false },
      (response) => {
        answered = true;
        let text = "";
        response.setEncoding("utf8");
        response.on("data", (chunk) => (text += chunk));
        response.on("end", () =>
          resolve({
            ...test,
            status: response.statusCode,
            answerType: response.headers["content-type"] ?? null,
            answer: text.replace(/"traceId":"[^"]*"/, `"traceId":"-"`),
          }),
        );
      },
    );
    // A body that is refused unread ends the socket while it is being written.
    request.on("error", (error) => answered || reject(error));
    request.end(body);
  });

const recorded: Array<unknown> = [];
for (const test of cases) recorded.push(await send(test));
writeFileSync(
  path.join(process.argv[2]!, "open_route.json"),
  `${JSON.stringify(recorded, null, 2)}\n`,
);
server.closeAllConnections();
await runtime.dispose();
