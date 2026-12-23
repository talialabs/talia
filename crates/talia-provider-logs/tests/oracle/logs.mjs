// Runs upstream's own provider logs over invented records and writes what it
// keeps, cuts, takes out, names, rotates and deletes to ../upstream/logs.json:
//   . scripts/upstream-env.sh
//   node crates/talia-provider-logs/tests/oracle/logs.mjs
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import { createRequire } from "node:module";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const server = path.join(process.env.TALIA_UPSTREAM, "apps/server");
const require = createRequire(path.join(server, "package.json"));
const dependency = (name) => import(pathToFileURL(require.resolve(name)).href);
const source = (file) => import(pathToFileURL(path.join(server, file)).href);

const Effect = await dependency("effect/Effect");
const NodeServices = await dependency("@effect/platform-node/NodeServices");
const logger = await source("src/provider/EventNdjsonLogger.ts");
const codex = await source("src/orchestration-v2/Adapters/CodexAdapter.ts");
const { makeAsyncRotatingFileSink } = await import(
  pathToFileURL(path.join(process.env.TALIA_UPSTREAM, "packages/shared/src/logging.ts")).href
);
const run = (effect) => Effect.runPromise(effect.pipe(Effect.provide(NodeServices.layer)));
const scratch = () => fs.mkdtempSync(path.join(os.tmpdir(), "talia-provider-logs-"));

// Large records are written as recipes, which the tests expand the same way:
// {"$text":[unit,count]}, {"$list":[count,item]}, {"$keys":count},
// {"$deep":levels}.
function expand(value) {
  if (Array.isArray(value)) return value.map(expand);
  if (value === null || typeof value !== "object") return value;
  if (value.$text) return value.$text[0].repeat(value.$text[1]);
  if (value.$list) return Array.from({ length: value.$list[0] }, () => expand(value.$list[1]));
  if (value.$keys !== undefined) {
    return Object.fromEntries(Array.from({ length: value.$keys }, (_, i) => [`k${i}`, i]));
  }
  if (value.$deep !== undefined) {
    let nested = "bottom";
    for (let level = 0; level < value.$deep; level++) nested = { event: nested };
    return nested;
  }
  return Object.fromEntries(Object.entries(value).map(([key, nested]) => [key, expand(nested)]));
}
const text = (count, unit = "a") => ({ $text: [unit, count] });

// A long answer is recorded as its digest.
const short = (answer) =>
  answer.length <= 2000
    ? answer
    : { length: answer.length, sha256: crypto.createHash("sha256").update(answer).digest("hex") };

// --- which records are kept ---

const native = (event) => ["native", event];
const frame = (stage, payload) => native({ stage, payload });
const update = (sessionUpdate) =>
  native({ method: "session/update", payload: { update: { sessionUpdate } } });
const part = (type, state) =>
  native({ type: "message.part.updated", payload: { properties: { part: { type, state } } } });
const interaction = (inner) => native({ type: "interaction.update", update: inner });
const persisted = [
  native(null),
  native("text"),
  native(3),
  native([1]),
  native({ type: "content.delta" }),
  ["canonical", { type: "item.updated" }],
  ["canonical", { type: "item.completed" }],
  ["canonical", { method: "item/agentMessage/delta" }],
  ["orchestration", { type: "content.delta" }],
  frame("raw", { method: "turn/started" }),
  frame("decoded", { method: "turn/started" }),
  frame("decoded", { method: "item/agentMessage/delta" }),
  frame("decoded", { method: "turn/diff/updated" }),
  frame("decoded", { method: "claude/stream_event/content_block_delta/text" }),
  frame("decode_failed", { method: "item/agentMessage/delta" }),
  native({ event: { stage: "raw" } }),
  native({ event: { stage: "decoded", payload: { method: "item/plan/delta" } } }),
  native({ event: "not an object", stage: "raw" }),
  native({ type: "system", subtype: "thinking_tokens" }),
  native({ type: "system", subtype: "init" }),
  native({ type: "message.part.delta" }),
  native({ type: "stream_event", event: { type: "content_block_delta" } }),
  native({ type: "stream_event", event: { type: "content_block_start" } }),
  interaction(undefined),
  interaction({ type: "text-delta" }),
  interaction({ type: "tool-call-completed" }),
  interaction({ type: "tool-call-delta" }),
  interaction({ type: "tool-call-delta", taskUpdate: { type: "thinking-delta" } }),
  update("agent_message_chunk"),
  update("agent_thought_chunk"),
  update("tool_call"),
  native({ method: "session/update" }),
  part("text"),
  part("reasoning"),
  part("tool", { status: "running" }),
  part("tool", { status: "completed" }),
  part("tool"),
  part("file"),
  native({ type: "message.part.updated", payload: {} }),
].map(([stream, event]) => ({
  stream,
  event: event === undefined ? null : event,
  kept: logger.shouldPersistProviderEvent(stream, event),
}));

// --- how large a record may be ---

const summed = {
  provider: "p",
  kind: "protocol",
  dropped: "this field is not in a summary",
  message: text(1500),
  event: { method: "thread/read", result: { turns: [1, 2, 3], thread: { id: "t", status: null } } },
  error: { code: -32000, message: "no", willRetry: false },
};
const bounded = [
  { id: 1, message: "small" },
  "a bare string",
  { a: text(65535) },
  { a: text(65536) },
  { ...summed, filler: text(70000) },
  { type: "t", filler: text(32768, "é") },
  { type: "t", filler: text(32769, "😀") },
  { type: "t", items: { $list: [1023, 0] } },
  { type: "t", items: { $list: [1024, 0] } },
  { $keys: 1024 },
  { $keys: 1025 },
  { $deep: 16 },
  { $deep: 17 },
  { $deep: 40 },
  { method: "m", params: { $list: [2000, "x"] }, message: text(1024), error: text(1025), code: 4 },
  {
    message: text(1000),
    error: text(1000),
    reason: "left out",
    content: text(1000),
    thread: { message: text(1000), error: text(1000), content: text(1000), id: text(1000) },
    turn: { message: text(1000), error: text(1000), content: text(1000) },
    filler: text(70000),
  },
  { event: { event: { event: { event: { event: { event: { event: { id: 7 } } } } } } }, filler: text(70000) },
].map((recipe) => ({
  event: recipe,
  bounded: short(JSON.stringify(logger.boundProviderEventForLogging(expand(recipe)))),
}));

// --- what Codex's records keep ---

const written = [];
const protocolLogger = codex.makeCodexAppServerProtocolLogger({
  providerSessionId: "session-1",
  nativeEventLogger: {
    write: (record) => Effect.sync(() => written.push(record)),
  },
});
const secrets = [
  { method: "a", params: { apiKey: "k", api_key: "k", "X-API-Key": "k", accessToken: "t" } },
  { method: "a", params: { refresh_token: "t", Authorization: "a", password: "p", clientSecret: "s" } },
  { method: "a", params: { max_tokens: 10, tokenUsage: { input: 1 }, secrets: "kept by upstream" } },
  { method: "a", params: { token: { nested: true }, password: 12, secret: null } },
  { method: "a", params: { text: "Bearer abc", also: "bearer\tabc", not: "Bearerabc", nor: " Bearer abc" } },
  { method: "a", params: { env: { PATH: "/bin", HOME: "/h" }, http_headers: { "X-Team": "v" } } },
  { method: "a", params: { env: "production", list: [{ authorization: "a" }, "Bearer b"] } },
  { method: "a", params: { args: '{"apiKey":"k","n":1.0,"deep":["{\\"token\\":\\"t\\"}"]}' } },
  { method: "a", params: { args: '  [{"password": "p"}]  ', broken: "{not json}", plain: "{}" } },
  { method: "a", params: { big: JSON.stringify({ token: "t", filler: "a".repeat(5000) }) } },
  { method: "a", params: { filler: text(70000), apiKey: "k" } },
];
const redacted = [];
for (const payload of secrets) {
  written.length = 0;
  await Effect.runPromise(
    protocolLogger({ direction: "outgoing", stage: "decoded", payload: expand(payload) }),
  );
  redacted.push({ payload, record: short(JSON.stringify(written[0])) });
}

// --- the names of the files ---

const threads = [
  "thread-1",
  "  Thread One  ",
  "thread:delegated-task:command%3Amcp%3Aabc",
  "a__b--c..d",
  "__a__",
  "-_-",
  "...",
  "",
  "pending",
  "_pending",
  "Ünïcode ÅB İ",
  "x".repeat(80),
  "x".repeat(81),
  "x".repeat(79) + "-y",
  "delegated:" + "p".repeat(90) + ":1",
  "delegated:" + "p".repeat(90) + ":2",
  "😀".repeat(41),
  "a" + "😀".repeat(40),
  "../../etc/passwd",
].map((thread) => ({
  thread,
  file: path.basename(logger.providerThreadLogPath("/logs/provider/events.log", thread)),
}));

// --- the lines and the files ---

const listing = (folder) =>
  Object.fromEntries(
    fs
      .readdirSync(folder)
      .sort()
      .map((name) => [name, fs.readFileSync(path.join(folder, name), "utf8")]),
  );
const untimed = (files) =>
  Object.fromEntries(
    Object.entries(files).map(([name, content]) => [
      name,
      content.replace(/^\[[^\]]+\] /gm, "[] "),
    ]),
  );
const writeAll = async (options, records) => {
  const folder = scratch();
  await run(
    Effect.gen(function* () {
      const store = yield* logger.makeEventNdjsonLogStore(path.join(folder, "events.log"), options);
      for (const [stream, thread, event] of records) {
        yield* store.logger(stream).write(expand(event), thread);
      }
      yield* store.close();
    }),
  );
  const files = untimed(listing(folder));
  fs.rmSync(folder, { recursive: true });
  return Object.fromEntries(Object.entries(files).map(([name, content]) => [name, short(content)]));
};
const lineRecords = [
  ["native", "thread-1", { id: 1, message: "hello", number: 1e21, ratio: 0.5, 2: "first" }],
  ["canonical", "thread-1", { type: "item.completed" }],
  ["orchestration", null, { type: "content.delta" }],
  ["native", "thread-1", { type: "content.delta" }],
  ["native", "Other Thread", { text: "é 😀 \u0001 \u2028" }],
  // Within the bound as characters, above it once written.
  ["native", "thread-1", { type: "t", filler: text(30000, "\u0001") }],
  ["native", "thread-1", { type: "t", filler: text(30000, "é") }],
  ["native", "thread-1", { type: "t", filler: text(40000, "é") }],
  ["native", "thread-1", { type: "t", filler: text(70000), message: "too large" }],
];
const rotating = [1, 2, 3, 4, 5, 6, 7, 8, 9].map((id) => [
  "native",
  "thread-1",
  { id, filler: text(id === 5 ? 300 : 20) },
]);
const lines = [
  { options: {}, records: lineRecords },
  { options: { maxBytes: 160, maxFiles: 2 }, records: rotating },
];
for (const example of lines) example.files = await writeAll(example.options, example.records);

// --- rotation and recovery ---

const sinkCases = [
  { name: "a first write", before: {}, writes: ["123456789012345"] },
  { name: "rotation", before: {}, writes: ["aaaa", "bbbb", "cccc", "dddd", "eeee", "ffff", "gggg", "hhhh", "iiii"] },
  { name: "an empty write", before: { "s.log": "x" }, writes: [""] },
  { name: "stopped after the file was staged", before: { "s.log.rotating": "staged", "s.log.1": "one" }, writes: [] },
  { name: "staged beside a new file", before: { "s.log": "new", "s.log.rotating": "staged", "s.log.1": "one", "s.log.3": "three" }, writes: [] },
  {
    name: "stopped while the backups moved",
    before: {
      "s.log.rotating": "staged",
      "s.log.rotating.json": '{"oldest":3,"backups":[3,2,1]}',
      "s.log.rotating.oldest": "three",
      "s.log.3": "two",
      "s.log.1": "one",
    },
    writes: ["next"],
  },
  {
    name: "stopped after it was published",
    before: {
      "s.log.rotating.json": '{"oldest":3,"backups":[3,2,1]}',
      "s.log.rotating.oldest": "three",
      "s.log.1": "staged",
      "s.log.2": "one",
      "s.log.3": "two",
    },
    writes: ["next"],
  },
  { name: "a plan half written", before: { "s.log": "new", "s.log.rotating": "staged", "s.log.rotating.json.tmp": "{" }, writes: [] },
  { name: "a plan that is not one", before: { "s.log.rotating": "staged", "s.log.rotating.json": "{" }, writes: ["next"] },
  {
    name: "too many backups",
    before: { "s.log.1": "1", "s.log.3": "3", "s.log.4": "4", "s.log.12": "12", "s.log.05": "05", "s.log.x": "x", "s.log.4.5": "4.5", "t.log.9": "9" },
    writes: [],
  },
];
const sinks = [];
for (const { name, before, writes } of sinkCases) {
  const folder = scratch();
  for (const [file, content] of Object.entries(before)) {
    fs.writeFileSync(path.join(folder, file), content);
  }
  // The sink the store writes through.
  const failed = await run(
    Effect.gen(function* () {
      const filePath = path.join(folder, "s.log");
      const sink = yield* makeAsyncRotatingFileSink({ filePath, maxBytes: 10, maxFiles: 3 });
      let failed = false;
      for (const chunk of writes) {
        yield* sink.write(chunk).pipe(
          Effect.catch(() => Effect.sync(() => void (failed = true))),
        );
      }
      return failed;
    }),
  );
  sinks.push({ name, before, writes, failed, after: listing(folder) });
  fs.rmSync(folder, { recursive: true });
}

// --- what is deleted ---

const MB = 1024 * 1024;
const DAY = 24 * 60 * 60 * 1000;
const header = "[2026-01-01T00:00:00.000Z] NTIVE: {}\n";
// [name, age in days, size in MB, first bytes]
const retentionCases = [
  [
    ["events.old.log", 15, 0],
    ["events.old.log.1", 15, 0],
    ["events.young.log", 13, 0],
    ["events.mixed.log", 1, 0],
    ["events.mixed.log.1", 30, 0],
    ["events.txt", 30, 0],
    ["notes.log", 30, 0, "not ours\n"],
    ["legacy.log", 30, 0, header],
    ["legacy.log.2", 30, 0, header],
  ],
  [
    ["events.a.log", 3, 200],
    ["events.b.log", 2, 200],
    ["events.c.log", 1, 200],
    ["events.d.log", 4, 1],
    ["notes.log", 9, 900, "not ours\n"],
  ],
  [
    ["events.b.log", 2, 300],
    ["events.a.log", 2, 300],
  ],
  [
    ["events.a.log", 20, 0],
    ["events.a.log.1", 20, 0],
    ["events.a.log.rotating", 1, 0],
    ["events.a.log.rotating.json", 20, 0],
    ["events.b.log.rotating", 20, 0],
    ["events.b.log.rotating.oldest", 20, 0],
    ["events.b.log.rotating.json.tmp", 20, 0],
    ["events.c.rotating", 30, 0],
    ["other.log.rotating", 30, 0],
  ],
  [
    ["events.a.log", 5, 300],
    ["events.a.log.1", 3, 0],
    ["events.b.log", 4, 300],
  ],
];
const retention = [];
for (const files of retentionCases) {
  const folder = scratch();
  const now = Date.now();
  for (const [name, age, size, start = header] of files) {
    const file = path.join(folder, name);
    fs.writeFileSync(file, start);
    if (size > 0) fs.truncateSync(file, size * MB);
    fs.utimesSync(file, (now - age * DAY) / 1000, (now - age * DAY) / 1000);
  }
  await run(
    Effect.gen(function* () {
      const store = yield* logger.makeEventNdjsonLogStore(path.join(folder, "events.log"));
      yield* store.close();
    }),
  );
  retention.push({ files, kept: fs.readdirSync(folder).sort() });
  fs.rmSync(folder, { recursive: true });
}

const recorded = { persisted, bounded, redacted, threads, lines, sinks, retention };
fs.mkdirSync(path.join(here, "../upstream"), { recursive: true });
fs.writeFileSync(path.join(here, "../upstream/logs.json"), `${JSON.stringify(recorded, null, 1)}\n`);
