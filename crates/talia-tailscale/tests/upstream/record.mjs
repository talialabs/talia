// Records what upstream's own `packages/tailscale` makes of the inputs below,
// into expected.json. `record.sh` runs it; `cargo test` needs no Node.
import * as NodeFs from "node:fs";
import * as NodeNet from "node:net";
import * as NodeOs from "node:os";
import * as NodePath from "node:path";

const upstream = process.env.TALIA_UPSTREAM;
const server = NodePath.join(upstream, "packages/tailscale/package.json");
const { createRequire } = await import("node:module");
// A package is found from the server's or from the tailscale package's folder.
const loads = [server, NodePath.join(upstream, "apps/server/package.json")].map((at) => createRequire(at));
const from = async (name) => {
  for (const load of loads) {
    try {
      return await import(load.resolve(name));
    } catch (error) {
      if (load === loads.at(-1)) throw error;
    }
  }
};

const Effect = await from("effect/Effect");
const Exit = await from("effect/Exit");
const Scope = await from("effect/Scope");
const Layer = await from("effect/Layer");
const Logger = await from("effect/Logger");
const NodeServices = await from("@effect/platform-node/NodeServices");
const NetService = await import(NodePath.join(upstream, "packages/shared/src/Net.ts"));
const tailscale = await import(NodePath.join(upstream, "packages/tailscale/src/tailscale.ts"));

const here = import.meta.dirname;
const self = (extra = {}) => ({
  BackendState: "Running",
  Self: {
    DNSName: "desktop.tail.ts.net.",
    TailscaleIPs: ["100.64.1.2", "fd7a:115c:a1e0::1"],
    CapMap: { https: null },
    ...extra,
  },
});

const statuses = [
  JSON.stringify(self()),
  JSON.stringify(self({ CapMap: {} })),
  JSON.stringify(self({ CapMap: [] })),
  JSON.stringify(self({ CapMap: undefined, DNSName: "  Box.example.ts.net  " })),
  JSON.stringify(self({ DNSName: "." })),
  JSON.stringify(self({ DNSName: 4, TailscaleIPs: "100.64.0.1" })),
  JSON.stringify(self({ TailscaleIPs: ["100.63.0.1", "100.127.255.255", "100.128.0.1", "100.64.0.1x", "100.64.0", 7, " 100. 70.0.1"] })),
  JSON.stringify({ BackendState: "Stopped", Self: { DNSName: "a.ts.net." } }),
  JSON.stringify({ BackendState: null }),
  JSON.stringify({}),
  JSON.stringify({ Self: null }),
  JSON.stringify({ Self: "x" }),
  "[]",
  "null",
  "not json",
];

const bases = [
  ["desktop.tail.ts.net", 443],
  ["desktop.tail.ts.net", 8443],
  ["Desktop.Tail.TS.net", 10000],
  ["bücher.ts.net", 443],
  ["a b", 443],
];

const proxy = (value, mount = "/") => ({ Handlers: { [mount]: value === undefined ? {} : { Proxy: value } } });
const web = (value, host = "desktop.tail.ts.net:443", mount) => ({ Web: { [host]: proxy(value, mount) } });
const serves = [
  "null",
  "{}",
  "[]",
  "x",
  JSON.stringify({ TCP: null }),
  JSON.stringify({ Web: { "a:443": null } }),
  JSON.stringify({ TCP: { 443: { TCPForward: 4 } } }),
  JSON.stringify({ TCP: { 8443: { HTTPS: true } }, ...web("http://127.0.0.1:3773", "desktop.tail.ts.net:8443") }),
  JSON.stringify(web("http://127.0.0.1:3773")),
  JSON.stringify(web("http://127.0.0.1:03773")),
  JSON.stringify(web("3773")),
  JSON.stringify(web("127.0.0.1:3773")),
  JSON.stringify(web("localhost:3773")),
  JSON.stringify(web("http://LOCALHOST.:3773")),
  JSON.stringify(web("http://127.1:3773")),
  JSON.stringify(web("http://0.0.0.0:3773")),
  JSON.stringify(web("http://[::]:3773")),
  JSON.stringify(web("http://[::1]:3773")),
  JSON.stringify(web("http://[0:0:0:0:0:ffff:7f00:1]:3773")),
  JSON.stringify(web("http://[::ffff:127.0.0.1]:3773")),
  JSON.stringify(web("https+insecure://127.0.0.1:3773")),
  JSON.stringify(web("https://127.0.0.1")),
  JSON.stringify(web("http://user@127.0.0.1:3773/path")),
  JSON.stringify(web("unix:/tmp/socket")),
  JSON.stringify(web("http://127.0.0.1:9000")),
  JSON.stringify(web("http://127.5.5.5:9000")),
  JSON.stringify(web("http://10.0.0.1:3773")),
  JSON.stringify(web("http://box.1:9000")),
  JSON.stringify(web(undefined)),
  JSON.stringify(web("http://127.0.0.1:3773", "desktop.tail.ts.net:443", "/other")),
  JSON.stringify(web("http://127.0.0.1:3773", "desktop.tail.ts.net")),
  JSON.stringify(web("http://127.0.0.1:3773", "desktop.tail.ts.net:x")),
  JSON.stringify({
    TCP: { 10000: { TCPForward: "127.0.0.1:3773" }, 443: { TCPForward: "127.0.0.1:9000" }, 8443: { TCPForward: "unix:/x" } },
    Services: { "svc:a": web("http://127.0.0.1:3773"), "svc:b": { TCP: { 443: { TCPForward: "localhost:3773" } } } },
    Foreground: { "abc": web("3773") },
  }),
  JSON.stringify({ TCP: { 443: { TCPForward: "127.0.0.1:9000" } } }),
  JSON.stringify({ Web: {
    "a.ts.net:443": proxy("http://127.0.0.1:9000"),
    "b.ts.net:443": proxy("http://127.0.0.1:3773"),
  } }),
];
const targets = [
  { host: "127.0.0.1", port: 3773 },
  { host: "::1", port: 3773 },
  { host: "192.168.1.2", port: 3773 },
  { host: "127.0.0.1", port: 443 },
];

// The whole of `manageTailscaleServe`, against the scripted program: which
// calls it makes at the start and on the way out.
const serveOf = (value) => JSON.stringify(value === undefined ? {} : web(value, "desktop.tail.ts.net:8443"));
const ours = "http://127.0.0.1:{PORT}";
const managed = [
  { name: "empty port", serve: serveOf(), after: serveOf(ours) },
  { name: "left by an earlier run", serve: serveOf(ours), after: serveOf(ours) },
  { name: "left, and cannot be set again", serve: serveOf(ours), bg: "Access denied: serve config denied" },
  { name: "another live server", serve: serveOf("http://127.0.0.1:{LIVE}") },
  { name: "a dead port", serve: serveOf("http://127.0.0.1:{DEAD}"), after: serveOf(ours) },
  { name: "another app", serve: serveOf("http://10.0.0.9:80") },
  { name: "routes cannot be read", serve: serveOf(), serveFails: true },
  { name: "cannot be configured", serve: serveOf(), bg: "connection refused" },
  { name: "proxies to localhost only", serve: serveOf(), bg: "serve doesn't support connecting to remote destinations" },
  { name: "tailnet without https", serve: serveOf(), status: JSON.stringify(self({ CapMap: {} })) },
  { name: "not ours on the way out", serve: serveOf(), after: serveOf("http://127.0.0.1:{LIVE}") },
  { name: "under a former name", serve: serveOf(), after: JSON.stringify(web(ours, "old.tail.ts.net:8443")) },
];

const listen = async () => {
  const listener = NodeNet.createServer();
  await new Promise((done) => listener.listen(0, "127.0.0.1", done));
  return listener;
};

async function runManaged(scenario, ports) {
  const dir = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "tailscale-"));
  const fill = (text) => text.replaceAll("{PORT}", ports.PORT).replaceAll("{LIVE}", ports.LIVE).replaceAll("{DEAD}", ports.DEAD);
  NodeFs.symlinkSync(NodePath.join(here, "../it/fake-tailscale.sh"), NodePath.join(dir, "tailscale"));
  NodeFs.writeFileSync(NodePath.join(dir, "status.json"), scenario.status ?? JSON.stringify(self()));
  NodeFs.writeFileSync(NodePath.join(dir, "serve.json"), fill(scenario.serve));
  if (scenario.after) NodeFs.writeFileSync(NodePath.join(dir, "after.json"), fill(scenario.after));
  if (scenario.bg) NodeFs.writeFileSync(NodePath.join(dir, "bg.stderr"), scenario.bg);
  if (scenario.serveFails) NodeFs.writeFileSync(NodePath.join(dir, "serve.fails"), "");
  const calls = () => {
    try {
      return NodeFs.readFileSync(NodePath.join(dir, "calls"), "utf8").trim().split("\n");
    } catch {
      return [];
    }
  };
  const before = process.env.PATH;
  process.env.PATH = `${dir}:${before}`;
  const logs = [];
  const logger = Logger.layer([Logger.make(({ message }) => logs.push([message].flat()[0]))]);
  const layer = Layer.mergeAll(NodeServices.layer, NetService.layer, logger);
  const result = await Effect.runPromise(
    Effect.gen(function* () {
      const scope = yield* Scope.make("sequential");
      const published = yield* tailscale
        .manageTailscaleServe({ localPort: Number(ports.PORT), servePort: 8443 })
        .pipe(Scope.provide(scope));
      const started = calls();
      yield* Scope.close(scope, Exit.void);
      return { published, started, stopped: calls().slice(started.length) };
    }).pipe(Effect.provide(layer)),
  );
  process.env.PATH = before;
  NodeFs.rmSync(dir, { recursive: true });
  const named = (line) => line.replaceAll(ports.PORT, "{PORT}");
  return {
    ...scenario,
    published: result.published,
    started: result.started.map(named),
    // The two reads of the way out run side by side.
    stopped: result.stopped.map(named).sort(),
    logs,
  };
}

const [ourServer, live, dead] = [await listen(), await listen(), await listen()];
const ports = {
  PORT: String(ourServer.address().port),
  LIVE: String(live.address().port),
  DEAD: String(dead.address().port),
};
dead.close();
const runs = [];
for (const scenario of managed) runs.push(await runManaged(scenario, ports));
ourServer.close();
live.close();

const decoded = (effect) =>
  Effect.runPromise(effect.pipe(Effect.match({ onFailure: () => null, onSuccess: (value) => value })));
const expected = {
  status: [],
  bases: [],
  serves: [],
  managed: runs,
};
for (const input of statuses) expected.status.push({ input, parsed: await decoded(tailscale.parseTailscaleStatus(input)) });
for (const [magicDnsName, servePort] of bases) {
  let url = null;
  try {
    url = tailscale.buildTailscaleHttpsBaseUrl({ magicDnsName, servePort });
  } catch {}
  expected.bases.push({ magicDnsName, servePort, url });
}
for (const input of serves) {
  for (const target of targets) {
    for (const servePort of [443, 8443]) {
      expected.serves.push({
        input,
        target,
        servePort,
        routes: tailscale.parseTailscaleServeRoutesTo(input, target) ?? null,
        holders: tailscale.parseTailscaleServeRootHolders(input, servePort, target) ?? null,
      });
    }
  }
}
NodeFs.writeFileSync(NodePath.join(here, "expected.json"), `${JSON.stringify(expected, null, 1)}\n`);
