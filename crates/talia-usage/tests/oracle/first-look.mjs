// What upstream's real server answers before it has read everything: from its
// saved answers after a restart, while a slow Muse has not said where its
// sessions are, and after an OpenCode database changed under it. Writes
// ../fixtures/first-look.json; tests/it/first_look.rs does the same and
// compares.
//
//   crates/talia-usage/tests/oracle/regenerate.sh
import { execFileSync, spawn } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import { DatabaseSync } from "node:sqlite";

const upstream = process.env.TALIA_UPSTREAM;
const [root, port] = process.argv.slice(2);
if (!upstream || !root || !port) {
  console.error("usage: TALIA_UPSTREAM=… node first-look.mjs <empty folder> <port>");
  process.exit(2);
}

const at = (time) => `2026-12-11T${time}.000Z`;
const ms = (time) => Date.parse(at(time));
const line = (id, time, output) =>
  `${JSON.stringify({ type: "assistant", timestamp: at(time), sessionId: "s1", requestId: `req_${id}`, message: { id, model: "claude-haiku-4-5-20251001", role: "assistant", content: [], usage: { input_tokens: 10, output_tokens: output } } })}\n`;
const files = {
  "home/.claude/projects/p/one.jsonl": line("m1", "09:00:00", 1) + line("m2", "09:00:01", 2),
  "home/second/projects/p/two.jsonl": line("m3", "10:00:00", 4),
};

const sql = (value) => (value === null ? "NULL" : typeof value === "number" ? String(value) : `'${String(value).replaceAll("'", "''")}'`);
const row = (table, values) => `INSERT INTO ${table} (${Object.keys(values).join(", ")}) VALUES (${Object.values(values).map(sql).join(", ")})`;
const said = (output) => JSON.stringify({ role: "assistant", modelID: "gpt-test", providerID: "openai", tokens: { input: 100, output } });
const message = (id, time, output, updated = time) =>
  row("message", { id, session_id: "s-a", time_created: ms(time), time_updated: ms(updated), data: said(output) });
const second = (id, time, output) =>
  row("session_message", { id, session_id: "s-b", type: "assistant", seq: 1, time_created: ms(time), data: said(output) });
const OPENCODE = "home/.local/share/opencode/opencode.db";
const database = [
  "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT)",
  "CREATE TABLE session_message (id TEXT PRIMARY KEY, session_id TEXT, type TEXT, seq INTEGER, time_created INTEGER, data TEXT)",
  message("kept", "07:00:00", 11),
  message("quiet", "07:00:01", 22),
  message("touched", "07:00:02", 33),
  message("removed", "07:00:03", 44),
  second("untimed", "07:00:04", 55),
];
// A row that changes without its time or length is not read again; where a
// table says nothing about changes, every write counts.
const changes = [
  `UPDATE message SET data = ${sql(said(99))} WHERE id = 'quiet'`,
  `UPDATE message SET data = ${sql(said(88))}, time_updated = ${ms("08:00:00")} WHERE id = 'touched'`,
  "DELETE FROM message WHERE id = 'removed'",
  message("added", "07:00:05", 66),
  `UPDATE session_message SET data = ${sql(said(77))} WHERE id = 'untimed'`,
];

// A Muse that takes a while to say where its home is.
const programs = {
  "home/bin/slow-muse": `#!/bin/sh
[ "$1" = serve ] || { echo "muse 1.0.0"; exit 0; }
read -r line
sleep 3
id=\${line#*\\"id\\":}
id=\${id%%,*}
printf '{"jsonrpc":"2.0","id":%s,"result":{"museHome":"{root}/home/muse-home","schema":{"version":1,"fingerprint":"made-up"},"serverInfo":{"name":"muse","version":"1.0.0"},"capabilities":{}}}\\n' "$id"
while read -r line; do :; done
`,
};
const sessions = {
  "home/muse-home/sessions/ms-1/session.jsonl": `${JSON.stringify({ schema_version: 1, record_type: "event", payload_type: "runtime.session", payload_schema_version: 1, id: "e1", recorded_at: ms("11:00:00") * 1000, stream: { kind: "session", id: "ms-1" }, payload: { event: { kind: "model_completed", model: "muse-spark", usage: { input_tokens: 30, output_tokens: 3 } } } })}\n`,
};

const accounts = {
  claudeAgent: { driver: "claudeAgent", usageAccess: "allowed" },
  second: { driver: "claudeAgent", usageAccess: "allowed", config: { homePath: "~/second" }, environment: [{ name: "MADE_UP_SECRET", value: "not-a-secret", sensitive: true }, { name: "UNRELATED", value: "x", sensitive: false }] },
  opencode: { driver: "opencode", enabled: true, usageAccess: "allowed" },
  pi: { driver: "pi", enabled: true, usageAccess: "allowed", config: { launchArgs: "--session-dir {root}/home/pi" } },
  codex: { driver: "codex", usageAccess: "denied" },
};
const muse = { muse: { driver: "muse", enabled: true, usageAccess: "allowed", config: { binaryPath: "{root}/home/bin/slow-muse" } } };
const settings = {
  usagePriceOverrides: { "my-model": { inputCostPerMillionTokens: 10, outputCostPerMillionTokens: 20 } },
  usageModelAliases: { "work-name": "gpt-test" },
};
const prices = {
  "claude-haiku-4-5-20251001": { input_cost_per_token: 1e-6, output_cost_per_token: 5e-6 },
  "gpt-test": { input_cost_per_token: 2e-6, output_cost_per_token: 8e-6 },
};
const days = { sinceDay: "2026-12-10", untilDay: "2026-12-12", timeZone: "UTC" };
const filtered = { ...days, timeZone: "Europe/Berlin", modelFilter: { exclude: [{ provider: "claude", model: "nothing" }] } };

const fill = (value) => JSON.parse(JSON.stringify(value).replaceAll("{root}", root));
const blank = (value) => JSON.parse(JSON.stringify(value).replaceAll(root, "{root}"));
/** Without what differs from one run to the next. */
const settled = (exit) => {
  if (exit._tag !== "Success") return exit;
  const { readAt, revision, scanDurationMs, pricing, sources, ...value } = exit.value;
  return {
    ...value,
    pricing: { ...pricing, fetchedAt: "now" },
    sources: sources.map((source) => ({ ...source, fingerprint: { ...source.fingerprint, volumeId: "" } })),
  };
};

const write = (name, bytes) => {
  const file = path.join(root, name);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, bytes);
};
for (const [name, text] of Object.entries({ ...files, ...sessions })) write(name, text);
for (const [name, text] of Object.entries(programs)) {
  write(name, fill(text));
  fs.chmodSync(path.join(root, name), 0o755);
}
const run = (statements) => {
  fs.mkdirSync(path.dirname(path.join(root, OPENCODE)), { recursive: true });
  const open = new DatabaseSync(path.join(root, OPENCODE));
  for (const statement of statements) open.exec(statement);
  open.close();
};
run(database);

const base = path.join(root, "base");
const cwd = path.join(root, "cwd");
fs.mkdirSync(cwd);
const set = (instances) =>
  write("base/userdata/settings.json", JSON.stringify({ enableProviderUpdateChecks: false, providerInstances: fill(instances), ...settings }));
// Fetched just now, so the server asks nobody for a newer list.
write("base/userdata/usage-model-rates.json", JSON.stringify({ fetchedAtMs: Date.now() + 30_000, document: prices }));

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
  return async (input) => {
    const requestId = String(++id);
    const answer = new Promise((resolve) => pending.set(requestId, resolve));
    socket.send(JSON.stringify({ _tag: "Request", id: requestId, tag: "server.getUsageSummary", payload: input, headers: [] }));
    const exit = await answer;
    if (exit._tag !== "Success") throw new Error(JSON.stringify(exit));
    return exit;
  };
}

async function stop() {
  if (server === undefined || server.exitCode !== null) return;
  server.kill("SIGINT");
  await Promise.race([new Promise((resolve) => server.once("exit", resolve)), sleep(10_000)]);
  if (server.exitCode === null) server.kill("SIGKILL");
}

const SAVED = path.join(base, "userdata/usage-summary-cache-v1.json");

/** Answers from the disk after a restart. */
async function saved() {
  set(accounts);
  let call = await start();
  const inputs = [days, filtered, { ...days, resolution: "hour", sinceTime: at("00:00:00"), untilTime: at("23:00:00") }];
  for (const input of inputs) await call({ ...input, awaitRefresh: true });
  for (let tries = 0; !fs.existsSync(SAVED) || JSON.parse(fs.readFileSync(SAVED, "utf8")).entries.length < 2; tries++) {
    if (tries > 60) throw new Error("upstream saved no answers");
    await sleep(500);
  }
  await stop();
  const file = blank(JSON.parse(fs.readFileSync(SAVED, "utf8")));
  const answers = [];
  // Each on a server that has not read its saved scan yet.
  for (const input of inputs.slice(0, 2)) {
    call = await start();
    answers.push({ input: { ...input, provisional: true }, answer: settled(blank(await call({ ...input, provisional: true }))) });
    await stop();
  }
  return { keys: file.entries.map((entry) => entry.key), contractVersion: file.contractVersion, answers };
}

/** A database that changes while the server runs. */
async function changed() {
  // Without this the first answer is the saved one of the run before, and no
  // row has been read when the database changes.
  fs.rmSync(path.join(base, "userdata/usage-opencode-cache-v1.json"), { force: true });
  set({ opencode: accounts.opencode });
  const call = await start();
  const input = { ...days, awaitRefresh: true };
  const before = settled(blank(await call(input)));
  run(changes);
  const after = settled(blank(await call(input)));
  await stop();
  return { input, before, after };
}

/** A Muse that has not said yet where its sessions are. */
async function slow() {
  fs.rmSync(path.join(base, "userdata/usage-muse-home-cache-v1.json"), { force: true });
  set({ claudeAgent: accounts.claudeAgent, ...muse });
  const call = await start();
  const meanwhile = settled(blank(await call(days)));
  const waited = settled(blank(await call({ ...days, awaitRefresh: true })));
  await stop();
  return { meanwhile: { input: days, answer: meanwhile }, waited: { input: { ...days, awaitRefresh: true }, answer: waited } };
}

async function main() {
  const restarted = await saved();
  const databases = await changed();
  const muses = await slow();
  const recorded = { files: { ...files, ...sessions }, programs, database, changes, accounts, muse, settings, prices, restarted, databases, muses };
  fs.writeFileSync(path.join(import.meta.dirname, "../fixtures/first-look.json"), `${JSON.stringify(recorded, null, 1)}\n`);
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
