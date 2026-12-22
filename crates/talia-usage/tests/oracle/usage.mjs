// What `server.getUsageSummary` of upstream's real server answers for a
// made-up home with Claude transcripts and a made-up price list. Writes
// ../fixtures/usage.json; tests/it/main.rs plants the same home and compares.
//
//   crates/talia-usage/tests/oracle/regenerate.sh
import { execFileSync, spawn } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import { zstdCompressSync } from "node:zlib";

const upstream = process.env.TALIA_UPSTREAM;
const [root, port] = process.argv.slice(2);
if (!upstream || !root || !port) {
  console.error("usage: TALIA_UPSTREAM=… node usage.mjs <empty folder> <port>");
  process.exit(2);
}

const lines = (...records) => records.map((r) => `${typeof r === "string" ? r : JSON.stringify(r)}\n`).join("");
let next = 0;
/** One assistant message; `usage` as the API gives it. */
const used = (timestamp, model, usage, more = {}) => {
  next += 1;
  const { id = `msg_${next}`, ...rest } = more;
  return {
    type: "assistant",
    timestamp,
    sessionId: "s1",
    requestId: `req_${id}`,
    message: { id, model, role: "assistant", content: [], usage },
    ...rest,
  };
};
const tokens = (input, output, read = 0, write = 0, more = {}) => ({
  input_tokens: input,
  output_tokens: output,
  cache_read_input_tokens: read,
  cache_creation_input_tokens: write,
  ...more,
});
const hour = (tokens) => ({ cache_creation: { ephemeral_1h_input_tokens: tokens, ephemeral_5m_input_tokens: 0 } });
const HAIKU = "claude-haiku-4-5-20251001";

const files = {
  "home/.claude/projects/a/one.jsonl": lines(
    { type: "user", timestamp: "2026-12-10T09:00:00.000Z", sessionId: "s1", message: { role: "user", content: 'say "usage"' } },
    used("2026-12-10T09:00:01.000Z", HAIKU, tokens(10, 20, 3000, 400)),
    // A message is written once for each block, with what it had used so far.
    used("2026-12-10T09:01:00.000Z", HAIKU, tokens(5, 1, 100, 50), { id: "twice" }),
    used("2026-12-10T09:01:02.000Z", HAIKU, tokens(5, 90, 100, 50, { output_tokens_details: { thinking_tokens: 40 } }), { id: "twice" }),
    used("2026-12-10T10:30:00.000Z", "claude-opus-4-8", tokens(1000, 500, 0, 2000, hour(1500))),
    used("2026-12-10T10:31:00.000Z", "claude-opus-4-8", tokens(1000, 500, 10, 20, { speed: "fast" })),
    used("2026-12-10T10:32:00.000Z", "claude-tiered", tokens(150_000, 1000, 100_000, 0)),
    used("2026-12-10T10:33:00.000Z", "claude-tiered", tokens(150_000, 1000, 50_000, 0)),
    used("2026-12-10T10:34:00.000Z", "<synthetic>", tokens(1, 1)),
    used("2026-12-10T10:35:00.000Z", "", tokens(1, 1)),
    '{"type":"assistant","message":{"usage":',
    { type: "assistant", timestamp: "not a time", message: { id: "x", model: HAIKU, usage: tokens(1, 1) } },
    used("2026-12-10T23:30:00.000Z", HAIKU, tokens(7.9, -3, "4", null), { sessionId: "s2" }),
  ),
  // A resumed session's transcript repeats the first one's messages.
  "home/.claude/projects/a/two.jsonl": lines(
    used("2026-12-11T12:00:00.000Z", HAIKU, tokens(5, 90, 100, 50), { id: "twice", sessionId: "s3" }),
    used("2026-12-11T12:00:01.000Z", HAIKU, tokens(11, 12), { sessionId: "s3", costUSD: 0.5 }),
    used("2026-12-11T12:00:02.000Z", "claude-unknown-9", tokens(100, 10, 5, 5), { sessionId: "s3" }),
    used("2026-12-11T12:00:03.000Z", "claude-unknown-9", tokens(100, 10), { sessionId: "s3", costUSD: 0.25 }),
    used("2026-12-11T12:00:04.000Z", "opus", tokens(100, 10), { sessionId: "s3" }),
  ),
  "home/.claude/projects/a/s1/subagents/agent.jsonl": lines(
    used("2026-12-11T13:00:00.000Z", "claude-sonnet-5[1m]", tokens(100, 200, 300, 400, { iterations: [{ type: "message" }, { type: "advisor_message", model: "claude-opus-4-8", input_tokens: 50, output_tokens: 60 }] })),
    { type: "assistant", timestamp: "2026-12-11T13:00:01.000Z", message: { model: "claude-nocache", usage: tokens(10, 10, 10) } },
    { type: "assistant", timestamp: "2026-12-11T13:00:01.000Z", message: { model: "claude-nocache", usage: tokens(10, 10, 10) } },
    used("2026-12-11T13:00:02.000Z", "alias-of-opus", tokens(10, 10)),
    used("2026-12-11T13:00:03.000Z", "anthropic.claude-bedrock", tokens(10, 10)),
    used("2026-12-11T13:00:04.000Z", "claude-disputed", tokens(10, 10)),
    used("2026-12-11T13:00:05.000Z", "claude-agreed", tokens(10, 10, 10)),
    used("2026-12-11T13:00:06.000Z", "my-model", tokens(1000, 1000, 1000, 1000)),
    used("2026-12-11T13:00:07.000Z", "work-name", tokens(1000, 1000)),
    used("2026-12-11T13:00:08.000Z", "circle-a", tokens(1000, 1000)),
  ),
  "home/.claude/projects/b/old.jsonl": lines(used("2026-11-01T12:00:00.000Z", HAIKU, tokens(1, 1))),
  "home/second/projects/c/one.jsonl": lines(used("2026-12-12T01:00:00.000Z", HAIKU, tokens(100, 100), { sessionId: "s9" })),
  "home/denied/projects/d/one.jsonl": lines(used("2026-12-12T01:00:00.000Z", HAIKU, tokens(5000, 5000))),
};
const compressed = {
  "home/.claude/projects/b/packed.jsonl.zst": lines(used("2026-12-12T02:00:00.000Z", HAIKU, tokens(9, 9), { sessionId: "s4" })),
};
/** Codex's rollouts: what a request used, and the running total after it. */
const used3 = (input, output, cached = 0, reasoning = 0) => ({
  input_tokens: input,
  cached_input_tokens: cached,
  output_tokens: output,
  reasoning_output_tokens: reasoning,
  total_tokens: input + output,
});
const at = (time) => `2026-12-11T${time}.000Z`;
const meta = (time, id, more = {}) => ({ timestamp: at(time), type: "session_meta", payload: { id, ...more } });
const turn = (time, model) => ({ timestamp: at(time), type: "turn_context", payload: { model, turn_id: "t1" } });
const tier = (time, service_tier) => ({ timestamp: at(time), type: "event_msg", payload: { type: "thread_settings_applied", thread_settings: { service_tier } } });
const count = (time, last, total) => ({
  timestamp: at(time),
  type: "event_msg",
  payload: { type: "token_count", info: { last_token_usage: last, ...(total ? { total_token_usage: total } : {}) } },
});
const ledger = (time, usage, response_id) => ({ timestamp: at(time), type: "token_usage_record", payload: { usage, ...(response_id ? { response_id } : {}) } });
const moved = lines(meta("08:00:00", "c-moved"), turn("08:00:01", "gpt-test"), count("08:00:02", used3(40, 4), used3(40, 4)), count("08:00:02", used3(40, 4)));
Object.assign(files, {
  "home/codex/sessions/2026/12/11/a.jsonl": lines(
    meta("09:00:00", "c-a", { model_provider: "openai" }),
    count("09:00:00", used3(1, 1), used3(1, 1)),
    turn("09:00:01", "gpt-test"),
    count("09:00:02", used3(1000, 100, 600, 40), used3(1000, 100, 600, 40)),
    // The same total again is no new request.
    count("09:00:03", used3(1000, 100, 600, 40), used3(1000, 100, 600, 40)),
    tier("09:00:04", "priority"),
    count("09:00:05", used3(500, 50), used3(1500, 150, 600, 40)),
    tier("09:00:06", "default"),
    // How full the context is, not a request.
    count("09:00:07", used3(0, 0), used3(1500, 150, 600, 40)),
    // A total that does not fit its request.
    count("09:00:08", used3(10, 10), used3(9000, 900)),
    // A total in no order with the request, and one without a total.
    count("09:00:09", { input_tokens: 5, output_tokens: 5, total_tokens: 99 }, used3(9005, 905)),
    count("09:00:10", used3(70, 7)),
    count("09:00:11", used3(70, 7)),
    // A new process counts from the request.
    count("09:00:12", used3(80, 8), used3(80, 8)),
    count("09:00:12", used3(80, 8), used3(80, 8)),
  ),
  "home/codex/sessions/2026/12/11/ledger.jsonl": lines(
    meta("10:00:00", "c-l"),
    turn("10:00:01", "gpt-test"),
    count("10:00:02", used3(100, 10), used3(100, 10)),
    // Two requests whose turn ended before a total reported the first.
    ledger("10:00:03", used3(200, 20)),
    ledger("10:00:04", used3(300, 30)),
    count("10:00:05", used3(300, 30), used3(600, 60)),
    ledger("10:00:06", used3(11, 1)),
    ledger("10:00:07", used3(13, 3), "resp-1"),
    count("10:00:08", used3(13, 3), used3(624, 64)),
    turn("10:00:09", "gpt-other"),
    count("10:00:10", used3(17, 7), used3(641, 71)),
  ),
  "home/codex/sessions/2026/12/11/fork.jsonl": lines(
    meta("11:00:00", "c-f", { forked_from_id: "c-a" }),
    turn("11:00:00", "gpt-test"),
    count("11:00:00", used3(1000, 100), used3(1000, 100)),
    count("11:00:00", used3(500, 50), used3(1500, 150)),
    count("11:00:09", used3(21, 2), used3(1521, 152)),
  ),
  "home/codex/sessions/2026/12/11/moved.jsonl": moved,
  "home/codex/archived_sessions/moved.jsonl": moved,
  "home/.pi/agent/sessions/x/a.jsonl": lines(
    { type: "session", version: 3, id: "p-a", timestamp: at("12:00:00") },
    { type: "message", id: "m1", timestamp: at("12:00:01"), message: { role: "assistant", provider: "anthropic", model: "claude-opus-4-8", usage: { input: 100, output: 10, cacheRead: 20, cacheWrite: 30, cacheWrite1h: 40, reasoning: 99, cost: { total: 0.02 } } } },
    { type: "message", id: "m2", timestamp: at("12:00:02"), message: { role: "assistant", provider: "anthropic", model: "asked", responseModel: "claude-opus-4-8", usage: { input: 1000.7, output: -1, cost: { total: 0 } } } },
    { type: "message", id: "m3", timestamp: at("12:00:03"), message: { role: "toolResult", usage: { input: 5, output: 5 } } },
    { type: "usage", id: "m4", timestamp: at("12:00:04"), provider: "nobody", model: "unknown", usage: { output: 3 } },
    { type: "compaction", id: "m5", timestamp: at("12:00:05"), usage: { input: 7, cost: { total: 0.5 } } },
    { type: "message", id: "m6", timestamp: at("12:00:06"), message: { role: "assistant", provider: "anthropic", model: "claude-opus-4-8", usage: {} } },
    { type: "message", id: "m7", timestamp: at("12:00:07"), message: { role: "user", usage: { input: 1 } } },
  ),
  "home/pi launched/b.jsonl": lines(
    { type: "session", version: 3, id: "p-b", timestamp: at("12:00:00") },
    // A fork keeps the ids and times of what it copied.
    { type: "message", id: "m1", timestamp: at("12:00:01"), message: { role: "assistant", provider: "anthropic", model: "claude-opus-4-8", usage: { input: 100, output: 10, cacheRead: 20, cacheWrite: 30, cacheWrite1h: 40, cost: { total: 0.02 } } } },
    { type: "message", id: "m8", timestamp: at("13:00:00"), message: { role: "assistant", provider: "anthropic", model: "claude-opus-4-8", usage: { input: 2, output: 2 } } },
  ),
});
const million = (input, output, more = {}) => ({ input_cost_per_token: input / 1e6, output_cost_per_token: output / 1e6, ...more });
const prices = {
  sample_spec: { input_cost_per_token: "a number" },
  [HAIKU]: million(1, 5, { cache_read_input_token_cost: 1e-7, cache_creation_input_token_cost: 1.25e-6, cache_creation_input_token_cost_above_1hr: 2e-6 }),
  "claude-opus-4-8": million(5, 25, { cache_read_input_token_cost: 5e-7, cache_creation_input_token_cost: 6.25e-6, cache_creation_input_token_cost_above_1hr: 1e-5, provider_specific_entry: { us: 1.1, fast: 6 } }),
  "claude-tiered": million(3, 15, { cache_read_input_token_cost: 3e-7, input_cost_per_token_above_200k_tokens: 6e-6, output_cost_per_token_above_200k_tokens: 2.25e-5 }),
  "anthropic/claude-sonnet-5": million(3, 15, { cache_read_input_token_cost: 3e-7, cache_creation_input_token_cost: 3.75e-6 }),
  "reseller/claude-sonnet-5": million(9, 45),
  "claude-nocache": million(2, 4),
  "anthropic/alias-of-opus": { alias_of: "Claude-Opus-4-8" },
  "alias-of-opus": { alias_of: "anthropic/alias-of-opus" },
  "anthropic.claude-bedrock": million(1, 1),
  "one/claude-disputed": million(1, 1),
  "two/claude-disputed": million(2, 1),
  "one/claude-agreed": million(1, 1),
  "two/claude-agreed": million(1, 1, { cache_read_input_token_cost: 1e-6 }),
  "no-output": { input_cost_per_token: 1 },
  "gpt-test": million(2, 8, { cache_read_input_token_cost: 2e-7, input_cost_per_token_priority: 4e-6, output_cost_per_token_priority: 1.6e-5, cache_read_input_token_cost_priority: 4e-7 }),
};

const accounts = {
  claudeAgent: { driver: "claudeAgent", usageAccess: "allowed" },
  second: { driver: "claudeAgent", usageAccess: "allowed", config: { homePath: "~/second" } },
  again: { driver: "claudeAgent", usageAccess: "allowed", config: { homePath: "{root}/home/linked" } },
  denied: { driver: "claudeAgent", usageAccess: "denied", config: { homePath: "~/denied" } },
  unasked: { driver: "claudeAgent", config: { homePath: "~/unasked" } },
  empty: { driver: "claudeAgent", usageAccess: "allowed", environment: [{ name: "CLAUDE_CONFIG_DIR", value: "~/empty", sensitive: false }] },
  off: { driver: "claudeAgent", usageAccess: "allowed", enabled: false, config: { homePath: "~/denied" } },
  codex: { driver: "codex", usageAccess: "allowed", config: { homePath: "~/codex" } },
  "codex-unasked": { driver: "codex", config: { homePath: "~/codex-new" } },
  pi: { driver: "pi", enabled: true, usageAccess: "allowed", config: { launchArgs: "--session-dir {root}/home/pi\\ launched" } },
};
const settings = {
  usagePriceOverrides: {
    "my-model": { inputCostPerMillionTokens: 10, outputCostPerMillionTokens: 20, cacheReadCostPerMillionTokens: 1 },
  },
  usageModelAliases: { "work-name": "between", between: "claude-opus-4-8", "circle-a": "circle-b", "circle-b": "circle-a" },
};
const days = { sinceDay: "2026-12-10", untilDay: "2026-12-12", timeZone: "UTC" };
const hours = { ...days, resolution: "hour", sinceTime: "2026-12-10T09:30:00.000Z", untilTime: "2026-12-11T09:30:00.000Z" };
const inputs = {
  "three days": days,
  "one day in Berlin": { sinceDay: "2026-12-11", untilDay: "2026-12-11", timeZone: "Europe/Berlin" },
  "an unknown zone": { ...days, timeZone: "Nowhere/Land" },
  "by the hour": hours,
  "only one model": { ...days, modelFilter: { include: [{ model: HAIKU }, { provider: "claude", model: HAIKU }], exclude: [] } },
  "without a model": { ...days, modelFilter: { exclude: [{ provider: "claude", model: HAIKU }, { provider: "codex", model: "claude-opus-4-8" }] } },
  "without a Codex model": { ...days, modelFilter: { exclude: [{ provider: "codex", model: "gpt-test" }] } },
  "a quiet week": { sinceDay: "2026-12-13", untilDay: "2026-12-19", timeZone: "UTC" },
  "backwards": { ...days, sinceDay: "2026-12-13" },
  "hours without a time": { ...hours, sinceTime: "soon" },
  "too many hours": { ...hours, untilTime: "2026-12-12T09:30:00.000Z" },
};

const fill = (value) => JSON.parse(JSON.stringify(value).replaceAll("{root}", root));
const blank = (value) => JSON.parse(JSON.stringify(value).replaceAll(root, "{root}"));
/** Without what differs from one run to the next. */
const settled = (exit) => {
  if (exit._tag !== "Success") return exit;
  const { readAt, revision, scanDurationMs, pricing, sources, ...value } = exit.value;
  return {
    _tag: exit._tag,
    value: {
      ...value,
      pricing: { ...pricing, fetchedAt: "now" },
      sources: sources.map((source) => ({ ...source, fingerprint: { ...source.fingerprint, volumeId: "" } })),
    },
  };
};
const write = (name, bytes) => {
  const file = path.join(root, name);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, bytes);
};
for (const [name, text] of Object.entries(files)) write(name, text);
for (const [name, text] of Object.entries(compressed)) write(name, zstdCompressSync(Buffer.from(text)));
fs.symlinkSync("second", path.join(root, "home/linked"));
const base = path.join(root, "base");
const cwd = path.join(root, "cwd");
fs.mkdirSync(cwd);
write(
  "base/userdata/settings.json",
  JSON.stringify({ enableProviderUpdateChecks: false, providerInstances: fill(accounts), ...settings }),
);
// Fetched just now, so the server asks nobody for a newer list.
write("base/userdata/usage-model-rates.json", JSON.stringify({ fetchedAtMs: Date.now() + 30_000, document: prices }));

const env = { PATH: `${path.dirname(process.execPath)}:/usr/bin:/bin`, HOME: path.join(root, "home"), T3CODE_HOST_ID: "this-machine" };
const bin = path.join(upstream, "apps/server/src/bin.ts");
const log = fs.openSync(path.join(root, "server.log"), "w");
const server = spawn(process.execPath, [bin, "serve", "--port", port, "--host", "127.0.0.1", "--base-dir", base], {
  cwd,
  env,
  stdio: ["ignore", log, log],
});
const sleep = (millis) => new Promise((resolve) => setTimeout(resolve, millis));

async function main() {
  const origin = `127.0.0.1:${port}`;
  for (let tries = 0; ; tries++) {
    const up = await fetch(`http://${origin}/.well-known/t3/environment`).then((r) => r.ok, () => false);
    if (up) break;
    if (tries > 240 || server.exitCode !== null) throw new Error("upstream did not start; see server.log");
    await sleep(500);
  }
  const token = execFileSync(process.execPath, [bin, "auth", "session", "issue", "--base-dir", base, "--token-only"], {
    cwd,
    env,
    encoding: "utf8",
  }).trim();
  const socket = new WebSocket(`ws://${origin}/ws?orchestrationProtocol=2`, {
    headers: { authorization: `Bearer ${token}` },
  });
  const pending = new Map();
  socket.addEventListener("message", (event) => {
    const frame = JSON.parse(String(event.data));
    if (frame._tag === "Exit") pending.get(String(frame.requestId))?.(frame.exit);
  });
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve);
    socket.addEventListener("error", () => reject(new Error("the socket did not open")));
  });
  let id = 0;
  const call = async (tag, payload) => {
    const requestId = String(++id);
    const exit = new Promise((resolve) => pending.set(requestId, resolve));
    socket.send(JSON.stringify({ _tag: "Request", id: requestId, tag, payload, headers: [] }));
    return await exit;
  };

  const answers = {};
  for (const [name, input] of Object.entries(inputs)) {
    const exit = await call("server.getUsageSummary", input);
    answers[name] = { input, exit: settled(blank(exit)) };
    if (exit._tag !== "Success") continue;
    const again = await call("server.getUsageSummary", { ...input, ifRevision: exit.value.revision });
    if (again.value.notModified !== true || again.value.buckets.length > 0) throw new Error(`${name}: no revision`);
  }
  socket.close();
  const recorded = { files, compressed, prices, accounts, settings, answers };
  fs.writeFileSync(path.join(import.meta.dirname, "../fixtures/usage.json"), `${JSON.stringify(recorded, null, 1)}\n`);
}

let code = 0;
try {
  await main();
} catch (error) {
  console.error(error);
  code = 1;
}
server.kill("SIGINT");
await Promise.race([new Promise((resolve) => server.once("exit", resolve)), sleep(10_000)]);
if (server.exitCode === null) server.kill("SIGKILL");
process.exit(code);
