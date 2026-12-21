// Runs upstream's static file route, with its compression and CORS layers, on
// tests/fixtures/site and records status, headers and body of every case in
// static-cases.json. The modules are upstream's own; nothing is written to the
// checkout.
import { createHash } from "node:crypto";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import * as NodeHttp from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { brotliDecompressSync, gunzipSync, inflateSync, zstdDecompressSync } from "node:zlib";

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

const { mtime, cases } = JSON.parse(readFileSync(join(here, "static-cases.json"), "utf8"));
const root = mkdtempSync(join(tmpdir(), "talia-static-"));
const site = join(root, "site");
cpSync(join(here, "../fixtures/site"), site, { recursive: true });
const stamp = (dir) => {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) stamp(path);
    else utimesSync(path, mtime, mtime);
  }
};
stamp(site);

const layerConfig = Layer.effect(
  ServerConfig.ServerConfig,
  Effect.map(ServerConfig.ServerConfig, (value) => ({ ...value, staticDir: site })),
).pipe(Layer.provide(ServerConfig.layerTest(root, root)));

const nodeServer = NodeHttp.createServer();
const layerAll = HttpRouter.serve(
  Layer.mergeAll(http.layerStaticAndDevRoute).pipe(
    Layer.provide(http.layerBrowserApiCors),
    Layer.provide(http.layerHttpCompression),
  ),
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

const decode = { gzip: gunzipSync, deflate: inflateSync, br: brotliDecompressSync, zstd: zstdDecompressSync };
const send = ({ method = "GET", path, headers = {} }) =>
  new Promise((resolve, reject) => {
    const out = NodeHttp.request(
      { host: "127.0.0.1", port, method, path, headers, agent: false },
      (response) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("end", () => {
          const kept = { ...response.headers };
          // Node's own framing, not the application's.
          for (const name of ["date", "connection", "keep-alive", "transfer-encoding"]) delete kept[name];
          let body = Buffer.concat(chunks);
          const encoding = kept["content-encoding"];
          if (encoding) {
            if (body.length > 0) body = decode[encoding](body);
            // The compressed length depends on the compressor's build.
            delete kept["content-length"];
          }
          resolve({
            status: response.statusCode,
            headers: Object.fromEntries(Object.entries(kept).sort()),
            length: body.length,
            sha256: createHash("sha256").update(body).digest("hex"),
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
mkdirSync(join(here, "expected"), { recursive: true });
writeFileSync(join(here, "expected/static.json"), `${JSON.stringify(results, null, 1)}\n`);
