// What upstream's `OtlpEndpointCheck` answers, and what it sends, to a server on
// this machine. Run through regenerate.sh, which feeds it to Node in upstream's
// server package; the argument is the file to write. `{port}` and `{closed}`
// stand for the ports of a listening and of a closed address.
import { writeFileSync } from "node:fs";
import { createServer } from "node:http";

import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { FetchHttpClient } from "effect/http";

const Check = await import(`${process.cwd()}/src/observability/OtlpEndpointCheck.ts`);
const Config = await import(`${process.cwd()}/src/config.ts`);
const Settings = await import(`${process.cwd()}/src/serverSettings.ts`);

let received = [];
const server = createServer((request, response) => {
  const parts = [];
  request.on("data", (part) => parts.push(part));
  request.on("end", () => {
    received.push({
      method: request.method,
      path: request.url,
      type: request.headers["content-type"],
      authorization: request.headers.authorization ?? null,
      body: Buffer.concat(parts).toString(),
    });
    const path = request.url.split("?")[0];
    if (path === "/silent") return;
    const status = { "/none": 204, "/moved": 301, "/missing": 404, "/broken": 500 }[path] ?? 200;
    response.writeHead(status, path === "/moved" ? { location: "/ok" } : {}).end("{}");
  });
});
const listen = (at) => new Promise((done) => at.listen(0, "127.0.0.1", () => done(at.address().port)));
const port = await listen(server);
const spare = createServer();
const closed = await listen(spare);
await new Promise((done) => spare.close(done));
const fill = (text) => text.replaceAll("{port}", String(port)).replaceAll("{closed}", String(closed));

const run = async ({ signal = "traces", url, saved = {} }) => {
  received = [];
  const observability = Object.fromEntries(
    ["traces", "metrics", "logs"].map((name) => [
      `otlp${name[0].toUpperCase()}${name.slice(1)}Url`,
      saved[name] === undefined ? "" : fill(saved[name]),
    ]),
  );
  const off = { protocol: "http/json", headers: undefined, exportIntervalMs: 1000 };
  const around = Layer.mergeAll(
    Layer.succeed(Config.ServerConfig, {
      otlpTracesExport: off,
      otlpMetricsExport: off,
      otlpLogsExport: off,
    }),
    Layer.succeed(Settings.ServerSettingsService, { getSettings: Effect.succeed({ observability }) }),
    FetchHttpClient.layer,
  );
  const answer = await Effect.runPromise(
    Effect.flatMap(Check.OtlpEndpointCheck, (check) => check.check({ signal, url: fill(url) })).pipe(
      Effect.provide(Check.layer.pipe(Layer.provide(around))),
    ),
  );
  if ("latencyMs" in answer) answer.latencyMs = 0;
  return { signal, url, saved, answer, received };
};

const at = (path) => `http://127.0.0.1:{port}${path}`;
const cases = [];
for (const each of [
  { url: at("/ok") },
  { url: at("/none"), signal: "logs" },
  { url: at("/broken"), signal: "metrics" },
  { url: at("/missing") },
  { url: at("/moved") },
  { url: "http://127.0.0.1:{closed}/ok" },
  { url: "http://name:secret@127.0.0.1:{port}/ok" },
  { url: at("/ok?key=REDACTED&flag"), saved: { traces: at("/ok?key=secret&flag") } },
  { url: at("/ok?key=REDACTED"), saved: { metrics: at("/ok?key=secret") } },
  { url: at("/ok?key=other"), saved: { traces: at("/ok?key=secret") } },
  { url: "http://REDACTED:REDACTED@127.0.0.1:{port}/ok", saved: { traces: "http://name:secret@127.0.0.1:{port}/ok" } },
  { url: at("/silent") },
]) {
  cases.push(await run(each));
}
server.closeAllConnections();
server.close();
writeFileSync(process.argv[2], `${JSON.stringify(cases, null, 1)}\n`);
