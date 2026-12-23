// Runs upstream's static and dev route, with its CORS layer, as a server with
// --dev-url runs them, with and without a built web app, and records what each
// request gets. The modules are upstream's own; nothing is written to the
// checkout.
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import * as NodeHttp from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
const importFile = (path) => import(pathToFileURL(join(upstream, path)).href);
const requireFromServer = createRequire(join(upstream, "apps/server/package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const Effect = await importPackage("effect/Effect");
const Layer = await importPackage("effect/Layer");
const Logger = await importPackage("effect/Logger");
const ManagedRuntime = await importPackage("effect/ManagedRuntime");
const Etag = await importPackage("effect/http/Etag");
const HttpPlatform = await importPackage("effect/http/HttpPlatform");
const HttpRouter = await importPackage("effect/http/HttpRouter");
const NodeCrypto = await importPackage("@effect/platform-node/NodeCrypto");
const NodeHttpServer = await importPackage("@effect/platform-node/NodeHttpServer");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");
const ServerConfig = await importFile("apps/server/src/config.ts");
const http = await importFile("apps/server/src/http.ts");

const dev = "http://localhost:5733/";
const allowed = ["http://allowed.example"];

const gets = [
  ["/", "127.0.0.1:1"],
  ["/thread/abc?x=1&y=%20", "localhost:1234"],
  ["/a/../b?", "[::1]:1"],
  ["/", "LocalHost"],
  ["/", "127.0.0.2"],
  ["/", "box.example:1234"],
  ["/api/nothing", "127.0.0.1"],
  ["/api", "box.example"],
  ["/apix", "127.0.0.1"],
  ["/oauth/x", "127.0.0.1"],
  ["/.well-known/x", "127.0.0.1"],
  ["/ws", "127.0.0.1"],
  ["/mcp/x", "127.0.0.1"],
].map(([path, host]) => ({ method: "GET", path, headers: { host } }));
const origins = [dev.slice(0, -1), "t3code://app", "t3code-dev://app", ...allowed, "http://evil.example", "null"];
const cross = origins.flatMap((origin) => [
  { method: "GET", path: "/api/nothing", headers: { host: "127.0.0.1", origin } },
  { method: "OPTIONS", path: "/api/nothing", headers: { host: "127.0.0.1", origin } },
]);
const rest = [
  { method: "OPTIONS", path: "/api/nothing", headers: { host: "127.0.0.1" } },
  // Only `/mcp` itself and `/mcp/up/` are no place for a browser.
  { method: "GET", path: "/mcp/x", headers: { host: "127.0.0.1", origin: origins[0] } },
];

const record = async (staticDir, cases) => {
  const root = mkdtempSync(join(tmpdir(), "talia-dev-"));
  const site = staticDir ? join(root, "site") : undefined;
  if (site) {
    mkdirSync(site);
    writeFileSync(join(site, "index.html"), "built");
  }
  const layerConfig = Layer.effect(
    ServerConfig.ServerConfig,
    Effect.map(ServerConfig.ServerConfig, (value) => ({
      ...value,
      staticDir: site,
      devUrl: new URL(dev),
      devAllowedOrigins: allowed,
    })),
  ).pipe(Layer.provide(ServerConfig.layerTest(root, root)));
  const nodeServer = NodeHttp.createServer();
  const layerAll = HttpRouter.serve(
    Layer.mergeAll(http.layerStaticAndDevRoute).pipe(Layer.provide(http.layerBrowserApiCors)),
    { disableLogger: true, disableListenLog: true },
  ).pipe(
    Layer.provideMerge(NodeHttpServer.layer(() => nodeServer, { port: 0, host: "127.0.0.1" })),
    Layer.provideMerge(layerConfig),
    Layer.provideMerge(
      HttpPlatform.layer.pipe(
        Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
        Layer.provideMerge(Etag.layerWeak),
      ),
    ),
    Layer.provideMerge(Logger.layer([])),
  );
  const runtime = ManagedRuntime.make(layerAll);
  await runtime.runPromise(Effect.void);
  const { port } = nodeServer.address();
  const send = ({ method, path, headers }) =>
    new Promise((resolve, reject) => {
      const out = NodeHttp.request(
        { host: "127.0.0.1", port, method, path, headers, agent: false },
        (response) => {
          const chunks = [];
          response.on("data", (chunk) => chunks.push(chunk));
          response.on("end", () => {
            // What this option decides; the rest is as without it.
            const kept = Object.entries(response.headers).filter(
              ([name]) => name.startsWith("access-control-") || ["location", "vary", "retry-after"].includes(name),
            );
            const status = response.statusCode;
            resolve({
              status,
              headers: Object.fromEntries(kept.sort()),
              body: status === 404 || status === 503 ? Buffer.concat(chunks).toString() : null,
            });
          });
        },
      );
      out.on("error", reject);
      out.end();
    });
  const results = [];
  for (const request of cases) results.push({ request, response: await send(request) });
  await runtime.dispose();
  rmSync(root, { recursive: true, force: true });
  return results;
};

const results = {
  dev,
  allowed,
  built: await record(true, [...gets, ...cross, ...rest]),
  unbuilt: await record(false, gets),
};
mkdirSync(join(here, "expected"), { recursive: true });
writeFileSync(join(here, "expected/dev.json"), `${JSON.stringify(results, null, 1)}\n`);
