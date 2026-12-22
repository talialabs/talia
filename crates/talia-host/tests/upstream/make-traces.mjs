// Writes made-up trace files into traces/ and records what upstream's
// `TraceDiagnostics` makes of them, into expected/traces.json.
//
//   . scripts/upstream-env.sh
//   node crates/talia-host/tests/upstream/make-traces.mjs
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh");
const server = NodePath.join(upstream, "apps/server");
const require = NodeModule.createRequire(NodePath.join(server, "package.json"));
const load = (path) => import(NodeURL.pathToFileURL(path).href);
const dependency = (name) => load(require.resolve(name));

const DateTime = await dependency("effect/DateTime");
const Effect = await dependency("effect/Effect");
const Schema = await dependency("effect/Schema");
const NodeServices = await dependency("@effect/platform-node/NodeServices");
const Contracts = await load(NodePath.join(upstream, "packages/contracts/src/index.ts"));
const Diagnostics = await load(NodePath.join(server, "src/diagnostics/TraceDiagnostics.ts"));

const start = 1_780_000_000_000;
const nano = (millis) => `${millis}000000`;
let next = 0;
const id = (length) => String((next += 1)).padStart(length, "0");

/** One record as the server writes it; `at` and `took` are milliseconds after `start`. */
const span = (name, at, took, more = {}) =>
  JSON.stringify({
    type: "effect-span",
    name,
    kind: "internal",
    traceId: id(32),
    spanId: id(16),
    sampled: true,
    startTimeUnixNano: nano(start + at),
    endTimeUnixNano: nano(start + at + took),
    durationMs: took,
    attributes: { "rpc.method": name.replace(/^ws\.rpc\./, "") },
    events: [],
    links: [],
    exit: { _tag: "Success" },
    ...more,
  });

const failed = (cause) => ({ exit: { _tag: "Failure", cause } });
const interrupted = { exit: { _tag: "Interrupted", cause: "All fibers interrupted without error" } };
const event = (name, level, at) => ({
  name,
  timeUnixNano: at === null ? "soon" : nano(start + at),
  attributes: { "effect.logLevel": level },
});

/** The older file: `.2`. More failures and names than the lists hold. */
const oldest = [
  ...Array.from({ length: 24 }, (_, index) =>
    span(`ws.rpc.git.pull`, index * 10, 5, failed(index % 3 === 0 ? "GitCommandError: rejected" : "GitCommandError: offline")),
  ),
  ...Array.from({ length: 14 }, (_, index) => span(`ws.rpc.method.${index}`, 1000 + index, index === 13 ? 40 : 1)),
  span("ws.rpc.method.3", 1100, 90),
];

/** `.1`: exits and statuses of every kind, and events. */
const older = [
  span("ws.rpc.server.getConfig", 2000, 1.5),
  span("ws.rpc.server.getConfig", 2010, 2500.25),
  span("ws.rpc.vcs.pull", 2020, 1000, failed("  ")),
  span("ws.rpc.vcs.pull", 2030, 999.999, failed("Failure: x")),
  span("ws.rpc.subscribeServerConfig", 2040, 600000, interrupted),
  span("ws.rpc.server.getSettings", 2050, 3000, interrupted),
  span("ws.rpc.subscribeServerLifecycle", 2060, 5, { exit: { _tag: "Success" } }),
  span("otlp.failed", 2070, 3, { exit: undefined, status: { code: "2", message: " boom " } }),
  span("otlp.failed.silent", 2080, 3, { exit: undefined, status: { code: "2" } }),
  span("otlp.interrupted", 2090, 3, { exit: undefined, status: { code: "1", message: "Interrupted" } }),
  span("fiber.interrupted", 2100, 3, { exit: undefined, attributes: { "effect.fiber.interrupted": true } }),
  span("logs", 2200, 10, {
    events: [
      event("started", "Info", 2201),
      event("slow disk", "Warning", 2202),
      event("  ", "Warn", 2203),
      event("broke", "Error", 2204),
      event("gone", "Fatal", null),
      event("no level", "", 2205),
      { name: 7, attributes: { "effect.logLevel": "error" } },
      "not an event",
      { name: "no attributes" },
    ],
  }),
  ...Array.from({ length: 22 }, (_, index) =>
    span("logs.more", 2300 + index, 1, { events: [event(`warning ${index}`, "Warning", 2300 + (index % 5))] }),
  ),
];

/** The file that is written: lines that are not records, and odd numbers. */
const newest = [
  "",
  "   ",
  "not json",
  "[1,2]",
  "null",
  "17",
  "{}",
  span("", 3000, 1),
  span("no.duration", 3000, 1, { durationMs: "1" }),
  span("no.end", 3000, 1, { endTimeUnixNano: "later" }),
  span("no.ids", 3000, 1, { traceId: " " }),
  span("short.end", 3010, 1, { startTimeUnixNano: "1", endTimeUnixNano: "999999" }),
  span("long.end", 3020, 1, { endTimeUnixNano: "0000000001780000009999000000" }),
  span("too.far", 3030, 1, { endTimeUnixNano: "9".repeat(40) }),
  span("no.start", 3040, 1, { startTimeUnixNano: undefined }),
  span("ws.rpc.server.getConfig", 3050, 7),
  `${span("trailing.return", 3060, 2)}\r`,
];

const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const committed = NodePath.join(here, "traces");
NodeFS.mkdirSync(committed, { recursive: true });
const files = {
  "server.trace.ndjson": newest,
  "server.trace.ndjson.1": older,
  "server.trace.ndjson.2": oldest,
};
for (const [name, lines] of Object.entries(files)) {
  NodeFS.writeFileSync(NodePath.join(committed, name), lines.join("\n") + "\n");
}

const temporary = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-traces-"));
const codec = Schema.toCodecJson(Contracts.ServerTraceDiagnosticsResult);

const read = async (folder) => {
  const result = await Effect.runPromise(
    Diagnostics.readTraceDiagnostics({
      traceFilePath: NodePath.join(folder, "server.trace.ndjson"),
      maxFiles: 3,
      readAt: DateTime.makeUnsafe(start),
    }).pipe(Effect.provide(Diagnostics.layer), Effect.provide(NodeServices.layer)),
  );
  return JSON.parse(JSON.stringify(Schema.encodeSync(codec)(result)).replaceAll(folder, "$DIR"));
};

const folder = (name, fill) => {
  const made = NodePath.join(temporary, name);
  NodeFS.mkdirSync(made);
  fill(made);
  return made;
};
const copy = (into) => {
  for (const name of Object.keys(files)) NodeFS.copyFileSync(NodePath.join(committed, name), NodePath.join(into, name));
};

const answers = {
  files: await read(folder("files", copy)),
  // A backup that cannot be read: what the others hold, and the failure.
  "one unreadable": await read(
    folder("unreadable", (into) => {
      copy(into);
      NodeFS.mkdirSync(NodePath.join(into, "server.trace.ndjson.3"));
    }),
  ),
  "only unreadable": await read(
    folder("only", (into) => NodeFS.mkdirSync(NodePath.join(into, "server.trace.ndjson"))),
  ),
  none: await read(folder("none", () => {})),
};
NodeFS.rmSync(temporary, { recursive: true, force: true });
NodeFS.writeFileSync(NodePath.join(here, "expected/traces.json"), `${JSON.stringify(answers, null, 1)}\n`);
