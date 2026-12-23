// What upstream's real server says of made-up usage limit sources: a
// CLIProxyAPI hub and addresses that answer with quota themselves, all played
// by the server below. Writes ../fixtures/sources.json; tests/it/sources.rs plays
// the same answers to talia and compares.
//
//   crates/talia-limit-sources/tests/oracle/regenerate.sh
import { execFileSync, spawn } from "node:child_process";
import * as fs from "node:fs";
import * as http from "node:http";
import * as zlib from "node:zlib";
import * as path from "node:path";

const upstream = process.env.TALIA_UPSTREAM;
const [root, port, hubPort] = process.argv.slice(2);
if (!upstream || !root || !port || !hubPort) {
  console.error("usage: TALIA_UPSTREAM=… node sources.mjs <empty folder> <port> <hub port>");
  process.exit(2);
}
const sleep = (millis) => new Promise((resolve) => setTimeout(resolve, millis));
const host = `127.0.0.1:${hubPort}`;
const origin = `http://${host}`;
// Where nothing listens: a port that was free a moment ago. (Node refuses to
// ask low ports such as 1 at all, which says nothing of a hub that is away.)
const dead = await new Promise((resolve) => {
  const once = http.createServer().listen(0, "127.0.0.1", () => {
    const address = `127.0.0.1:${once.address().port}`;
    once.close(() => resolve(address));
  });
});

// What is answered, by `METHOD path` and, of a call passed on, the account,
// the address and the credit.
const HUB = "Bearer hub-key";
const answer = (body, more = {}) => ({ status: 200, body: typeof body === "string" ? body : JSON.stringify(body), ...more });
const passed = (body, status_code = 200) => answer({ status_code, body: typeof body === "string" ? body : JSON.stringify(body) }, { auth: HUB });
const WHAM = "https://chatgpt.com/backend-api/wham";
const CLAUDE = "https://api.anthropic.com/api/oauth/usage";
const GROK = "https://cli-chat-proxy.grok.com/v1/billing?format=credits";
const call = (index, url) => `POST /hub/v0/management/api-call ${index} ${url}`;
const window = (id, used, more = {}) => ({ id, kind: "weekly", label: id, usedPercent: used, ...more });

const account = (id, auth_index, provider, more = {}) => ({ id, auth_index, provider, ...more });
const files = [
  account("codex-a", "a1", "codex", { email: "a@example.com", id_token: { chatgpt_account_id: "ws-1", chatgpt_plan_type: "pro" } }),
  account("codex b(1)", "b1", "codex", { id_token: { plan_type: "team" } }),
  account("codex-refused", "r1", "codex", { email: "r@example.com" }),
  account("codex-odd", "o1", "codex", { email: "", id_token: { chatgpt_account_id: "  " } }),
  account("codex-off", "x1", "codex", { disabled: true }),
  account("claude-a", "c1", "claude", { email: "c@example.com" }),
  account("claude-short", "c2", "claude"),
  account("grok-week", "g1", "xai", { email: "g@example.com" }),
  account("grok-month", "g2", "xai", { email: "g2@example.com" }),
  account("grok-odd", "g3", "xai"),
  account("gemini", "m1", "gemini"),
  account("qwen", "q1", " Qwen "),
  account("nameless", "n1", "  "),
  account("iflow-off", "i1", "iflow", { disabled: true }),
];
const credit = (id, status, reset_type, expires_at) => ({ id, status, reset_type, expires_at });

const table = {
  "GET /hub/v0/management/auth-files": answer({ files }, { auth: HUB }),
  "GET /hub/v0/management/auth-files/models?name=codex-a": answer({ models: [{ id: " gpt-5 " }, { id: "" }, { id: "gpt-5-mini", name: "x" }] }, { auth: HUB }),
  "GET /hub/v0/management/auth-files/models?name=codex%20b(1)": answer({ models: [] }, { auth: HUB }),
  "GET /hub/v0/management/auth-files/models?name=claude-a": answer({ models: [{ id: "claude-opus-4-8" }] }, { auth: HUB }),
  [call("a1", `${WHAM}/usage`)]: passed({
    plan_type: "plus",
    rate_limit: {
      primary_window: { used_percent: 40.5, reset_after_seconds: 3600, limit_window_seconds: 18000 },
      secondary_window: { used_percent: 120, reset_at: 1_900_000_000, limit_window_seconds: 604800 },
    },
  }),
  [call("a1", `${WHAM}/rate-limit-reset-credits`)]: passed({
    credits: [
      credit("late", "available", "codex_rate_limits", "2031-03-01T00:00:00Z"),
      credit("gone", "available", "codex_rate_limits", "2020-01-01T00:00:00Z"),
      credit("used", "redeemed", "codex_rate_limits", "2030-01-01T00:00:00Z"),
      credit("soon", "available", "codex_rate_limits", "2030-06-01T12:30:00+02:00"),
      credit("other", "available", "weekly", "2029-01-01T00:00:00Z"),
    ],
  }),
  [call("b1", `${WHAM}/usage`)]: passed({ rate_limit: null }),
  [call("b1", `${WHAM}/rate-limit-reset-credits`)]: passed("no", 500),
  [call("r1", `${WHAM}/usage`)]: passed("secret words", 403),
  [call("r1", `${WHAM}/rate-limit-reset-credits`)]: passed({ credits: [] }),
  [call("o1", `${WHAM}/usage`)]: passed("not json"),
  [call("o1", `${WHAM}/rate-limit-reset-credits`)]: passed({ credits: [] }),
  [call("c1", CLAUDE)]: passed({
    five_hour: { utilization: 12.5, resets_at: "2030-01-01T00:00:00Z" },
    seven_day: { utilization: null, resets_at: null },
    limits: [
      { kind: "weekly_scoped", percent: 55, resets_at: "2030-01-02T03:04:05.678Z", scope: { model: { display_name: "Opus 4.8" } } },
      { kind: "session", percent: 9, scope: { model: { display_name: "Not scoped" } } },
      { kind: "weekly_scoped", percent: null, scope: { model: { display_name: "No percent" } } },
      { kind: "weekly_scoped", percent: 1, scope: null },
    ],
    extra_usage: { is_enabled: true, monthly_limit: 100, used_credits: 25, utilization: 99 },
    spend: { enabled: false },
  }),
  [call("c2", CLAUDE)]: passed({ five_hour: { utilization: 1 } }),
  [call("g1", GROK)]: passed({ config: { creditUsagePercent: 33.3, currentPeriod: { type: "USAGE_PERIOD_TYPE_WEEKLY", start: "2026-12-20T00:00:00Z", end: "2026-12-27T00:00:00.000+00:00" } } }),
  [call("g2", GROK)]: passed({ config: { currentPeriod: { type: "USAGE_PERIOD_TYPE_MONTHLY", start: "2026-12-01T00:00:00Z", end: "2027-01-01T00:00:00Z" } } }),
  [call("g3", GROK)]: passed({ config: { currentPeriod: { type: "USAGE_PERIOD_TYPE_WEEKLY", start: "2026-02-30T00:00:00Z", end: "2026-03-07T00:00:00Z" } } }),

  // Redeeming.
  [`${call("a1", `${WHAM}/rate-limit-reset-credits/consume`)} soon`]: passed({ code: "reset" }),
  "POST /hub/v0/management/reset-quota a1": answer({ ok: true }, { auth: HUB }),
  [`${call("a1", `${WHAM}/rate-limit-reset-credits/consume`)} none`]: passed({ code: "no_credit" }),
  [`${call("b1", `${WHAM}/rate-limit-reset-credits/consume`)} twice`]: passed({ code: "already_redeemed" }),
  "POST /hub/v0/management/reset-quota b1": answer("broken", { auth: HUB, status: 500 }),
  [`${call("b1", `${WHAM}/rate-limit-reset-credits/consume`)} strange`]: passed({ code: "weird" }),

  // Hubs that do not work.
  "GET /broken/v0/management/auth-files": answer({ files: [{ id: 1 }] }),
  "GET /html/v0/management/auth-files": answer("<html>"),
  "GET /moved/v0/management/auth-files": answer("", { status: 302, location: "/hub/v0/management/auth-files" }),

  // Sources that answer themselves.
  "GET /quota.json": answer({
    version: 1,
    extra: true,
    accounts: [
      { id: " team ", label: " Team ", providerInstanceId: "codex", windows: [window("w", 0, { resetsAt: "not checked", modelIds: ["x"] })] },
      { id: "two", label: "Two", windows: [] },
    ],
  }),
  "GET /quota.json?team=1": answer({ version: 1, accounts: [] }),
  "GET /private.json": answer({ version: 1, accounts: [{ id: "p", label: "P", windows: [window("w", 100, { kind: "session" })] }] }, { auth: "Bearer source-key" }),
  "GET /version.json": answer({ version: 2, accounts: [] }),
  "GET /range.json": answer({ version: 1, accounts: [{ id: "p", label: "P", windows: [window("w", 101)] }] }),
  "GET /null.json": answer({ version: 1, accounts: [{ id: "p", label: "P", windows: [window("w", 1, { resetsAt: null })] }] }),
  "GET /blank.json": answer({ version: 1, accounts: [{ id: "  ", label: "P", windows: [] }] }),
  "GET /error.json": answer("{}", { status: 500 }),
  "GET /redirect.json": answer("", { status: 307, location: "/quota.json" }),
  "GET /big.json": { status: 200, body: "", padded: 1024 * 1024 + 1 },
};
// A reset told as a time to come moves with every read; from the second read on
// it is told as a time, so that a further read finds nothing new.
const steady = {
  [call("a1", `${WHAM}/usage`)]: passed({
    plan_type: "plus",
    rate_limit: {
      primary_window: { used_percent: 40.5, reset_at: 1_900_000_000, limit_window_seconds: 18000 },
      secondary_window: { used_percent: 120, reset_at: 1_900_000_000, limit_window_seconds: 604800 },
    },
  }),
};
// What has changed by the last read.
const later = {
  [call("a1", `${WHAM}/usage`)]: passed("", 429),
  [call("b1", `${WHAM}/usage`)]: passed("", 429),
  [call("r1", `${WHAM}/usage`)]: passed("", 429),
  "GET /hub/v0/management/auth-files/models?name=codex-a": answer("", { auth: HUB, status: 404 }),
};

const hub = (more) => ({ kind: "cliproxy", url: `${origin}/hub`, managementKey: "hub-key", ...more });
const own = (file, more) => ({ kind: "http", url: `${origin}/${file}`, ...more });
const reference = { provider: "vault", reference: "op://made/up/key" };
const sources = {
  team: hub({ label: "Team hub", url: `${origin}/hub/management.html` }),
  "wrong-key": hub({ url: `${origin}/hub/`, managementKey: "nope" }),
  "no-key": hub({ url: `${origin}/hub//Management.HTML/`, managementKey: "" }),
  "by-reference": hub({ managementKey: reference }),
  broken: hub({ url: `${origin}/broken` }),
  html: hub({ url: `${origin}/html` }),
  moved: hub({ url: `${origin}/moved` }),
  nobody: hub({ url: `http://${dead}/` }),
  "no-address": hub({ url: "not an address" }),
  off: hub({ enabled: false }),
  quota: own("quota.json"),
  query: own("quota.json?team=1"),
  private: own("private.json", { managementKey: "source-key" }),
  version: own("version.json"),
  range: own("range.json"),
  null: own("null.json"),
  blank: own("blank.json"),
  error: own("error.json"),
  redirect: own("redirect.json"),
  big: own("big.json"),
  password: { kind: "http", url: `http://user:pw@${host}/quota.json` },
  ftp: { kind: "http", url: "ftp://example.invalid/quota.json" },
  "  spaced  ": { kind: "http", url: "nothing" },
  referred: own("quota.json", { managementKey: reference }),
};

const redeem = [
  ["a reset", { sourceId: "team", accountId: "codex-a", creditId: "soon" }],
  ["no credit", { sourceId: "team", accountId: "codex-a", creditId: "none" }],
  ["redeemed, not cleared", { sourceId: "team", accountId: "codex b(1)", creditId: "twice" }],
  ["a strange answer", { sourceId: "team", accountId: "codex b(1)", creditId: "strange" }],
  ["not a Codex account", { sourceId: "team", accountId: "claude-a", creditId: "soon" }],
  ["a disabled account", { sourceId: "team", accountId: "codex-off", creditId: "soon" }],
  ["an HTTP source", { sourceId: "quota", accountId: "codex-a", creditId: "soon" }],
  ["a source that is off", { sourceId: "off", accountId: "codex-a", creditId: "soon" }],
  ["no source", { sourceId: "nothing", accountId: "codex-a", creditId: "soon" }],
  ["no key", { sourceId: "no-key", accountId: "codex-a", creditId: "soon" }],
  ["a wrong key", { sourceId: "wrong-key", accountId: "codex-a", creditId: "soon" }],
];

let answers = table;
let requests = [];
const fake = http.createServer((request, response) => {
  let body = "";
  request.on("data", (chunk) => (body += chunk));
  request.on("end", () => {
    const sent = body === "" ? undefined : JSON.parse(body);
    let key = `${request.method} ${request.url}`;
    if (sent?.auth_index !== undefined) key += ` ${sent.auth_index}`;
    if (sent?.url !== undefined) key += ` ${sent.url}`;
    if (sent?.data !== undefined) key += ` ${JSON.parse(sent.data).credit_id}`;
    const headers = Object.fromEntries(["accept", "accept-encoding", "user-agent", "content-type"].map((name) => [name, request.headers[name] ?? null]));
    requests.push({ request: `${request.method} ${request.url}`, authorization: request.headers.authorization ?? null, body: sent ?? null, headers });
    const found = answers[key];
    if (!found) return response.writeHead(404).end();
    if (found.auth && request.headers.authorization !== found.auth) return response.writeHead(401).end("denied");
    // Compressed wherever the caller takes it, so that reading it is proven.
    const gzip = /\bgzip\b/.test(request.headers["accept-encoding"] ?? "");
    const answer = { "content-type": "application/json", ...(gzip ? { "content-encoding": "gzip" } : {}), ...(found.location ? { location: found.location } : {}) };
    response.writeHead(found.status, answer);
    const text = found.padded ? `{"version":1,"accounts":[]}${" ".repeat(found.padded)}` : (found.body ?? "");
    response.end(gzip ? zlib.gzipSync(text) : text);
  });
});

const base = path.join(root, "base");
const cwd = path.join(root, "cwd");
fs.mkdirSync(path.join(base, "userdata"), { recursive: true });
fs.mkdirSync(path.join(root, "home"));
fs.mkdirSync(cwd);
fs.writeFileSync(
  path.join(base, "userdata/settings.json"),
  JSON.stringify({ enableProviderUpdateChecks: false, providerHealthRefreshInterval: 0, usageLimitSources: sources }),
);
const env = { PATH: `${path.dirname(process.execPath)}:/usr/bin:/bin`, HOME: path.join(root, "home") };
const bin = path.join(upstream, "apps/server/src/bin.ts");
const log = fs.openSync(path.join(root, "server.log"), "w");
let server;
let socket;

async function start() {
  server = spawn(process.execPath, [bin, "serve", "--port", port, "--host", "127.0.0.1", "--base-dir", base], {
    cwd,
    env,
    stdio: ["ignore", log, log],
  });
  const address = `127.0.0.1:${port}`;
  for (let tries = 0; ; tries++) {
    const up = await fetch(`http://${address}/.well-known/t3/environment`).then((r) => r.ok, () => false);
    if (up) break;
    if (tries > 240 || server.exitCode !== null) throw new Error("upstream did not start; see server.log");
    await sleep(500);
  }
  const token = execFileSync(process.execPath, [bin, "auth", "session", "issue", "--base-dir", base, "--token-only"], {
    cwd,
    env,
    encoding: "utf8",
  }).trim();
  socket = new WebSocket(`ws://${address}/ws?orchestrationProtocol=2`, {
    headers: { authorization: `Bearer ${token}` },
  });
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve);
    socket.addEventListener("error", () => reject(new Error("the socket did not open")));
  });
}

async function stop() {
  socket?.close();
  if (server === undefined || server.exitCode !== null) return;
  server.kill("SIGINT");
  await Promise.race([new Promise((resolve) => server.once("exit", resolve)), sleep(10_000)]);
  if (server.exitCode === null) server.kill("SIGKILL");
}

const pending = new Map();
let id = 0;
function send(tag, payload, chunks) {
  const requestId = String(++id);
  const exit = new Promise((resolve) => pending.set(requestId, { resolve, chunks }));
  socket.send(JSON.stringify({ _tag: "Request", id: requestId, tag, payload, headers: [] }));
  return exit;
}
function listen() {
  socket.addEventListener("message", (event) => {
    const frame = JSON.parse(String(event.data));
    const waiting = pending.get(String(frame.requestId));
    if (frame._tag === "Exit") waiting?.resolve(frame.exit);
    if (frame._tag === "Chunk") {
      waiting?.chunks?.push(...frame.values);
      socket.send(JSON.stringify({ _tag: "Ack", requestId: frame.requestId }));
    }
  });
}

/** What the sources' events of a subscription say, after the `from`th. */
async function next(events, from, type = "usageLimitSourcesUpdated", full = true) {
  for (let tries = 0; tries < 600; tries++) {
    const found = events.slice(from).find((event) => event.type === type && (!full || event.payload.sources?.length > 0));
    if (found) return found;
    await sleep(100);
  }
  throw new Error(`no ${type}: ${JSON.stringify(events.slice(from).map((event) => event.type))}`);
}

const HOUR = 3_600_000;
/** Without what differs between runs. */
const blank = (value) =>
  JSON.parse(JSON.stringify(value).replaceAll(origin, "{origin}").replaceAll(host, "{host}").replaceAll(dead, "{dead}"), (key, value) => {
    if (key === "checkedAt") return "{time}";
    if (key === "resetsAt" && Math.abs(Date.parse(value) - Date.now() - HOUR) < HOUR / 4) return "{in an hour}";
    return value;
  });
const sorted = (made) => blank(made).map((one) => JSON.stringify(one)).sort().map((one) => JSON.parse(one));

async function main() {
  await new Promise((resolve) => fake.listen(Number(hubPort), "127.0.0.1", resolve));
  await start();
  listen();
  const events = [];
  const compact = [];
  send("subscribeServerConfig", { usageLimitSources: true }, events);
  send("subscribeServerConfig", { usageLimitSources: true, checkStampDeltas: true }, compact);
  const first = await next(events, 0);
  await next(compact, 0);
  const read = sorted(requests);

  answers = { ...table, ...steady };
  let seen = events.length;
  let compactSeen = compact.length;
  await send("server.refreshProviders", { limitsOnly: true });
  await next(events, seen);
  await next(compact, compactSeen);

  // Read again with nothing new: only when it was read is news.
  seen = events.length;
  compactSeen = compact.length;
  const refreshed = await send("server.refreshProviders", { limitsOnly: true });
  if (refreshed._tag !== "Success") throw new Error(JSON.stringify(refreshed));
  await next(events, seen);
  const stamps = await next(compact, compactSeen, "checkStampsUpdated", false);

  const redeemed = [];
  for (const [name, input] of redeem) {
    requests = [];
    const exit = await send("provider.consumeResetCredit", input);
    // The hub is read again after a redemption; what is asked to redeem is
    // what is compared.
    const made = requests.filter((one) => one.body?.data !== undefined || one.request.endsWith("reset-quota"));
    redeemed.push({ name, input, exit: blank(exit), requests: blank(made) });
  }

  answers = { ...table, ...steady, ...later };
  seen = events.length;
  await send("server.refreshProviders", { limitsOnly: true });
  const last = await next(events, seen);

  const fixture = {
    table,
    steady,
    later,
    sources: JSON.parse(
      JSON.stringify(sources).replaceAll(origin, "{origin}").replaceAll(host, "{host}").replaceAll(dead, "{dead}"),
    ),
    first: blank(first),
    read,
    stamps: blank(stamps),
    redeemed,
    last: blank(last),
  };
  fs.writeFileSync(path.join(import.meta.dirname, "../fixtures/sources.json"), `${JSON.stringify(fixture, null, 1)}\n`);
}

let code = 0;
try {
  await main();
} catch (error) {
  console.error(error);
  code = 1;
}
await stop();
fake.close();
process.exit(code);
