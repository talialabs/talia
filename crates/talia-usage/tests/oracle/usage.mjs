// What `server.getUsageSummary` of upstream's real server answers for a
// made-up home with Claude transcripts and a made-up price list. Writes
// ../fixtures/usage.json; tests/it/main.rs plants the same home and compares.
//
//   crates/talia-usage/tests/oracle/regenerate.sh
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import { DatabaseSync } from "node:sqlite";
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
  "home/codex/sessions/2026/12/11/speeds.jsonl": lines(
    meta("11:30:00", "c-s"),
    turn("11:30:01", "gpt-speedy"),
    tier("11:30:02", "ultrafast"),
    count("11:30:03", used3(1000, 100, 100), used3(1000, 100, 100)),
    // Above the threshold, where the tier has no ultrafast price of its own.
    count("11:30:04", used3(300000, 100), used3(301000, 200, 100)),
    tier("11:30:05", "fast"),
    count("11:30:06", used3(2000, 200), used3(303000, 400, 100)),
    tier("11:30:07", "flex"),
    count("11:30:08", used3(10, 1), used3(303010, 401, 100)),
    turn("11:30:09", "gpt-renamed"),
    count("11:30:10", used3(20, 2), used3(303030, 403, 100)),
    turn("11:30:11", "gpt-resold"),
    count("11:30:12", used3(30, 3), used3(303060, 406, 100)),
    turn("11:30:13", "gpt-circle"),
    count("11:30:14", used3(40, 4), used3(303100, 410, 100)),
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
/** A turn of Grok, as its `updates.jsonl` writes one. */
const turned = (time, usage, more = {}) => {
  const { session = "g-1", prompt, agent, timestamp, kind = "turn_completed" } = more;
  return {
    ...(agent === undefined ? { timestamp: timestamp ?? Date.parse(at(time)) / 1000 } : {}),
    params: {
      sessionId: session,
      ...(agent === undefined ? {} : { _meta: { agentTimestampMs: Date.parse(at(agent)) } }),
      update: { sessionUpdate: kind, ...(prompt ? { prompt_id: prompt } : {}), usage },
    },
  };
};
const grok = (inputTokens, outputTokens, more = {}) => ({ inputTokens, outputTokens, ...more });
const resumed = turned("14:00:01", grok(1000, 100, { cachedReadTokens: 400 }), { prompt: "p1" });
Object.assign(files, {
  "home/.grok/sessions/p/g-1/updates.jsonl": lines(
    turned("14:00:00", grok(1, 1), { kind: "agent_message_chunk" }),
    resumed,
    // Two models, one of which says what it cost; the other gets the rest.
    turned("14:01:00", grok(3000, 300, { costUsdTicks: 5e9, modelCalls: 3, modelUsage: {
      "grok-4": grok(2000, 200, { cachedReadTokens: 100, cacheCreationTokens: 50, reasoningTokens: 999, costUsdTicks: 2e9 }),
      "grok-mini": grok(1000, 100),
      "": grok(5, 5),
      "grok-idle": grok(0, 0),
    } }), { prompt: "p2" }),
    // Several calls share the context: each is below the tier.
    turned("14:02:00", grok(300000, 1000, { modelCalls: 4 }), { prompt: "p3" }),
    turned("14:02:30", grok(300000, 1000, { modelCalls: 1 }), { agent: "14:02:31", prompt: "p4" }),
    turned("14:03:00", grok(300000, 1000, { modelUsage: { "grok-tiered": grok(300000, 1000, { modelCalls: 2 }) } }), { prompt: "p5" }),
    // Without a prompt id two equal turns are two.
    turned("14:04:00", grok(10, 10)),
    turned("14:04:00", grok(10, 10)),
    turned("14:05:00", grok(0, 0), { prompt: "p6" }),
    '{"params":{"update":{"sessionUpdate":"turn_completed"',
  ),
  // Copied to a resumed session with a total added up wrongly: the smaller one counts.
  "home/.grok/sessions/p/g-2/updates.jsonl": lines(
    { ...resumed, params: { ...resumed.params, update: { ...resumed.params.update, usage: grok(2000, 90, { cachedReadTokens: 400 }) } } },
    turned("15:00:00", grok(500, 50, { costUsdTicks: 1e9 }), { session: "g-2", prompt: "p1" }),
  ),
  "home/.grok/sessions/p/g-2/other.jsonl": lines(turned("15:00:00", grok(9000, 9000), { prompt: "x" })),
  "home/grokwork/sessions/w/updates.jsonl": lines(turned("16:00:00", grok(70, 7), { session: "w-1", prompt: "w" })),
  "home/grokoff/sessions/w/updates.jsonl": lines(turned("16:00:00", grok(7000, 7000), { session: "o-1", prompt: "o" })),
  // Messages of an OpenCode before it had a database.
  "home/.local/share/opencode/storage/message/s/old-only.json": JSON.stringify({ role: "assistant", sessionID: "old", modelID: "gpt-test", providerID: "openai", time: { created: Date.parse(at("17:00:00")) }, tokens: { input: 100, output: 10 } }),
  "home/.local/share/opencode/storage/message/s/m-a.json": JSON.stringify({ role: "assistant", modelID: "gpt-test", time: { created: Date.parse(at("17:00:00")) }, tokens: { input: 999999, output: 10 } }),
  "home/.local/share/opencode/storage/message/s/user.json": JSON.stringify({ role: "user", time: { created: Date.parse(at("17:00:00")) }, modelID: "gpt-test", tokens: { input: 5 } }),
  "home/.local/share/opencode/storage/message/s/broken.json": "{",
  "home/opencode-bad/opencode.db": "this is not a database",
});

const sql = (value) => (value === null || value === undefined ? "NULL" : typeof value === "number" ? String(value) : `'${String(value).replaceAll("'", "''")}'`);
const row = (table, values) => `INSERT INTO ${table} (${Object.keys(values).join(", ")}) VALUES (${Object.values(values).map(sql).join(", ")})`;
const ms = (time) => Date.parse(at(time));
const data = (value) => JSON.stringify(value);
const said = (model, providerID, input, output, more = {}) => ({ role: "assistant", modelID: model, providerID, tokens: { input, output }, ...more });
const message = (id, time, value, session = "s-a") => row("message", { id, session_id: session, time_created: ms(time), time_updated: ms(time), data: typeof value === "string" ? value : data(value) });
const second = (id, session, seq, time, value, type = "assistant") => row("session_message", { id, session_id: session, type, seq, time_created: ms(time), data: data(value) });
const databases = {
  "home/.local/share/opencode/opencode.db": [
    "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT)",
    "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, seq INTEGER, time_created INTEGER, data TEXT)",
    "CREATE TABLE session_v2 (id TEXT PRIMARY KEY, fork_session_id TEXT, fork_boundary TEXT, time_created INTEGER)",
    message("m-a", "07:00:00", said("gpt-test", "openai", 1000, 100, { tokens: { input: 1000, output: 100, reasoning: 30, cache: { read: 500, write: 20 } }, time: { created: ms("07:00:01") } })),
    message("m-user", "07:00:02", { role: "user", modelID: "gpt-test", tokens: { input: 5000 } }),
    message("m-bad", "07:00:03", "{not json"),
    message("m-nomodel", "07:00:04", { role: "assistant", tokens: { input: 1 } }),
    message("m-empty", "07:00:05", said("gpt-test", "openai", 0, 0)),
    message("m-paid", "07:00:06", said("nobody-knows", "openai", 0, 0, { cost: 0.125 })),
    message("m-free", "07:00:07", said("deepseek-free", "opencode", 50, 5, { cost: 0 })),
    message("m-pickle", "07:00:08", said("big-pickle", "opencode", 50, 5, { cost: 0 })),
    message("m-zero", "07:00:09", said("claude-opus-4-8", "anthropic", 100, 10, { cost: 0 })),
    message("m-cost", "07:00:10", said("claude-opus-4-8", "anthropic", 100, 10, { cost: 0.5 })),
    message("m-go", "07:00:11", { model: { id: "mimo", providerID: "opencode-go" }, tokens: { input: 1000, output: 100 } }),
    message("m-nvidia", "07:00:12", { model: { modelID: "z-ai/glm", providerID: "nvidia" }, tokens: { input: 1000, output: 100 } }),
    message("m-old", "07:00:13", said("gpt-test", "openai", 7, 7, { time: { created: Date.parse("2026-11-01T00:00:00Z") } })),
    message("m-badtime", "07:00:14", said("gpt-test", "openai", 7, 7, { time: { created: "soon" } })),
    second("n-1", "root", 1, "08:00:00", said("gpt-test", "openai", 10, 1)),
    second("n-2", "root", 2, "08:00:01", said("gpt-test", "openai", 20, 2)),
    second("n-3", "root", 3, "08:00:02", said("gpt-test", "openai", 40, 4)),
    second("n-compact", "root", 4, "08:00:03", said("gpt-test", "openai", 80, 8), "compaction"),
    second("n-other", "root", 5, "08:00:04", said("gpt-test", "openai", 160, 16), "user"),
    row("session_v2", { id: "fork", fork_session_id: "root", fork_boundary: data({ type: "through", messageID: "n-2" }), time_created: ms("09:00:00") }),
    second("f-1", "fork", 1, "08:00:00", said("gpt-test", "openai", 10, 1)),
    second("f-2", "fork", 2, "08:00:01", said("gpt-test", "openai", 20, 2)),
    second("f-3", "fork", 3, "09:00:01", said("gpt-test", "openai", 320, 32)),
    row("session_v2", { id: "before", fork_session_id: "root", fork_boundary: data({ type: "before", messageID: "n-2" }), time_created: ms("09:30:00") }),
    second("b-1", "before", 1, "08:00:00", said("gpt-test", "openai", 10, 1)),
    second("b-2", "before", 2, "09:31:00", said("gpt-test", "openai", 640, 64)),
  ],
  "home/.local/share/opencode/opencode-work.db": [
    "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, data TEXT)",
    // Already counted from the first database.
    row("message", { id: "m-a", session_id: "s-a", data: data(said("gpt-test", "openai", 77, 7, { time: { created: ms("10:00:00") } })) }),
    row("message", { id: "w-1", session_id: "s-w", data: data(said("gpt-test", "openai", 77, 7, { time: { created: ms("10:00:00") } })) }),
    row("message", { id: "w-2", session_id: "s-w", data: data(said("gpt-test", "openai", 77, 7)) }),
  ],
  "home/.local/share/opencode/not-opencode.db": ["CREATE TABLE message (id TEXT, data TEXT)"],
  "home/opencode-empty/opencode.db": ["CREATE TABLE unrelated (id TEXT)"],
};

/** A model event of a Muse session; `recorded_at` is in microseconds. */
let events = 0;
const completed = (time, model, usage, more = {}) => {
  events += 1;
  const { kind = "model_completed", version = 1, id = `e${events}`, session = "ms-1", source, stream = "session", recorded } = more;
  return {
    schema_version: 1,
    record_type: "event",
    payload_type: "runtime.session",
    payload_schema_version: version,
    id,
    recorded_at: recorded ?? Date.parse(at(time)) * 1000 + 999,
    stream: { kind: stream, id: session },
    payload: { ...(source === undefined ? {} : { source_run_record_id: source }), event: { kind, model, usage } },
  };
};
const spent = (input_tokens, output_tokens, more = {}) => ({ input_tokens, output_tokens, ...more });
Object.assign(files, {
  "home/muse-home/sessions/ms-1/session.jsonl": lines(
    { schema_version: 1, record_type: "event", payload_type: "runtime.session", note: "model_completed" },
    completed("18:00:00", "gpt-test", spent(1000, 100, { cache_read_tokens: 600, cache_write_tokens: 100, reasoning_tokens: 40 })),
    completed("18:00:01", { model_id: "gpt-test" }, spent(100, 10, { cached_input_tokens: 500, cache_write_tokens: 5, reasoning_tokens: 99 })),
    completed("18:00:02", "gpt-test", spent(100, 10, { cached_tokens: 30 })),
    completed("18:00:03", "muse-spark", spent(100, 10), { kind: "automated_review_completed", version: 3 }),
    completed("18:00:04", "gpt-test", spent(5000, 5000), { version: 2 }),
    completed("18:00:05", "gpt-test", spent(5000, 5000), { stream: "turn" }),
    completed("18:00:06", "gpt-test", spent(5000, 5000), { source: 7 }),
    completed("18:00:07", "gpt-test", spent(0, 0)),
    completed("18:00:08", "gpt-test", spent(5000, 5000), { recorded: 1.5 }),
    completed("18:00:09", "gpt-test", spent(5000, 5000), { id: "" }),
    completed("18:00:10", "gpt-test", spent(200, 20), { source: "run-1" }),
    '{"schema_version":1,"payload":{"event":{"kind":"model_completed"',
  ),
  // A copy in another session keeps the source record's id.
  "home/muse-home/sessions/ms-2/session.jsonl": lines(completed("18:01:00", "gpt-test", spent(999, 99), { session: "ms-2", source: "run-1" })),
  "home/muse-home/sessions/ms-2/other.jsonl": lines(completed("18:01:00", "gpt-test", spent(999, 99))),
});
const programs = {
  // Muse, as far as saying where its home is.
  "home/bin/muse": `#!/bin/sh
[ "$1" = serve ] || { echo "muse 1.0.0"; exit 0; }
read -r line
id=\${line#*\\"id\\":}
id=\${id%%,*}
printf '{"jsonrpc":"2.0","id":%s,"result":{"museHome":"{root}/home/muse-home","schema":{"version":1,"fingerprint":"made-up"},"serverInfo":{"name":"muse","version":"1.0.0"},"capabilities":{}}}\\n' "$id"
while read -r line; do :; done
`,
};

// Antigravity writes protocol buffers into SQLite.
const varint = (value) => {
  const bytes = [];
  let rest = BigInt(value);
  do {
    const byte = Number(rest & 127n);
    rest >>= 7n;
    bytes.push(rest > 0n ? byte | 128 : byte);
  } while (rest > 0n);
  return Buffer.from(bytes);
};
const proto = (...fields) =>
  Buffer.concat(
    fields.flatMap(([number, value]) => {
      if (value === undefined) return [];
      if (typeof value === "number") return [varint(number * 8), varint(value)];
      const bytes = Buffer.from(value);
      return [varint(number * 8 + 2), varint(bytes.length), bytes];
    }),
  );
const moment = (time) => (time === undefined ? undefined : proto([1, Math.floor(Date.parse(at(time)) / 1000)], [2, 500_000_000]));
const counted = (u) => proto([1, u.model], [2, u.input], [3, u.output], [4, u.write], [5, u.read], [9, u.thinking], [10, u.response], [11, u.response_id], [12, u.other_id], [7, u.third_id]);
/** A row of `gen_metadata`. */
const generation = ({ usage, time, id, name, label, retries = [] }) =>
  proto([1, proto([3, id], [4, usage && counted(usage)], [9, time && proto([4, moment(time)])], [19, name], [21, label], ...retries.map((r) => [17, proto([2, counted(r)])]))]);
/** A row of `steps`. */
const step = ({ usage, time, early, id, name, label, retries = [] }) =>
  proto([1, early && moment(early)], [8, moment(time)], [9, usage && counted(usage)], [24, proto([1, id], [8, label], [12, name])], ...retries.map((r) => [28, proto([2, counted(r)])]));
const blob = (bytes) => (bytes === null ? "NULL" : `X'${bytes.toString("hex")}'`);
const conversation = ({ generations = [], steps = [], trajectory }) => [
  "CREATE TABLE gen_metadata (idx INTEGER, data BLOB)",
  "CREATE TABLE steps (idx INTEGER, metadata BLOB)",
  "CREATE TABLE trajectory_metadata_blob (data BLOB)",
  ...(trajectory ? [`INSERT INTO trajectory_metadata_blob VALUES (${blob(proto([2, moment(trajectory)]))})`] : []),
  ...generations.map((g, idx) => `INSERT INTO gen_metadata VALUES (${g.idx ?? idx}, ${blob(generation(g))})`),
  ...steps.map((s, idx) => `INSERT INTO steps VALUES (${s?.idx ?? idx}, ${blob(s === null ? null : step(s))})`),
];
const profile = (id) => createHash("sha256").update(id).digest("hex");
Object.assign(databases, {
  "home/.gemini/antigravity/conversations/s1.db": conversation({
    trajectory: "19:00:00",
    generations: [
      { time: "19:00:01", id: 1196, name: "Gemini 3.6 Flash (High)", usage: { model: 1196, input: 1000, output: 100, read: 500, write: 20, thinking: 30, response: 50, response_id: "resp-1" } },
      // A retry has its own usage, under the same generation.
      { time: "19:00:02", id: 1196, label: "gemini-3.6-flash", usage: { model: 1196, input: 10, output: 1, response_id: "resp-2" }, retries: [{ model: 1402, input: 20, thinking: 5, response: 7, other_id: "other-2" }] },
      { time: "19:00:03", id: 1196, usage: { model: 1196 } },
      // Without an id each place is a request of its own; without a time the conversation's counts.
      { id: 999, name: "model_placeholder", usage: { model: 999, input: 40, output: 4 } },
      { time: "19:00:05", name: "Claude 4.5 Sonnet", usage: { input: 50, output: 5, third_id: "third-1" } },
      { time: "19:00:06", id: 888, usage: { model: 888, input: 60, output: 6 } },
      { time: "19:00:07", usage: { input: 70, output: 7 } },
      { time: "19:00:08", name: "gemini-3-flash-agent", label: "Agent", usage: { input: 80, output: 8 } },
      { time: "19:00:09", name: "gemini-3.5-flash-b", usage: { input: 90, output: 9 } },
      { time: "19:00:10", id: 1669, name: "Gemini 4 Hydrogen Orchestrator", usage: { model: 1669, input: 91, output: 9 } },
    ],
    steps: [
      { early: "19:00:00", name: "Gemini 3.6 Flash (High)", id: 1196, usage: { model: 1196, input: 900, output: 150, read: 500, response_id: "resp-1" } },
      null,
      { idx: 4, time: "19:00:05", usage: { input: 55, output: 5, third_id: "third-1" } },
    ],
  }),
  "home/.gemini/antigravity-cli/conversations/s2.db": conversation({
    generations: [
      { time: "19:01:00", id: 999, name: "Gemini 9 Pro", usage: { model: 999, input: 100, output: 10, response_id: "resp-9" } },
      { time: "19:01:01", id: 888, name: "Gemini 3 Pro (Low)", usage: { model: 888, input: 100, output: 10 } },
      { time: "19:01:02", id: 888, name: "Gemini 4 Pro", usage: { model: 888, input: 100, output: 10 } },
      // The same request again, as a copied conversation has it.
      { time: "19:01:03", id: 1196, usage: { model: 1196, input: 2000, output: 90, response_id: "resp-1", other_id: "resp-1-other" } },
      { time: "19:01:04", usage: { input: 3, output: 1, other_id: "resp-1-other" } },
    ],
  }),
  "home/.gemini/antigravity-cli/conversation_summaries.db": ["CREATE TABLE summaries (id TEXT)"],
  "home/.gemini/antigravity-ide/conversations/broken.db": ["CREATE TABLE gen_metadata (idx INTEGER, data BLOB)", "INSERT INTO gen_metadata VALUES (0, X'ffff')"],
  "home/agy-data/deeper/s3.db": conversation({ generations: [{ time: "19:02:00", name: "claude-opus-4-6", usage: { input: 11, output: 2, response_id: "r3" } }] }),
  [`base/userdata/providers/antigravity/${profile("antigravity")}/antigravity-acp/conversations/p1.db`]: conversation({ generations: [{ time: "19:03:00", name: "gemini-3.1-pro", usage: { input: 12, output: 3, response_id: "p1" } }] }),
  "base/userdata/providers/antigravity/of-an-instance-that-is-gone/antigravity-acp/conversations/p2.db": conversation({ generations: [{ time: "19:03:01", name: "gemini-3.1-pro", usage: { input: 13, output: 4, response_id: "p2" } }] }),
  [`base/userdata/providers/antigravity/${profile("antigravity-off")}/antigravity-acp/conversations/p3.db`]: conversation({ generations: [{ time: "19:03:02", name: "gemini-3.1-pro", usage: { input: 9000, output: 9000, response_id: "p3" } }] }),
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
  "gpt-speedy": million(1, 4, {
    input_cost_per_token_priority: 2e-6, output_cost_per_token_priority: 8e-6,
    input_cost_per_token_ultrafast: 3e-6, output_cost_per_token_ultrafast: 1.2e-5, cache_read_input_token_cost_ultrafast: 3e-7,
    input_cost_per_token_above_200k_tokens: 1.5e-6, output_cost_per_token_above_200k_tokens: 6e-6,
  }),
  // A maker calls these other names of models of its own.
  "cloud/gpt-renamed": million(90, 90),
  "openai/gpt-renamed": { alias_of: "gpt-speedy" },
  "cloud/gpt-resold": million(90, 90),
  "openai/gpt-resold": { alias_of: "gpt-speedy" },
  "xai/gpt-resold": { alias_of: "gpt-test" },
  "cloud/gpt-circle": million(90, 90),
  "openai/gpt-circle": { alias_of: "openai/gpt-loop" },
  "openai/gpt-loop": { alias_of: "gpt-circle" },
  "no-output": { input_cost_per_token: 1 },
  "grok-4": million(3, 15, { cache_read_input_token_cost: 7.5e-7 }),
  "xai/grok-mini": million(1, 2),
  "grok-tiered": million(1, 2, { input_cost_per_token_above_200k_tokens: 1e-5, output_cost_per_token_above_200k_tokens: 2e-5 }),
  grok: million(2, 10),
  "opencode_go/mimo": million(0.5, 1.5),
  mimo: million(50, 50),
  "zai/glm": million(1, 3),
  "muse-spark": million(1, 4),
  "gemini-3.6-flash": million(0.5, 3, { cache_read_input_token_cost: 5e-8 }),
  "gemini-3.5-flash": million(0.3, 2),
  "gemini-3.1-pro": million(2, 12),
  "gemini-9-pro": million(4, 20),
  "claude-opus-5-5": million(5, 25),
  "claude-sonnet-4-5": million(3, 15),
  "claude-opus-4-6": million(5, 25),
  "gemini-4-hydrogen-orchestrator": million(7, 7),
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
  opencode: { driver: "opencode", enabled: true, usageAccess: "allowed" },
  "opencode-bad": { driver: "opencode", enabled: true, usageAccess: "allowed", environment: [{ name: "OPENCODE_DATA_DIR", value: "~/opencode-bad, ~/opencode-empty,~/opencode-none", sensitive: false }] },
  "opencode-unasked": { driver: "opencode", enabled: true, environment: [{ name: "XDG_DATA_HOME", value: "/nowhere", sensitive: false }] },
  grok: { driver: "grok", enabled: true, usageAccess: "allowed" },
  grokwork: { driver: "grok", usageAccess: "allowed", config: { enabled: true }, environment: [{ name: "GROK_HOME", value: "~/grokwork", sensitive: false }] },
  grokoff: { driver: "grok", usageAccess: "allowed", environment: [{ name: "GROK_HOME", value: "~/grokoff", sensitive: false }] },
  muse: { driver: "muse", enabled: true, usageAccess: "allowed", config: { binaryPath: "{root}/home/bin/muse" } },
  "muse-unasked": { driver: "muse", enabled: true, config: { binaryPath: "{root}/home/bin/muse" } },
  "muse-missing": { driver: "muse", enabled: true, usageAccess: "allowed", config: { binaryPath: "{root}/home/bin/no-muse" } },
  antigravity: { driver: "antigravity", enabled: true, usageAccess: "allowed" },
  "antigravity-data": { driver: "antigravity", enabled: true, usageAccess: "allowed", environment: [{ name: "ANTIGRAVITY_DATA_DIR", value: "~/agy-data", sensitive: false }] },
  "antigravity-off": { driver: "antigravity", enabled: false, usageAccess: "allowed" },
  "antigravity-unasked": { driver: "antigravity", enabled: true },
  pi: { driver: "pi", enabled: true, usageAccess: "allowed", config: { launchArgs: "--session-dir {root}/home/pi\\ launched" } },
};
const settings = {
  usagePriceOverrides: {
    "my-model": { inputCostPerMillionTokens: 10, outputCostPerMillionTokens: 20, cacheReadCostPerMillionTokens: 1 },
  },
  usageModelAliases: { "gemini-3.5-flash-b": "gemini-3.6-flash-medium", "work-name": "between", between: "claude-opus-4-8", "circle-a": "circle-b", "circle-b": "circle-a" },
};
// Waited for, or upstream answers before Muse has said where its sessions are.
const days = { sinceDay: "2026-12-10", untilDay: "2026-12-12", timeZone: "UTC", awaitRefresh: true };
const hours = { ...days, resolution: "hour", sinceTime: "2026-12-10T09:30:00.000Z", untilTime: "2026-12-11T09:30:00.000Z" };
const inputs = {
  "three days": days,
  "one day in Berlin": { sinceDay: "2026-12-11", untilDay: "2026-12-11", timeZone: "Europe/Berlin" },
  "an unknown zone": { ...days, timeZone: "Nowhere/Land" },
  "by the hour": hours,
  "only one model": { ...days, modelFilter: { include: [{ model: HAIKU }, { provider: "claude", model: HAIKU }], exclude: [] } },
  "without a model": { ...days, modelFilter: { exclude: [{ provider: "claude", model: HAIKU }, { provider: "codex", model: "claude-opus-4-8" }] } },
  "without a Codex model": { ...days, modelFilter: { exclude: [{ provider: "codex", model: "gpt-test" }] } },
  "a quiet week": { sinceDay: "2026-12-13", untilDay: "2026-12-19", timeZone: "UTC", awaitRefresh: true },
  "Antigravity and Muse under other names": { ...days, modelFilter: { include: [{ provider: "antigravity", model: "gemini-9-pro" }, { provider: "muse", model: "muse-spark" }, { provider: "antigravity", model: "gemini-3-flash-agent" }] } },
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
for (const [name, statements] of Object.entries(databases)) {
  fs.mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
  const database = new DatabaseSync(path.join(root, name));
  for (const statement of statements) database.exec(statement);
  database.close();
}
for (const [name, text] of Object.entries(programs)) {
  write(name, fill(text));
  fs.chmodSync(path.join(root, name), 0o755);
}
for (const [name, text] of Object.entries(compressed)) write(name, zstdCompressSync(Buffer.from(text)));
fs.symlinkSync("second", path.join(root, "home/linked"));
const base = path.join(root, "base");
const cwd = path.join(root, "cwd");
fs.mkdirSync(cwd);
write(
  "base/userdata/settings.json",
  JSON.stringify({ enableProviderUpdateChecks: false, providerInstances: fill(accounts), ...settings }),
);
// Fetched just now, so the server asks nobody for a newer list. It is written
// again for every start: a model the list lacks would have it fetched after a
// while.
const savePrices = () =>
  write("base/userdata/usage-model-rates.json", JSON.stringify({ fetchedAtMs: Date.now() + 30_000, document: prices }));
savePrices();

const env = { PATH: `${path.dirname(process.execPath)}:/usr/bin:/bin`, HOME: path.join(root, "home"), T3CODE_HOST_ID: "this-machine" };
const bin = path.join(upstream, "apps/server/src/bin.ts");
const log = fs.openSync(path.join(root, "server.log"), "w");
const sleep = (millis) => new Promise((resolve) => setTimeout(resolve, millis));
let server;

/** Starts upstream's server on the home as it is now, and connects to it. */
async function start() {
  server = spawn(process.execPath, [bin, "serve", "--port", port, "--host", "127.0.0.1", "--base-dir", base], {
    cwd,
    env,
    stdio: ["ignore", log, log],
  });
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
  return async (tag, payload) => {
    const requestId = String(++id);
    const exit = new Promise((resolve) => pending.set(requestId, resolve));
    socket.send(JSON.stringify({ _tag: "Request", id: requestId, tag, payload, headers: [] }));
    return await exit;
  };
}

async function stop() {
  if (server === undefined || server.exitCode !== null) return;
  server.kill("SIGINT");
  await Promise.race([new Promise((resolve) => server.once("exit", resolve)), sleep(10_000)]);
  if (server.exitCode === null) server.kill("SIGKILL");
}

// What is kept over a restart. Two transcripts are older than any retention
// that is tried; one of them is deleted with others.
const DAY = 86_400_000;
const NOW = Date.parse("2026-12-22T00:00:00.000Z");
/** How old the old transcripts are on the clock of the test, which stands. */
const OLD = 100;
const RETAIN = 60;
const old = {
  "home/.claude/projects/kept/old-gone.jsonl": lines(used("2026-09-15T12:00:00.000Z", HAIKU, tokens(1000, 1), { sessionId: "old-gone" })),
  "home/.claude/projects/kept/old-stays.jsonl": lines(used("2026-09-16T12:00:00.000Z", HAIKU, tokens(2000, 2), { sessionId: "old-stays" })),
};
const deleted = [
  "home/.claude/projects/kept/old-gone.jsonl",
  "home/.claude/projects/a/s1/subagents/agent.jsonl",
  "home/second",
  "home/codex/sessions",
  "home/muse-home/sessions/ms-2/session.jsonl",
  "home/.gemini/antigravity-cli/conversations/s2.db",
];
const keptAccounts = Object.fromEntries(["claudeAgent", "second", "codex", "pi", "grok", "muse", "antigravity", "opencode"].map((name) => [name, accounts[name]]));
const year = { sinceDay: "2026-08-01", untilDay: "2026-12-31", timeZone: "UTC" };

/** `days` of retention on the test's clock, on this one. */
const retention = (days) => (days === "unlimited" ? days : Math.round((Date.now() - NOW) / DAY) + days);

async function restarted(days, input) {
  write("base/userdata/settings.json", JSON.stringify({ enableProviderUpdateChecks: false, providerInstances: fill(keptAccounts), ...settings, usageHistoryRetentionDays: retention(days) }));
  savePrices();
  const call = await start();
  const exit = await call("server.getUsageSummary", input);
  if (exit._tag !== "Success") throw new Error(`restart: ${JSON.stringify(exit)}`);
  await stop();
  return exit;
}

async function kept() {
  for (const [name, text] of Object.entries(old)) {
    write(name, text);
    fs.utimesSync(path.join(root, name), new Date(NOW - OLD * DAY), new Date(NOW - OLD * DAY));
  }
  const all = await restarted("unlimited", { ...year, awaitRefresh: true });
  const saved = {};
  // What changed since the last full write is in a second file.
  for (const name of ["usage-scan-cache-v21.json", "usage-scan-cache-v21.json.changes", "usage-antigravity-cache-v1.json", "usage-opencode-cache-v1.json"]) {
    const file = path.join(base, "userdata", name);
    if (fs.existsSync(file)) saved[name] = blank(JSON.parse(fs.readFileSync(file, "utf8")));
  }
  if (!JSON.stringify(saved).includes("old-gone")) throw new Error("upstream did not save the old transcript");
  for (const name of deleted) fs.rmSync(path.join(root, name), { recursive: true });
  const steps = [
    ["after deleting", "unlimited", { ...year, awaitRefresh: true }],
    // A window nobody asked for yet, so that it is added up from what was read.
    ["for the moment", "unlimited", { ...year, sinceDay: "2026-08-02", provisional: true }],
    ["with a retention", RETAIN, { ...year, awaitRefresh: true }],
    ["without it again", "unlimited", { ...year, awaitRefresh: true }],
  ];
  const answers = { "before deleting": { input: { ...year, awaitRefresh: true }, days: "unlimited", exit: settled(blank(all)) } };
  const volumes = (exit) => JSON.stringify(exit.value.sources.map((source) => [source.fingerprint.resolvedHomePath, source.fingerprint.volumeId]));
  for (const [name, days, input] of steps) {
    const exit = await restarted(days, input);
    if (name === "after deleting" && volumes(exit) !== volumes(all)) throw new Error(`volumes: ${volumes(exit)} ${volumes(all)}`);
    answers[name] = { input, days, exit: settled(blank(exit)) };
  }
  return { files: old, oldDays: OLD, deleted, accounts: keptAccounts, saved, answers };
}

/**
 * The scan files of older versions of upstream, made from the ones it saved
 * above. In every file the first record of each transcript is doctored: the
 * answer shows it where the saved entry stood, and not where the transcript,
 * unchanged on disk, was read again.
 */
async function older({ saved }) {
  const userdata = path.join(base, "userdata");
  const forget = () => {
    for (const name of fs.readdirSync(userdata)) {
      if (/^usage-.*-cache/.test(name)) fs.rmSync(path.join(userdata, name));
    }
  };
  const full = fill(saved["usage-scan-cache-v21.json"]);
  const since = saved["usage-scan-cache-v21.json.changes"];
  if (since !== undefined && since.baseId === full.baseId) {
    const changes = fill(since);
    // Each file has its own lists of names, and a record says places in them.
    const moved = (list, at) => {
      if (typeof at !== "number") return at;
      const name = changes[list][at];
      const found = full[list].indexOf(name);
      return found >= 0 ? found : full[list].push(name) - 1;
    };
    for (const [file, entry] of Object.entries(changes.files)) {
      for (const row of [...entry.r, ...entry.t]) {
        row[1] = moved("models", row[1]);
        row[2] = moved("sessions", row[2]);
        if (row.length > 11) row[11] = moved("models", row[11]);
      }
      full.files[file] = entry;
    }
    full.sources = changes.sources;
  }
  delete full.baseId;
  // Every transcript that is still there, at a time the test can give it too. A
  // compressed one is left out: the size of its entry is another zstd's.
  const mtimes = {};
  for (const [file, entry] of Object.entries(full.files)) {
    if (file.endsWith(".zst")) delete full.files[file];
    else if (fs.existsSync(file)) {
      const at = NOW - 5 * DAY;
      fs.utimesSync(file, new Date(at), new Date(at));
      Object.assign(entry, { s: fs.statSync(file).size, m: at });
      mtimes[path.relative(root, file)] = at;
    }
  }
  const made = (version, add, change = () => {}) => {
    const document = structuredClone(full);
    document.version = version;
    for (const entry of Object.values(document.files)) if (entry.r.length > 0) entry.r[0][6] += add;
    change(document);
    return document;
  };
  const entries = (document, provider) => Object.entries(document.files).filter(([, entry]) => entry.p === provider);
  /** A message that never reached the API, which older versions saved. */
  const synthetic = (document) => {
    for (const [, entry] of entries(document, "claude")) {
      if (entry.r.length === 0) continue;
      const row = structuredClone(entry.r[0]);
      row[1] = document.models.push("<synthetic>") - 1;
      row[8] = null;
      entry.r.push(row);
    }
  };
  const malformed = (document, provider, dated) => {
    for (const [, entry] of entries(document, provider)) Object.assign(entry, dated ? { mr: 1, mt: [NOW - DAY] } : { mr: 1, mt: undefined });
  };
  const gone = (document) => {
    for (const file of Object.keys(document.files)) if (!fs.existsSync(file)) delete document.files[file];
  };
  const [deletedEntry] = Object.keys(full.files).filter((file) => !fs.existsSync(file) && full.files[file].r.length > 0);
  const changesOf = (baseId) => {
    const document = made(20, 1000);
    return { ...document, baseId, files: { [deletedEntry]: document.files[deletedEntry] } };
  };
  const cases = {
    "version 20": {
      "usage-scan-cache-v20.json": made(20, 10, (document) => {
        synthetic(document);
        malformed(document, "claude", false);
      }),
      "usage-scan-cache-v19.json": made(19, 500),
    },
    "version 18": { "usage-scan-cache-v18.json": made(18, 10, synthetic) },
    "version 14": { "usage-scan-cache-v14.json": made(14, 10, (document) => malformed(document, "codex", true)) },
    "version 13": { "usage-scan-cache-v13.json": made(13, 10) },
    "version 6": { "usage-scan-cache-v6.json": made(6, 10) },
    "version 4": { "usage-scan-cache.json": made(4, 10) },
    "version 3": { "usage-scan-cache-v5.json": made(3, 10) },
    "beside the current one": {
      "usage-scan-cache-v21.json": made(21, 10, gone),
      "usage-scan-cache-v20.json": { ...made(20, 100), baseId: "old" },
      "usage-scan-cache-v20.json.changes": changesOf("old"),
    },
    "changes of another full write": {
      "usage-scan-cache-v20.json": { ...made(20, 10), baseId: "old" },
      "usage-scan-cache-v20.json.changes": changesOf("other"),
    },
  };
  const input = { ...year, awaitRefresh: true };
  const answers = {};
  for (const [name, documents] of Object.entries(cases)) {
    forget();
    for (const [file, document] of Object.entries(documents)) fs.writeFileSync(path.join(userdata, file), JSON.stringify(document));
    const exit = await restarted("unlimited", input);
    answers[name] = { input, days: "unlimited", documents: blank(documents), exit: settled(blank(exit)) };
  }
  forget();
  return { mtimes, answers };
}

/**
 * Codex requests whose rollout says no speed, and the turns in the server's own
 * history that may tell it: the selection of the attempt's first running event.
 */
const asked = (options, model = "gpt-speedy") => ({ instanceId: "codex", model, options });
const fast = [{ id: "serviceTier", value: "fast" }];
/** name, what the first running event asked, and what differs from the plain case. */
const turns = [
  ["fast", asked(fast)],
  ["mode", asked([{ id: "fastMode", value: true }])],
  ["ultra", asked([{ id: "serviceTier", value: "ultrafast" }])],
  ["other-model", asked(fast, "gpt-test")],
  ["twice", asked(fast), { copies: 2 }],
  ["other-thread", asked(fast), { native: "someone-else" }],
  ["later", asked([]), { later: asked(fast) }],
  ["no-selection", undefined, { later: asked(fast) }],
  ["not-text", asked([{ id: "serviceTier", value: true }, { id: "fastMode", value: true }])],
  ["told", asked(fast), { rollout: "default" }],
  ["elsewhere", asked(fast), { provider: "azure" }],
  ["unknown", undefined, { absent: true }],
];

function history() {
  const rollouts = {};
  const statements = [];
  const text = (value) => `'${JSON.stringify(value).replaceAll("'", "''")}'`;
  turns.forEach(([name, selection, more = {}], index) => {
    const session = `own-${name}`;
    const size = 1000 * 2 ** index;
    rollouts[`home/codex-own/sessions/2026/12/11/${name}.jsonl`] = lines(
      meta("12:00:00", session, { model_provider: more.provider ?? "openai" }),
      { timestamp: at("12:00:01"), type: "turn_context", payload: { model: "gpt-speedy", turn_id: `turn-${name}` } },
      ...(more.rollout ? [tier("12:00:02", more.rollout)] : []),
      count("12:00:03", used3(size, size / 10), used3(size, size / 10)),
    );
    if (more.absent) return;
    for (let copy = 0; copy < (more.copies ?? 1); copy++) {
      const id = `${name}-${copy}`;
      statements.push(
        `INSERT INTO orchestration_v2_projection_provider_turns (provider_turn_id, thread_id, provider_thread_id, node_id, run_attempt_id, ordinal, status, payload_json) VALUES ('pt-${id}', 'th-${id}', 'pth-${id}', 'n-${id}', 'a-${id}', 1, 'completed', ${text({ nativeTurnRef: { driver: "codex", nativeId: `turn-${name}` } })})`,
        `INSERT INTO orchestration_v2_projection_run_attempts (attempt_id, thread_id, run_id, attempt_ordinal, root_node_id, provider, provider_thread_id, provider_turn_id, status, payload_json) VALUES ('a-${id}', 'th-${id}', 'r-${id}', 1, 'n-${id}', 'codex', 'pth-${id}', 'pt-${id}', 'completed', ${text({ nativeThreadId: more.native ?? session })})`,
      );
      [selection, more.later].forEach((modelSelection, version) => {
        if (version === 1 && more.later === undefined) return;
        const payload = { id: `r-${id}`, status: "running", activeAttemptId: `a-${id}`, ...(modelSelection ? { modelSelection } : {}) };
        statements.push(
          `INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id, stream_version, event_type, occurred_at, actor_kind, payload_json, metadata_json, application_event_version) VALUES ('e-${id}-${version}', 'thread', 'th-${id}', ${version + 1}, 'run.updated', '${at("12:00:00")}', 'server', ${text(payload)}, '{}', 2)`,
        );
      });
    }
  });
  return { rollouts, statements };
}

async function speeds() {
  const { rollouts, statements } = history();
  for (const [name, text] of Object.entries(rollouts)) write(name, text);
  const accounts = { "codex-own": { driver: "codex", usageAccess: "allowed", config: { homePath: "~/codex-own" } } };
  write("base/userdata/settings.json", JSON.stringify({ enableProviderUpdateChecks: false, providerInstances: fill(accounts), ...settings }));
  savePrices();
  const call = await start();
  // Written once the server runs: it must not try to project these events.
  const database = new DatabaseSync(path.join(base, "userdata/statev2.sqlite"));
  database.exec("PRAGMA busy_timeout = 5000");
  for (const statement of statements) database.exec(statement);
  database.close();
  const input = { sinceDay: "2026-12-11", untilDay: "2026-12-11", timeZone: "UTC", awaitRefresh: true };
  const exit = await call("server.getUsageSummary", input);
  if (exit._tag !== "Success") throw new Error(`speeds: ${JSON.stringify(exit)}`);
  await stop();
  return { files: rollouts, statements, accounts, input, exit: settled(blank(exit)) };
}

/**
 * Upstream's names for folders of a Windows drive, seen from WSL: a folder here
 * stands for the drive's mount point.
 */
async function physical() {
  const { readPhysicalSourceId } = await import(path.join(upstream, "apps/server/src/usage/usageTranscriptReader.ts"));
  const drive = path.join(root, "drive c");
  const folders = [
    "drive c/Users/User/.claude/projects",
    "drive c/Twice/a",
    "drive c/twice/a",
    "drive c/Linux/disk/a",
    "one/Users",
    "share/Users",
    "rootless/a",
  ].map((name) => path.join(root, name));
  for (const folder of folders) fs.mkdirSync(folder, { recursive: true });
  const escaped = (name) => path.join(root, name).replaceAll(" ", "\\040");
  const drvfs = (id, mountRoot, name, source, letters) =>
    `${id} 24 0:61 ${mountRoot} ${escaped(name)} rw,noatime shared:2 - 9p ${source} rw,dirsync,aname=drvfs;path=${letters};uid=1000,trans=fd`;
  const mounts = [
    "24 1 8:32 / / rw,relatime shared:1 - ext4 /dev/sdc rw,discard",
    drvfs(81, "/", "drive c", "C:\\134", "C:\\"),
    `82 81 8:48 / ${escaped("drive c/Linux")} rw - ext4 /dev/sdd rw`,
    `83 24 0:62 / ${escaped("one")} rw - drvfs d: rw`,
    drvfs(84, "/", "share", "server", "\\\\server\\share"),
    drvfs(85, "/deep/er", "rootless", "E:\\134", "e:"),
  ].join("\n");
  const scope = "0123456789abcdef0123456789abcdef";
  const info = path.join(root, "mountinfo");
  fs.writeFileSync(info, mounts);
  const asked = [
    ...folders,
    `${drive}/users/user/.CLAUDE/projects`,
    `${drive}/TWICE/a`,
    `${drive}/nothing/here`,
    drive,
    path.join(root, "base"),
  ];
  const cases = [];
  for (const dir of asked) cases.push([dir, (await readPhysicalSourceId(dir, scope, "linux", info)) ?? null]);
  return blank({ folders, mounts, scope, cases });
}

async function main() {
  const call = await start();

  const answers = {};
  for (const [name, input] of Object.entries(inputs)) {
    const exit = await call("server.getUsageSummary", input);
    answers[name] = { input, exit: settled(blank(exit)) };
    if (exit._tag !== "Success") continue;
    const again = await call("server.getUsageSummary", { ...input, ifRevision: exit.value.revision });
    if (again.value.notModified !== true || again.value.buckets.length > 0) throw new Error(`${name}: no revision`);
  }
  await stop();
  const overRestarts = await kept();
  const oldFiles = await older(overRestarts);
  const recorded = { files, programs, compressed, databases, prices, accounts, settings, answers, kept: overRestarts, older: oldFiles, speeds: await speeds(), physical: await physical() };
  fs.writeFileSync(path.join(import.meta.dirname, "../fixtures/usage.json"), `${JSON.stringify(recorded, null, 1)}\n`);
}

let code = 0;
try {
  await main();
} catch (error) {
  console.error(error);
  code = 1;
}
await stop();
process.exit(code);
