// What upstream's `GET /api/preview/tunnel` refuses, on a real socket, with the
// session, the setting and the port a case names. `tests/it/tunnel.rs` asks
// talia the same.
import { writeFileSync } from "node:fs";
import * as NodeHttp from "node:http";
import * as NodeNet from "node:net";
import * as path from "node:path";

import { load } from "./resolve.ts";

const Effect = await import("effect/Effect");
const Layer = await import("effect/Layer");
const ManagedRuntime = await import("effect/ManagedRuntime");
const Stream = await import("effect/Stream");
const HttpRouter = await import("effect/http/HttpRouter");
const NodeHttpServer = await import("@effect/platform-node/NodeHttpServer");
const NodeServices = await import("@effect/platform-node/NodeServices");
const contracts = await load("packages/contracts/src/index.ts");
const EnvironmentAuth = await load("apps/server/src/auth/EnvironmentAuth.ts");
const SessionStore = await load("apps/server/src/auth/SessionStore.ts");
const Settings = await load("apps/server/src/serverSettings.ts");
const PreviewTunnel = await load("apps/server/src/preview/PreviewTunnel.ts");

let scopes: ReadonlyArray<string> = [];
let enabled = true;
const stubs = Layer.mergeAll(
  Layer.succeed(EnvironmentAuth.EnvironmentAuth, {
    authenticateWebSocketUpgrade: () =>
      Effect.succeed({ sessionId: contracts.AuthSessionId.make("s"), scopes }),
  }),
  Layer.succeed(SessionStore.SessionStore, { awaitInvalidation: () => Effect.never }),
  Layer.succeed(Settings.ServerSettingsService, {
    managedPolicy: undefined,
    getSettings: Effect.sync(() => ({ enablePreviewTunnel: enabled })),
    subscribeChanges: Effect.succeed(Stream.never),
  }),
);

const server = NodeHttp.createServer();
const runtime = ManagedRuntime.make(
  HttpRouter.serve(PreviewTunnel.routeLayer, {
    disableLogger: true,
    disableListenLog: true,
  }).pipe(
    Layer.provide(PreviewTunnel.layer),
    Layer.provide(stubs),
    Layer.provideMerge(NodeHttpServer.layer(() => server, { port: 0, host: "127.0.0.1" })),
    Layer.provideMerge(NodeServices.layer),
  ),
);
await runtime.runPromise(Effect.void);
const own = (server.address() as { port: number }).port;

/** A port nothing listens on. */
const closed = await new Promise<number>((resolve) => {
  const probe = NodeNet.createServer().listen(0, "127.0.0.1", () => {
    const { port } = probe.address() as { port: number };
    probe.close(() => resolve(port));
  });
});

interface Case {
  readonly name: string;
  /** The query, with `<own>` for the server's port and `<closed>` for a dead one. */
  readonly query: string;
  readonly upgrade?: boolean;
  readonly scope?: string;
  readonly disabled?: boolean;
}

const cases: Array<Case> = [
  { name: "no upgrade", query: "port=<closed>", upgrade: false },
  { name: "no port", query: "" },
  { name: "an empty port", query: "port=" },
  { name: "a word", query: "port=abc" },
  { name: "nought", query: "port=0" },
  { name: "too high", query: "port=65536" },
  { name: "a fraction", query: "port=1.5" },
  { name: "negative", query: "port=-1" },
  { name: "the first counts", query: "port=abc&port=<closed>" },
  { name: "spaces", query: "port=%20<own>%20" },
  { name: "a zero fraction", query: "port=<own>.0" },
  { name: "an exponent", query: "port=<own>e0" },
  { name: "hex with a sign", query: "port=0x%2B50" },
  { name: "after a byte-order mark", query: "port=%EF%BB%BF<closed>" },
  { name: "after a next-line character", query: "port=%C2%85<closed>" },
  { name: "without the scope", query: "port=<closed>", scope: "orchestration:read" },
  { name: "a bad port without the scope", query: "port=abc", scope: "orchestration:read" },
  { name: "switched off", query: "port=<closed>", disabled: true },
  { name: "switched off, own port", query: "port=<own>", disabled: true },
  { name: "its own port", query: "port=<own>" },
  { name: "nothing listens", query: "port=<closed>" },
];

const send = (test: Case) =>
  new Promise<unknown>((resolve, reject) => {
    scopes = [test.scope ?? "terminal:operate"];
    enabled = !test.disabled;
    const query = test.query.replaceAll("<own>", String(own)).replaceAll("<closed>", String(closed));
    const headers: Record<string, string> =
      test.upgrade === false
        ? {}
        : {
            connection: "Upgrade",
            upgrade: "websocket",
            "sec-websocket-version": "13",
            "sec-websocket-key": "dGhlIHNhbXBsZSBub25jZQ==",
          };
    const request = NodeHttp.request(
      { port: own, host: "127.0.0.1", path: `/api/preview/tunnel?${query}`, headers, agent: false },
      (response) => {
        let text = "";
        response.setEncoding("utf8");
        response.on("data", (chunk) => (text += chunk));
        response.on("end", () =>
          resolve({
            ...test,
            status: response.statusCode,
            answerType: response.headers["content-type"] ?? null,
            marks: Object.keys(response.headers).filter((name) => name.startsWith("x-t3-")),
            answer: text
              .replace(/"traceId":"[^"]*"/, `"traceId":"-"`)
              .replaceAll(String(own), "<own>")
              .replaceAll(String(closed), "<closed>"),
          }),
        );
      },
    );
    request.on("upgrade", () => reject(new Error(`${test.name} was let through`)));
    request.on("error", reject);
    request.end();
  });

const recorded: Array<unknown> = [];
for (const test of cases) recorded.push(await send(test));
writeFileSync(
  path.join(process.argv[2]!, "tunnel.json"),
  `${JSON.stringify(recorded, null, 2)}\n`,
);
server.closeAllConnections();
await runtime.dispose();
