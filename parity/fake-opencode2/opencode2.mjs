// A scripted OpenCode 2: enough of `--version` and `serve` that a server built
// for the real one lists it. The shapes are those of upstream's own catalog
// tests and of the protocol's schemas. A provider instance uses it with
// `binaryPath: "opencode2"`. Every start and request is written to
// `$PARITY_SANDBOX/opencode2.log`.
import { appendFileSync, existsSync } from "node:fs";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { textRoute } from "./texts.mjs";

const VERSION = "2.3.4";
const args = process.argv.slice(2);
const sandbox = process.env.PARITY_SANDBOX ?? homedir();
const LOG = join(sandbox, "opencode2.log");
const log = (entry) => appendFileSync(LOG, `${JSON.stringify({ pid: process.pid, ...entry })}\n`);

if (args[0] === "--version") {
  console.log(VERSION);
  process.exit(0);
}
if (args[0] !== "serve") {
  console.error(`the scripted opencode2 has no command ${args.join(" ")}`);
  process.exit(2);
}
const option = (name) => args.find((arg) => arg.startsWith(`--${name}=`))?.split("=")[1];
const hostname = option("hostname") ?? "127.0.0.1";
const port = Number(option("port") ?? 4096);
const password = process.env.OPENCODE_PASSWORD ?? "";
log({
  start: true,
  args: args.map((arg) => arg.replace(/^--port=\d+$/, "--port=N")),
  cwd: process.cwd(),
  config: process.env.OPENCODE_CONFIG_CONTENT ?? null,
  password: password === "" ? "none" : "set",
});

const released = (day) => Date.parse(`${day}T00:00:00.000Z`);
const model = (providerID, id, name, extra = {}) => ({
  id,
  modelID: id,
  providerID,
  name,
  package: "@opencode/ai/providers/openai-compatible",
  settings: {},
  capabilities: { tools: true, input: ["text", "image"], output: ["text"] },
  variants: [],
  time: { released: released("2026-01-01") },
  cost: [{ input: 1, output: 2, cache: { read: 0, write: 0 } }],
  status: "active",
  enabled: true,
  limit: { context: 200_000, output: 32_000 },
  ...extra,
});
const variants = (...ids) => ids.map((id) => ({ id, settings: { reasoningEffort: id } }));

/** A project's own configuration adds a provider of its own. */
const local = (directory) => existsSync(join(directory, "opencode.jsonc"));

// Newest first, as OpenCode lists them.
const models = (directory) => [
  model("anthropic", "claude-parity", "Claude Parity", {
    family: "claude-parity",
    time: { released: released("2026-03-01") },
    variants: variants("low", "medium", "high"),
  }),
  model("opencode", "zen-parity", "Zen Parity", { variants: variants("medium", "xhigh") }),
  model("anthropic", "claude-parity-old", "Claude Parity Old", {
    family: "claude-parity",
    time: { released: released("2025-03-01") },
  }),
  model("opencode-go", "go-parity", "Go Parity", { status: "deprecated", cost: [] }),
  ...(local(directory) ? [model("local", "project-parity", "Project Parity")] : []),
];
const provider = (id, name) => ({
  id,
  integrationID: id === "local" ? "local" : id,
  name,
  activation: "enabled",
  package: "@opencode/ai/providers/openai-compatible",
  settings: {},
});
const providers = (directory) => [
  provider("anthropic", "Anthropic"),
  provider("opencode", "OpenCode Zen"),
  provider("opencode-go", "OpenCode Go"),
  ...(local(directory) ? [provider("local", "The Project's")] : []),
];
const skills = () => [
  {
    id: "parity-review",
    name: "Parity Review",
    description: "Reviews a change for parity.",
    path: join(homedir(), ".config", "opencode", "skills", "parity-review", "SKILL.md"),
    content: "Review it.",
  },
  { id: "customize", name: "customize", path: "/builtin/customize.md", content: "Built in." },
];
const commands = () => [
  { name: "parity", description: "A command of the scripted OpenCode 2" },
  { name: "init" },
];

/** A Console workspace with a Go plan, and a budget for one model that is used up. */
const consoleBudgets = () => {
  // Fixed, so that two servers are told the same however long each takes.
  const resetsAt = Date.parse("2099-01-01T00:00:00Z");
  const meter = { percent: 20, limited: false, resetsAt };
  return {
    workspace: { id: "wrk_parity", name: "Parity Team", usageURL: "https://console.invalid/wrk_parity/usage" },
    go: { rolling: meter, weekly: meter, monthly: meter },
    budgets: [
      {
        id: "bdg_parity",
        limit: 10,
        spent: 10,
        scope: "each",
        per: "set",
        coverage: "models",
        models: [{ providerID: "anthropic", modelID: "claude-parity", name: "Claude Parity" }],
        shared: false,
        resetsAt,
      },
    ],
  };
};

const listeners = new Set();
let events = 0;
const emit = (type, data, location) => {
  events += 1;
  const event = { id: `evt_parity${String(events).padStart(4, "0")}`, created: Date.now(), type, data, ...(location ? { location } : {}) };
  for (const listener of listeners) listener.write(`data: ${JSON.stringify(event)}\n\n`);
};

/** A folder's scan is announced once, after its first listing. */
const scanned = new Set();
function scan(directory) {
  if (scanned.has(directory)) return;
  scanned.add(directory);
  delay(100).then(() => {
    emit("command.updated", {}, { directory });
    emit("skill.updated", {}, { directory });
  });
}

function route(method, path, directory) {
  const located = (data) => ({ location: { directory }, data });
  if (method !== "GET") return undefined;
  if (path === "/api/info") return { version: VERSION, pid: process.pid, urls: [`http://${hostname}:${port}`], paths: { tmp: sandbox } };
  if (path === "/api/model") return located(models(directory));
  if (path === "/api/model/default") return located(models(directory)[1]);
  if (path === "/api/provider") return located(providers(directory));
  // Without it the server has no such route, as before OpenCode 2.1.
  if (path === "/api/experimental/usage/limits" && process.env.PARITY_CONSOLE) return located(consoleBudgets());
  if (path === "/api/skill") {
    scan(directory);
    return located(skills());
  }
  if (path === "/api/command") {
    scan(directory);
    return located(commands());
  }
  return undefined;
}

const server = createServer((request, response) => {
  const url = new URL(request.url, `http://${hostname}:${port}`);
  const chunks = [];
  request.on("data", (chunk) => chunks.push(chunk));
  request.on("end", () => {
    const expected = `Basic ${Buffer.from(`opencode:${password}`).toString("base64")}`;
    if (password !== "" && request.headers.authorization !== expected) {
      response.writeHead(401).end();
      return;
    }
    if (textRoute(request.method, url.pathname, Buffer.concat(chunks).toString("utf8"), response, listeners)) {
      log({ method: request.method, path: url.pathname, body: chunks.length ? JSON.parse(Buffer.concat(chunks)) : undefined });
      return;
    }
    const directory = url.searchParams.get("location[directory]") ?? process.cwd();
    const text = Buffer.concat(chunks).toString("utf8");
    log({ method: request.method, path: url.pathname, directory: url.searchParams.get("location[directory]"), ...(text ? { body: JSON.parse(text) } : {}) });
    if (request.method === "GET" && url.pathname === "/api/event") {
      response.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
      response.write(`data: ${JSON.stringify({ id: "evt_parity0000", type: "server.connected", data: {} })}\n\n`);
      listeners.add(response);
      response.on("close", () => listeners.delete(response));
      return;
    }
    const answer = route(request.method, url.pathname, directory);
    if (answer === undefined) {
      response.writeHead(404, { "content-type": "application/json" }).end(JSON.stringify({ _tag: "NotFoundError", message: `no ${url.pathname}` }));
    } else {
      response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(answer));
    }
  });
});
server.listen(port, hostname, () => console.log(`opencode server listening on http://${hostname}:${port}`));
// Silence longer than the client's patience would read as a stuck stream.
setInterval(() => emit("server.connected", {}), 10_000).unref();
process.on("SIGTERM", () => process.exit(0));
