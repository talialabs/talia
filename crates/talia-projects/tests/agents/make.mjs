// Has a released Claude Code or Codex write a session, for talia-server's tests/it/sessions.rs: the
// history that is listed and imported is then what that release really leaves behind. Nothing in
// it is anybody's: the program has a home and a key that are made up, and the model is this script,
// which answers on this computer.
//
//   scripts/heavy crates/talia-projects/tests/agents/make claude 2.1.358 codex 0.180.0
//   scripts/heavy crates/talia-projects/tests/agents/make --recent
//
// It leaves `homes/<agent>-<version>.json`: the files of the session by their path in the home, and what
// was said. `--recent` makes those that are not there yet of the newest release of each and of the
// newest that were out two, four, six and eight weeks before it.
import { execFile, execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { hostname, userInfo } from "node:os";
import { join, relative } from "node:path";
import { promisify } from "node:util";

const HOMES = join(import.meta.dirname, "homes");
// The paths are in the sessions, so they are the same wherever this runs.
const WORK = "/tmp/agent-sessions";
const HOME = join(WORK, "home");
const PROJECT = join(WORK, "harbour");
const DAY = 24 * 60 * 60 * 1000;
/** What the person writes, and what the model answers. The first answer comes after a command. */
const SAID = [
  ["Count the boats in the harbour", "There are seven boats."],
  ["And how many buoys?", "Three buoys, one of them without a light."],
];
const COMMAND = "echo seven";
const AGENTS = {
  claude: { name: "@anthropic-ai/claude-code", binary: (version) => [`@anthropic-ai/claude-code-linux-x64@${version}`, "claude"] },
  codex: { name: "@openai/codex", binary: (version) => [`@openai/codex@${version}-linux-x64`, "codex"] },
};

function npm(...args) {
  return execFileSync("npm", args, { encoding: "utf8", maxBuffer: 1 << 28, cwd: WORK });
}

function recent(agent) {
  const times = Object.entries(JSON.parse(npm("view", AGENTS[agent].name, "time", "--json")))
    .filter(([version]) => /^\d+\.\d+\.\d+$/.test(version))
    .map(([version, time]) => ({ version, time: Date.parse(time) }))
    .sort((one, other) => other.time - one.time);
  const before = (days) => times.find(({ time }) => time <= times[0].time - days * DAY);
  return [...new Set([0, 14, 28, 42, 56].map((days) => before(days)?.version).filter(Boolean))];
}

/** The program of a release, unpacked and without anything of its package being run. */
function download(agent, version) {
  const [spec, name] = AGENTS[agent].binary(version);
  const folder = join(WORK, "program");
  mkdirSync(folder);
  const packed = JSON.parse(npm("pack", spec, "--json", "--pack-destination", folder))[0].filename;
  execFileSync("tar", ["-xzf", join(folder, packed), "-C", folder]);
  rmSync(join(folder, packed));
  const found = readdirSync(folder, { recursive: true, withFileTypes: true }).filter(
    (entry) => entry.isFile() && entry.name === name,
  );
  if (found.length !== 1) throw new Error(`${spec} has ${found.length} files called ${name}`);
  return join(found[0].parentPath, name);
}

const event = (type, fields) => `event: ${type}\ndata: ${JSON.stringify({ type, ...fields })}\n\n`;

/** The answer to a request for `/v1/messages`, as events. */
function claudeAnswer(body) {
  const text = JSON.stringify(body.messages);
  const turn = SAID.findLastIndex(([asked]) => text.includes(asked));
  // It also asks for a title and such things, with none of the tools.
  const shell = (body.tools ?? []).some((tool) => tool.name === "Bash");
  const calls = shell && turn === 0 && !text.includes("tool_result");
  const content = calls
    ? { type: "tool_use", id: "toolu_made_up", name: "Bash", input: { command: COMMAND, description: "Count" } }
    : { type: "text", text: shell && turn >= 0 ? SAID[turn][1] : "Harbour" };
  const stop = calls ? "tool_use" : "end_turn";
  const message = {
    id: `msg_made_up_${text.length}`, type: "message", role: "assistant", model: body.model,
    stop_sequence: null, usage: { input_tokens: 10, output_tokens: 5 },
  };
  if (!body.stream) return { json: { ...message, content: [content], stop_reason: stop } };
  const begun = calls ? { ...content, input: {} } : { ...content, text: "" };
  const delta = calls
    ? { type: "input_json_delta", partial_json: JSON.stringify(content.input) }
    : { type: "text_delta", text: content.text };
  return {
    events:
      event("message_start", { message: { ...message, content: [], stop_reason: null } }) +
      event("content_block_start", { index: 0, content_block: begun }) +
      event("content_block_delta", { index: 0, delta }) +
      event("content_block_stop", { index: 0 }) +
      event("message_delta", { delta: { stop_reason: stop, stop_sequence: null }, usage: { output_tokens: 5 } }) +
      event("message_stop", {}),
  };
}

/** The answer to a request for `/v1/responses`. */
function codexAnswer(body) {
  const text = JSON.stringify(body.input);
  const turn = SAID.findLastIndex(([asked]) => text.includes(asked));
  // What runs a command has had several names, and is the program's own JavaScript in the newest.
  const given = (body.input ?? []).filter((item) => item.type === "additional_tools").flatMap((item) => item.tools);
  const names = [...(body.tools ?? []), ...given].flatMap((tool) => tool.tools ?? [tool]).map((tool) => tool.name);
  const input = {
    exec_command: { cmd: COMMAND },
    shell_command: { command: COMMAND },
    shell: { command: ["sh", "-c", COMMAND] },
    exec: `text(await tools.exec_command({ cmd: "${COMMAND}" }));`,
  };
  const name = Object.keys(input).find((one) => names.includes(one));
  if (!name) throw new Error(`no tool that runs a command among ${names.join(", ")}`);
  const calls = turn === 0 && !body.input.some((item) => item.type?.endsWith("_call_output"));
  const call = { call_id: "call_made_up", name };
  const item = !calls
    ? { type: "message", id: `msg_made_up_${turn}`, role: "assistant", content: [{ type: "output_text", text: SAID[Math.max(turn, 0)][1] }] }
    : typeof input[name] === "string"
      ? { type: "custom_tool_call", id: "ctc_made_up", ...call, input: input[name] }
      : { type: "function_call", id: "fc_made_up", ...call, arguments: JSON.stringify(input[name]) };
  const response = { id: `resp_made_up_${text.length}` };
  const usage = {
    input_tokens: 10, input_tokens_details: null, output_tokens: 5, output_tokens_details: null, total_tokens: 15,
  };
  return {
    events:
      event("response.created", { response }) +
      event("response.output_item.done", { output_index: 0, item }) +
      event("response.completed", { response: { ...response, usage } }),
  };
}

/** The model, on a port of this computer. */
async function model() {
  const server = createServer(async (request, response) => {
    const parts = [];
    for await (const part of request) parts.push(part);
    const path = new URL(request.url, "http://model").pathname;
    const answers = { "/v1/messages": claudeAnswer, "/v1/responses": codexAnswer }[path];
    if (request.method !== "POST" || !answers) {
      response.writeHead(404, { "content-type": "application/json" }).end("{}");
      return;
    }
    const answer = answers(JSON.parse(Buffer.concat(parts).toString("utf8")));
    if (answer.json) response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(answer.json));
    else response.writeHead(200, { "content-type": "text/event-stream" }).end(answer.events);
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  return { server, address: `http://127.0.0.1:${server.address().port}` };
}

const run = promisify(execFile);

/** Nothing of whoever runs this reaches the program: no home, no key, no setting. */
async function agentRun(program, args, more) {
  const env = { HOME, PATH: "/usr/bin:/bin", LANG: "C.UTF-8", TERM: "dumb", ...more };
  try {
    const done = run(program, args, { cwd: PROJECT, env, timeout: 120_000, maxBuffer: 1 << 26 });
    done.child.stdin.end();
    return (await done).stdout;
  } catch (error) {
    throw new Error(`${args[0]}: ${error.message}\n${error.stdout}\n${error.stderr}`);
  }
}

async function claude(program, address) {
  const env = {
    ANTHROPIC_BASE_URL: address, ANTHROPIC_API_KEY: "made-up", DISABLE_AUTOUPDATER: "1",
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
  };
  const args = ["--model", "claude-sonnet-4-6", "--output-format", "json", "--allowedTools", "Bash"];
  const first = JSON.parse(await agentRun(program, ["-p", SAID[0][0], ...args], env));
  await agentRun(program, ["-p", SAID[1][0], "--resume", first.session_id, ...args], env);
  return first.session_id;
}

async function codex(program, address) {
  const provider = `{name="made-up",base_url="${address}/v1",env_key="MADE_UP_KEY",wire_api="responses"}`;
  const args = [
    "--skip-git-repo-check", "--dangerously-bypass-approvals-and-sandbox", "-c", "model_provider=made-up",
    "-c", "model=gpt-6.3-astra", "-c", `model_providers.made-up=${provider}`,
  ];
  const env = { MADE_UP_KEY: "made-up" };
  await agentRun(program, ["exec", ...args, SAID[0][0]], env);
  await agentRun(program, ["exec", "resume", ...args, "--last", SAID[1][0]], env);
}

/** The long texts are the vendor's: none is needed, but for the tags by which a reader knows one. */
function shortened(value) {
  if (typeof value === "string") {
    if (value.length <= 60 || !value.includes(" ") || SAID.flat().some((words) => value.includes(words))) return value;
    const tag = /^<[^>]{1,60}>/.exec(value);
    return tag ? `${tag[0]}…${/<\/[^>]{1,60}>\s*$/.exec(value)?.[0] ?? ""}` : "…";
  }
  if (Array.isArray(value)) return value.map(shortened);
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.entries(value).map(([key, field]) => [key, shortened(field)]));
}

/** What the program itself was told, which it keeps beside what was said. */
const TOLD = ["prompt_snapshot", "deferred_tools_delta", "skill_listing", "agent_listing_delta"];

function line(text) {
  const entry = JSON.parse(text);
  if (TOLD.includes(entry.attachment?.type)) entry.attachment = { type: entry.attachment.type };
  if (entry.type === "api-request-shape") return JSON.stringify({ type: entry.type, sessionId: entry.sessionId });
  if (entry.payload?.type === "additional_tools") entry.payload.tools = [];
  return JSON.stringify(shortened(entry));
}

async function make(agent, version) {
  rmSync(WORK, { recursive: true, force: true });
  mkdirSync(HOME, { recursive: true });
  mkdirSync(PROJECT);
  const program = download(agent, version);
  const { server, address } = await model();
  try {
    await { claude, codex }[agent](program, address);
  } finally {
    server.close();
    server.closeAllConnections();
  }
  const root = join(HOME, agent === "claude" ? ".claude/projects" : ".codex");
  const files = {};
  for (const entry of readdirSync(root, { recursive: true, withFileTypes: true })) {
    if (!entry.isFile() || !entry.name.endsWith(".jsonl")) continue;
    const path = join(entry.parentPath, entry.name);
    const lines = readFileSync(path, "utf8").split("\n").filter(Boolean);
    files[relative(HOME, path)] = lines.map(line);
  }
  const text = JSON.stringify({ agent, version, project: PROJECT, said: SAID.flat(), files }, null, 1);
  // The names of whoever ran this are nowhere.
  for (const name of [userInfo().username, hostname(), process.env.HOME]) {
    if (name && text.includes(name)) throw new Error(`the sessions of ${agent} ${version} name ${name}`);
  }
  if (!SAID.flat().every((words) => text.includes(words))) throw new Error(`${agent} ${version} did not keep what was said`);
  mkdirSync(HOMES, { recursive: true });
  writeFileSync(join(HOMES, `${agent}-${version}.json`), `${text}\n`);
  console.log(`${agent} ${version}: ${Object.keys(files).length} files, ${text.length} bytes`);
}

mkdirSync(WORK, { recursive: true });
const args = process.argv.slice(2);
const wanted = [];
if (args[0] === "--recent") {
  for (const agent of Object.keys(AGENTS)) {
    for (const version of recent(agent)) {
      if (!existsSync(join(HOMES, `${agent}-${version}.json`))) wanted.push([agent, version]);
    }
  }
} else {
  for (let at = 0; at < args.length; at += 2) wanted.push([args[at], args[at + 1]]);
}
if (wanted.some(([agent, version]) => !AGENTS[agent] || !version)) {
  console.error("usage: make --recent | make <claude|codex> <version> ...");
  process.exit(64);
}
try {
  for (const [agent, version] of wanted) await make(agent, version);
} finally {
  rmSync(WORK, { recursive: true, force: true });
}
