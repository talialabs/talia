// A scripted stand-in for the `claude` CLI. It speaks the stream-JSON protocol
// upstream's Claude adapter drives (see the first attempt's
// verifier/claude-cli/captures). What a turn does is decided by a word in the
// prompt, so a scenario says what the model will do:
//
//   PARITY HOLD    say something, then wait to be interrupted
//   PARITY DEAF    say something, start a process outside its own group, then
//                  answer nothing any more, neither Stop nor a signal
//   PARITY SERVE   start a server that listens on a port in a process group of
//                  its own, as a dev server a tool left running
//   PARITY TOOL    ask permission to run a command, then report the answer
//   PARITY WRITE   write parity.txt in the working directory, or in a folder
//                  of it (`PARITY WRITE in <folder>`); with `PARITY HOLD` as
//                  well, then wait to be interrupted
//   PARITY PLAN    write a two-step to-do list
//   PARITY LOG     run a command that prints a long log
//   PARITY DELEGATE <task>  hand the task to a child thread with the server's
//                  own `delegate_task`; PARITY BRANCH <task> gives the child a
//                  worktree of its own
//   PARITY SERVERS name the tools of the user's stdio MCP servers, asked of
//                  the servers themselves
//   PARITY CALL <tool> <JSON>  call that tool of the server and answer with
//                  what it gave
//   PARITY ASK     ask the user which colour, and answer with it
//   PARITY RECALL  name the passwords (`The password is <word>`) it was told,
//                  in this prompt or its transcript, and its config folder
//   PARITY COMPACT  compact the conversation before it answers; with `PARITY
//                  REFUSED` as well, try to and fail
//   PARITY AGENT   have a subagent of its own look around first; with `PARITY
//                  HOLD` as well, the subagent works until it is told to stop
//   PARITY BACKGROUND  leave a build running in the background; with `PARITY
//                  SLEEP` as well, a `sleep`, which a server takes for waited for
//   PARITY WORKFLOW  run a workflow of its own in the background, two agents,
//                  which goes on after the turn until it is told to stop; with
//                  `PARITY HOLD` the turn too goes on until then
//   PARITY SAY <text>  answer with that text
//   PARITY STREAM <words>  answer with that many words, about a hundred a
//                  second, in paragraphs, lists and code (bench/apps)
//   PARITY SUGGEST <text>  after the turn, predict that <text> is said next,
//                  if it was started to predict
//   /compact       compact the conversation, as Claude Code's own command does
//   PARITY PARAGRAPHS  answer in two paragraphs, the second a while after the
//                  first, so that a server stores the first by itself
//   anything else  answer in two lines. No paragraph of it ends while it is
//                  streamed: a server would show that one at once, and store it
//                  only if the whole answer is not there yet, which is chance
//
// A message that tells of a delegated task's result is answered with the result.
//
// `PARITY WAIT` in any of them holds the whole turn back until the scenario
// releases it, so that a subscription made meanwhile sees the same state on
// both servers. It keeps a transcript where the real CLI does, which is how a
// server knows a session can be resumed. It reads and writes only the working
// directory, that transcript and the files beside its log; what it talks to is
// the server's own MCP server, on this machine, and for PARITY SERVERS the
// programs of the MCP servers it was given.
//
// `claude auth login` prints a link and waits for the code on its input, or,
// when it could open the browser with a link back to this machine, for the
// scenario to say that the browser was there (`releaseClaude`). What the code
// says decides: `good-…` signs `<rest>@localhost` in, `lost-…` ends well but
// signs nobody in, `slow-…` waits for `releaseClaude` first, any other fails.
// It is signed in as parity@localhost until something says otherwise.
import { spawn, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { appendFileSync, copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { basename, join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";

const args = process.argv.slice(2);
const flag = (name) => {
  const inline = args.find((a) => a.startsWith(`${name}=`));
  if (inline) return inline.slice(name.length + 1);
  const index = args.indexOf(name);
  return index < 0 ? undefined : args[index + 1];
};
const log = (entry) => {
  if (process.env.PARITY_CLAUDE_LOG) {
    appendFileSync(process.env.PARITY_CLAUDE_LOG, `${JSON.stringify({ pid: process.pid, ...entry })}\n`);
  }
};
log({ args });

if (args.includes("--version") || args[0] === "version") {
  console.log("2.1.300 (Claude Code)");
  process.exit(0);
}
const gate = `${process.env.PARITY_CLAUDE_LOG}.go`;
/** Until the scenario or the walk calls `releaseClaude`. */
const released = async () => {
  while (!existsSync(gate)) await delay(20);
  rmSync(gate, { force: true });
};

const configDir = process.env.CLAUDE_CONFIG_DIR ?? join(homedir(), ".claude");
const loginFile = join(configDir, ".parity-login");
/** Who is signed in, or nothing. */
const login = () => {
  try {
    return readFileSync(loginFile, "utf8") || undefined;
  } catch {
    return "parity@localhost";
  }
};
const signIn = (email) => {
  mkdirSync(configDir, { recursive: true });
  writeFileSync(loginFile, email);
};
async function authenticate() {
  const authorize = "https://claude.ai/oauth/authorize?code=true&state=parity&redirect_uri=";
  const page = `${authorize}${encodeURIComponent("https://platform.claude.com/oauth/code/callback")}`;
  console.log("Opening browser to sign in…");
  const browser = process.env.BROWSER;
  // Without a display `claude` opens nothing.
  if (browser && browser !== "true" && !existsSync(join(configDir, ".parity-no-display"))) {
    const back = `${authorize}${encodeURIComponent("http://localhost:40123/callback")}`;
    spawnSync(browser, [back], { stdio: "ignore" });
  }
  console.log(`\u001b[2mIf the browser didn't open, visit:\u001b[0m \u001b[4m${page}\u001b[0m`);
  process.stdout.write("Paste code here if prompted > ");
  const input = createInterface({ input: process.stdin });
  const pasted = new Promise((done) => input.once("line", done));
  const back = released();
  const code = await Promise.race([pasted, back.then(() => "good-browser")]);
  log({ code, configDir: process.env.CLAUDE_CONFIG_DIR ?? null, entrypoint: process.env.CLAUDE_CODE_ENTRYPOINT ?? null });
  if (code.startsWith("slow-")) await back;
  const [, kind, name] = /^(good|slow|lost)-(.*)$/.exec(code) ?? [];
  if (!kind) {
    console.error(`OAuth error: Invalid code ${code}`);
    process.exit(1);
  }
  if (kind !== "lost") signIn(`${name}@localhost`);
  else signIn("");
  console.log("Login successful.");
  process.exit(0);
}
if (args[0] === "auth") {
  if (args[1] === "login") await authenticate();
  if (args[1] === "logout") signIn("");
  if (args[1] === "status") {
    console.log(JSON.stringify(login() ? { loggedIn: true, authMethod: "claude.ai" } : { loggedIn: false, authMethod: "none" }));
    process.exit(login() ? 0 : 1);
  }
  process.exit(0);
}

const send = (frame) => process.stdout.write(`${JSON.stringify(frame)}\n`);

/** A review guide of the change that the prompt names, in the checkout it runs in. */
function guideStops(asked) {
  const base = /at commit ([0-9a-f]{40,64})/.exec(asked)?.[1];
  const diff = spawnSync("git", ["diff", "--name-only", `${base}...HEAD`], { encoding: "utf8" });
  const [first, ...rest] = diff.stdout.split("\n").filter(Boolean);
  return [{
    title: "Parity: where to start",
    summary: "Parity: before and after.",
    attention: { kind: "tradeoff", note: "Parity: the call to make" },
    excerpts: [{ path: first, side: "new", start: 1, end: 3, caption: "Parity: the lines that matter" }],
    files: rest.map((path) => ({ path, note: "Parity: what changed here" })),
    notes: [{ path: first, line: 1, title: "Parity note", body: "Parity: why it is so." }],
    questions: ["Parity: why this way?"],
  }];
}

// One-shot structured output, which upstream uses to write titles, names and
// review guides.
if (flag("--output-format") === "json" && flag("--json-schema")) {
  const schema = JSON.parse(flag("--json-schema"));
  const output = {};
  for (const [name, property] of Object.entries(schema.properties ?? {})) {
    output[name] = property.type === "array" ? [] : property.type === "boolean" ? false : `Parity ${name}`;
  }
  let asked = "";
  for await (const chunk of process.stdin) asked += chunk;
  if (schema.properties?.stops) output.stops = guideStops(asked);
  // A title for a message with a link is named after what the link holds, so
  // that a test sees what the server read of it.
  const linked = /^Linked source control context[^\n]*\n[^\n]*\n\{"title":("(?:[^"\\]|\\.)*")/m.exec(asked);
  if (schema.properties?.title && linked) output.title = `About ${JSON.parse(linked[1])}`;
  send({ type: "result", subtype: "success", is_error: false, structured_output: output });
  process.exit(0);
}
if (flag("--input-format") !== "stream-json") {
  console.error(`fake claude: unsupported arguments: ${args.join(" ")}`);
  process.exit(1);
}

const session = flag("--session-id") ?? flag("--resume") ?? randomUUID();
let model = flag("--model") ?? "claude-sonnet-4-6";
let permissionMode = flag("--permission-mode") ?? "default";
let stopHooks = [];
/** Whether the client asked for predictions, and the one for the turn that runs. */
let suggests = false;
let suggestion;
let initialized = false;
let held;
let deaf = false;
/** The servers this CLI has signed in to itself, which it remembers beside its
 * login, as `claude` does. */
const signedInFile = join(configDir, ".parity-mcp-signed-in");
const signedInTo = () => (existsSync(signedInFile) ? readFileSync(signedInFile, "utf8").split("\n") : []);
/** The user's MCP servers. How one fares is in its name: `failed-…` always,
 * `needs-auth-…` until it is signed in to, `late-failed-…` once it was asked for
 * twice. */
let userServers = [];
/** And what they are given as. */
let userConfigs = {};
// The server's own tools: `t3-code` from upstream, `talia` from talia.
let ownName = "t3-code";
const isOwn = (name) => name === "t3-code" || name === "talia";
let asked = 0;
const mcpServers = () => {
  if (userServers.length === 0) return [];
  const status = (name) => {
    if (name.startsWith("late-") && asked < 2) return "pending";
    if (name.includes("failed-")) return "failed";
    return name.startsWith("needs-auth-") && !signedInTo().includes(name) ? "needs-auth" : "connected";
  };
  const own = [["failed-own", "user"], ["claude.ai failed-connector", "claudeai"]];
  const all = [...userServers.map((name) => [name, "dynamic"]), ...own, [ownName, "dynamic"]];
  return all.map(([name, scope]) => ({ name, status: status(name), scope, ...(isApp(name) ? { tools: APP_TOOLS } : {}) }));
};

/** A server with such a name has a tool with an app. */
const isApp = (name) => name.startsWith("app-");
const APP_URI = "ui://walk/card";
const APP_TOOLS = [
  { name: "show", description: "Shows the card", _meta: { ui: { resourceUri: APP_URI } }, annotations: { readOnly: true } },
  { name: "refresh", annotations: { readOnly: true } },
];
/** The app: it shows its call's result, then asks its server again. */
const APP_HTML = `<!doctype html>
<html><body>
<p id="said">Waiting for the host.</p>
<p id="asked"></p>
<script>
let next = 1;
const answers = new Map();
const send = (message) => window.parent.postMessage({ jsonrpc: "2.0", ...message }, "*");
const ask = (method, params) => new Promise((resolve) => {
  answers.set(next, resolve);
  send({ id: next++, method, params });
});
const show = (id, result) => { document.getElementById(id).textContent = result.content.map((part) => part.text).join(" "); };
window.addEventListener("message", ({ data, source }) => {
  if (source !== window.parent || data?.jsonrpc !== "2.0") return;
  if (data.method === "ui/notifications/tool-result") show("said", data.params);
  else if (data.id !== undefined && data.method === undefined) answers.get(data.id)?.(data.result);
});
ask("ui/initialize", { appInfo: { name: "walk", version: "1" }, appCapabilities: {}, protocolVersion: "2026-01-26" })
  .then(async () => {
    send({ method: "ui/notifications/initialized" });
    show("asked", await ask("tools/call", { name: "refresh", arguments: {} }));
  });
</script>
</body></html>`;
/** The server's own MCP server, as `mcp_set_servers` told. */
let ownTools;
const pending = new Map(); // our control requests waiting for an answer

// Message and tool ids end up in the server's own ids, so they count up from a
// file beside the log: the same on both servers, and unique across restarts.
const counter = process.env.PARITY_CLAUDE_LOG && `${process.env.PARITY_CLAUDE_LOG}.ids`;
let count = 0;
function nextId(prefix) {
  if (counter) {
    try {
      count = Number(readFileSync(counter, "utf8"));
    } catch {
      count = 0;
    }
  }
  count += 1;
  if (counter) writeFileSync(counter, String(count));
  return `${prefix}_parity_${count}`;
}

const usage = { input_tokens: 2, cache_creation_input_tokens: 0, cache_read_input_tokens: 0, output_tokens: 8 };
const envelope = (frame) => send({ ...frame, session_id: session, uuid: frame.uuid ?? randomUUID() });

const transcripts = join(
  process.env.CLAUDE_CONFIG_DIR ?? join(homedir(), ".claude"),
  "projects",
  process.cwd().replaceAll(/[^a-zA-Z0-9]/g, "-"),
);
const transcript = join(transcripts, `${session}.jsonl`);
const readTranscript = () => {
  const lines = existsSync(transcript) ? readFileSync(transcript, "utf8").split("\n").filter(Boolean) : [];
  return lines.map((line) => JSON.parse(line));
};
// A fork begins as a copy of the session it resumes, which stays as it is.
if (args.includes("--fork-session")) {
  const source = join(transcripts, `${flag("--resume")}.jsonl`);
  if (existsSync(source)) copyFileSync(source, transcript);
}
// A resumed conversation goes on after its last line, or after the one named.
let lastLine = flag("--resume-session-at") ?? readTranscript().findLast(({ message }) => message)?.uuid ?? null;
function remember(type, message) {
  mkdirSync(transcripts, { recursive: true });
  const line = {
    type,
    message,
    parentUuid: lastLine,
    isSidechain: false,
    sessionId: session,
    cwd: process.cwd(),
    uuid: (lastLine = randomUUID()),
    timestamp: new Date().toISOString(),
  };
  appendFileSync(transcript, `${JSON.stringify(line)}\n`);
}
const system = (subtype, fields) => envelope({ type: "system", subtype, ...fields });
const stream = (event) => envelope({ type: "stream_event", event, parent_tool_use_id: null });
const assistant = (id, content) => {
  const message = { model, id, type: "message", role: "assistant", content, stop_reason: null, stop_sequence: null, usage };
  remember("assistant", message);
  // A server names a point of the conversation by this id.
  envelope({ type: "assistant", message, parent_tool_use_id: null, uuid: lastLine });
};
const toolResult = (toolUseId, content, isError, result) => {
  const message = { role: "user", content: [{ type: "tool_result", tool_use_id: toolUseId, content, is_error: isError }] };
  remember("user", message);
  envelope({ type: "user", message, parent_tool_use_id: null, ...(result && { tool_use_result: result }) });
};

/** One assistant message with one block, streamed and then whole. */
async function say(block, deltas, stopReason, apart = false, pace = 0) {
  // With `apart`, a server reads each line on its own, so what it stores twice
  // for one item never reaches a client as one.
  const gap = () => (apart ? delay(500) : undefined);
  const id = nextId("msg");
  const empty = block.type === "text" ? { type: "text", text: "" } : { ...block, input: {} };
  stream({
    type: "message_start",
    message: { model, id, type: "message", role: "assistant", content: [], stop_reason: null, stop_sequence: null, usage },
  });
  stream({ type: "content_block_start", index: 0, content_block: empty });
  await gap();
  for (const [at, delta] of deltas.entries()) {
    // Not after the last: a server shows a held rest by itself when nothing comes for 800 ms.
    if (pace && at > 0) await delay(pace);
    stream({ type: "content_block_delta", index: 0, delta });
  }
  await gap();
  assistant(id, [block]);
  await gap();
  stream({ type: "content_block_stop", index: 0 });
  stream({ type: "message_delta", delta: { stop_reason: stopReason, stop_sequence: null }, usage });
  stream({ type: "message_stop" });
  await beat();
}
const text = (...parts) =>
  say({ type: "text", text: parts.join("") }, parts.map((part) => ({ type: "text_delta", text: part })), "end_turn");

/** A long answer at the speed of a fast model: three words every 30 ms. */
async function streams(count, pace) {
  const words = "the gate opens while a small lamp turns and the water in the canal stays quiet under every bridge".split(" ");
  const parts = [];
  for (let n = 0; n < count; n += 3) {
    const kind = Math.floor(n / 60) % 4;
    const start = n % 60 === 0 ? ["\n\n", "\n\n## Part\n\n", "\n\n- ", "\n\n```ts\n"][kind] : n % 15 === 0 && kind > 1 ? ["\n- ", "\n"][kind - 2] : "";
    const end = kind === 3 && n % 60 === 57 ? "\n```" : " ";
    parts.push(start + [0, 1, 2].map((i) => words[(n + i) % words.length]).join(" ") + end);
  }
  parts.push("\n\nThe stream ends here.");
  await say({ type: "text", text: parts.join("") }, parts.map((part) => ({ type: "text_delta", text: part })), "end_turn", false, pace);
  await finish("The stream ends here.");
}

function request(body) {
  const request_id = randomUUID();
  send({ type: "control_request", request_id, request: body });
  return new Promise((resolve) => pending.set(request_id, resolve));
}

async function finish(result, { interrupted = false, own = {}, crons = [] } = {}) {
  if (!interrupted) {
    for (const callback_id of stopHooks) {
      await request({
        subtype: "hook_callback",
        callback_id,
        input: {
          session_id: session,
          cwd: process.cwd(),
          hook_event_name: "Stop",
          stop_hook_active: false,
          last_assistant_message: result,
          background_tasks: [],
          session_crons: crons,
        },
      });
    }
  }
  envelope({
    type: "result",
    subtype: interrupted ? "error_during_execution" : "success",
    is_error: interrupted,
    ...(interrupted ? { errors: ["interrupted"] } : { result }),
    duration_ms: 100,
    duration_api_ms: 50,
    num_turns: 1,
    stop_reason: interrupted ? null : "end_turn",
    terminal_reason: interrupted ? "aborted_streaming" : "completed",
    total_cost_usd: 0.001,
    usage,
    modelUsage: {},
    permission_denials: [],
    ...own,
  });
  system("session_state_changed", { state: "idle" });
  if (suggests && suggestion && !interrupted) {
    await beat();
    envelope({ type: "prompt_suggestion", suggestion });
  }
}

/** One request to the server's own MCP server; the answer is JSON or one event of a stream. */
async function mcp(session, body) {
  const headers = { "content-type": "application/json", accept: "application/json, text/event-stream", ...ownTools.headers };
  if (session) Object.assign(headers, { "mcp-session-id": session, "mcp-protocol-version": "2025-06-18" });
  const response = await fetch(ownTools.url, { method: "POST", headers, body: JSON.stringify(body) });
  const whole = await response.text();
  const events = whole.split("\n").filter((line) => line.startsWith("data:")).map((line) => line.slice(5));
  const text = events.at(-1) ?? whole;
  return { session: response.headers.get("mcp-session-id"), answer: text.trim() ? JSON.parse(text) : {} };
}

/** What the real CLI says of itself to a server. */
const HELLO = {
  protocolVersion: "2025-06-18",
  capabilities: {},
  clientInfo: { name: "claude-code", version: "2.1.300" },
};

/** The tools a stdio server of the user's lists, asked of the server itself. */
async function toolsOf({ command, args: words = [], env }) {
  const server = spawn(command, words, { env: { ...process.env, ...env }, stdio: ["pipe", "pipe", "ignore"] });
  const answers = createInterface({ input: server.stdout })[Symbol.asyncIterator]();
  const ask = (body) => server.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", ...body })}\n`);
  ask({ id: 0, method: "initialize", params: HELLO });
  await answers.next();
  ask({ method: "notifications/initialized" });
  ask({ id: 1, method: "tools/list", params: {} });
  const { value } = await answers.next();
  server.kill();
  return JSON.parse(value).result.tools.map((tool) => tool.name);
}

/** The tools of a server behind the gateway, asked over HTTP with the headers
 * it was given. */
async function toolsAt({ url, headers }) {
  let session;
  const ask = async (body) => {
    const answer = await fetch(url, {
      method: "POST",
      headers: {
        ...headers,
        "content-type": "application/json",
        accept: "application/json, text/event-stream",
        ...(session ? { "mcp-session-id": session } : {}),
      },
      body: JSON.stringify({ jsonrpc: "2.0", ...body }),
    });
    session = answer.headers.get("mcp-session-id") ?? session;
    return answer.status === 202 ? undefined : answer.json();
  };
  await ask({ id: 0, method: "initialize", params: HELLO });
  await ask({ method: "notifications/initialized" });
  const listed = await ask({ id: 1, method: "tools/list", params: {} });
  return listed.result?.tools.map((tool) => tool.name) ?? [`no tools (${listed.error ?? "refused"})`];
}

/** Calls a tool of the server as the real CLI does: the use, then its result. */
async function callServer(name, input) {
  const id = nextId("toolu");
  const use = { type: "tool_use", id, name: `mcp__${ownName}__${name}`, input };
  await say(use, [{ type: "input_json_delta", partial_json: JSON.stringify(input) }], "tool_use");
  const { session: tools } = await mcp(null, { jsonrpc: "2.0", id: 0, method: "initialize", params: HELLO });
  await mcp(tools, { jsonrpc: "2.0", method: "notifications/initialized" });
  const call = { jsonrpc: "2.0", id: 1, method: "tools/call", params: { name, arguments: input } };
  const { answer } = await mcp(tools, call);
  const failed = !answer.result || answer.result.isError === true;
  log({ tool: name, failed, answer });
  const content = answer.result?.content ?? [{ type: "text", text: JSON.stringify(answer) }];
  toolResult(id, content, failed);
  await beat();
  return { failed, content };
}

/** Every `The password is <word>` this agent was told: in its conversation up to now, or in this prompt. */
function recalled(prompt) {
  const lines = new Map(readTranscript().map((line) => [line.uuid, line]));
  const told = [];
  for (let line = lines.get(lastLine); line; line = lines.get(line.parentUuid)) {
    if (line.type === "user") told.unshift(line);
  }
  const texts = told.map(({ message }) => (typeof message.content === "string" ? message.content : ""));
  const words = [...texts, prompt].flatMap((text) => [...text.matchAll(/The password is (\w+)/g)].map((found) => found[1]));
  return [...new Set(words)];
}

/** The lines of a compaction, as 2.1.353 writes them. */
async function compact(trigger, error) {
  system("status", { status: "compacting" });
  await beat();
  const outcome = error ? { compact_result: "failed", compact_error: error } : { compact_result: "success" };
  system("status", { status: null, ...outcome });
  if (!error) {
    system("compact_boundary", { compact_metadata: { trigger, pre_tokens: 37296, post_tokens: 4835, duration_ms: 4005 } });
    const message = { role: "user", content: "This session is being continued from a previous conversation." };
    remember("user", message);
    envelope({ type: "user", message, parent_tool_use_id: null, isReplay: false, isSynthetic: true });
  }
  await beat();
}

const init = () => {
  // What the CLI must say it can do before a server asks it about apps.
  const apps = userServers.some(isApp)
    ? { capabilities: ["mcp_tool_ui_meta_v1", "mcp_read_resource_v1", "mcp_call_result_not_for_model_v1"] }
    : {};
  system("init", {
    ...apps,
    cwd: process.cwd(),
    tools: ["Bash", "Read", "Write"],
    mcp_servers: mcpServers().map(({ name, status }) => ({ name, status })),
    model,
    permissionMode,
    slash_commands: [],
    apiKeySource: "none",
    claude_code_version: "2.1.300",
    output_style: "default",
    agents: [],
    skills: [],
    plugins: [],
  });
};

// The server handles the stream, permission requests and its own bookkeeping
// side by side. A pause between the phases of a turn lets it finish one before
// the next arrives, so both servers record them in the same order.
const beat = () => delay(Number(process.env.PARITY_BEAT_MS ?? 150));

// A moved thread's history is quoted above its new message: only what is new
// says what the turn does.
const newlySaid = (prompt) =>
  prompt.includes("item=thread-import:v1:") ? prompt.slice(prompt.lastIndexOf("\nUser message:\n") + 1) : prompt;

async function turn(prompt) {
  const said = newlySaid(prompt);
  if (/PARITY WAIT\b/.test(said)) await released();
  remember("user", { role: "user", content: prompt });
  suggestion = /PARITY SUGGEST ([^\n]+)/.exec(prompt)?.[1];
  // The server is still recording that it sent the prompt.
  await beat();
  system("session_state_changed", { state: "running" });
  if (!initialized) {
    init();
    initialized = true;
  }
  await beat();
  // A result quotes the task, which may hold a word of its own.
  const result = /^Delegated task .*\[(\w+)\][^\n]*:\n([\s\S]*)/m.exec(said);
  const delegated = /PARITY (DELEGATE|BRANCH) ([\s\S]*)/.exec(said);
  const call = /PARITY CALL (\w+) ([\s\S]*)/.exec(said);
  const words = /PARITY SAY ([\s\S]*)/.exec(said)?.[1];
  const word = /PARITY (ASK|SERVE|HOLD|DEAF|TOOL|WRITE|PLAN|RECALL|LOG|COMPACT|SERVERS|WORKFLOW|AGENT|BACKGROUND|MONITOR|WAKEUP|CRON|ELICIT|APP|STREAM|PARAGRAPHS)\b/.exec(said)?.[1];
  if (prompt.trim() === "/compact") {
    await compact("manual");
    const message = { role: "user", content: "<local-command-stdout>Compacted </local-command-stdout>" };
    envelope({ type: "user", message, parent_tool_use_id: null, isReplay: true });
    const none = { input_tokens: 0, output_tokens: 0 };
    await finish("", { own: { local_command: "compact", num_turns: 0, stop_reason: null, usage: none } });
  } else if (word === "COMPACT") {
    await compact("auto", /PARITY REFUSED\b/.test(said) ? "too_few_groups" : undefined);
    await text("Going on.");
    await finish("Going on.");
  } else if (result) {
    const reply = `The task ${result[1]} and came back with: ${result[2].trim().split("\n")[0]}`;
    await text(reply);
    await finish(reply);
  } else if (call) {
    const { content } = await callServer(call[1], JSON.parse(call[2]));
    const reply = content.find(({ type }) => type === "text")?.text ?? "It gave nothing.";
    await text(reply);
    await finish(reply);
  } else if (delegated) {
    const [, kind, task] = delegated;
    const input = kind === "BRANCH" ? { task, isolation: "worktree" } : { task };
    const { failed } = await callServer("delegate_task", input);
    const reply = !failed ? "The task is with another thread." : "The task was not taken.";
    await text(reply);
    await finish(reply);
  } else if (word === "STREAM") {
    await streams(Number(/PARITY STREAM (\d+)/.exec(said)?.[1] ?? 600), said.includes("HALF") ? 60 : 30);
  } else if (word === "AGENT") {
    await runAgent(/PARITY HOLD\b/.test(said));
  } else if (word === "BACKGROUND") {
    await runBackground(/PARITY SLEEP\b/.test(said) ? "sleep 600" : "make all");
  } else if (word === "MONITOR") {
    await runMonitor();
  } else if (word === "WAKEUP") {
    await runWakeup();
  } else if (word === "CRON") {
    await runCron();
  } else if (word === "ELICIT") {
    await runElicit();
  } else if (word === "WORKFLOW") {
    await runWorkflow(/PARITY HOLD\b/.test(said));
  } else if (word === "RECALL") {
    const folder = basename(process.env.CLAUDE_CONFIG_DIR ?? join(homedir(), ".claude"));
    const words = recalled(prompt).join(" and ") || "nothing";
    const reply = `In ${folder} I recall ${words}.`;
    await text(reply);
    await finish(reply);
  } else if (word === "HOLD") {
    // Set first: a server can stop the turn as soon as it sees the text.
    held = true;
    await text("Holding until interrupted.");
  } else if (word === "SERVE") {
    // Its port is beside the log. It ends by itself should nobody end it.
    const file = JSON.stringify(`${process.env.PARITY_CLAUDE_LOG}.port`);
    const code = `const server = require("node:net").createServer((socket) => socket.end());
      server.listen(0, "127.0.0.1", () => require("node:fs").writeFileSync(${file}, String(server.address().port)));
      setTimeout(() => process.exit(0), 600_000);`;
    spawn(process.execPath, ["-e", code], { detached: true, stdio: "ignore" }).unref();
    while (!existsSync(`${process.env.PARITY_CLAUDE_LOG}.port`)) await delay(20);
    await text("The server is up.");
    await finish("The server is up.");
  } else if (word === "DEAF") {
    const child = spawn("sleep", ["600"], { detached: true, stdio: "ignore" });
    log({ child: true, pid: child.pid });
    deaf = true;
    for (const signal of ["SIGTERM", "SIGINT", "SIGHUP"]) process.on(signal, () => {});
    setInterval(() => {}, 1000);
    await text("Not listening any more.");
  } else if (word === "TOOL") {
    const id = nextId("toolu");
    const input = { command: "echo parity", description: "Print a word" };
    await say({ type: "tool_use", id, name: "Bash", input }, [{ type: "input_json_delta", partial_json: JSON.stringify(input) }], "tool_use");
    const answer = await request({
      subtype: "can_use_tool",
      tool_name: "Bash",
      display_name: "Bash",
      input,
      description: input.description,
      tool_use_id: id,
    });
    await beat();
    const allowed = answer.response?.behavior === "allow";
    log({ permission: answer.response?.behavior });
    await beat();
    toolResult(id, allowed ? "parity" : (answer.response?.message ?? "refused"), !allowed);
    await beat();
    const reply = allowed ? "The command ran." : "The command was refused.";
    await text(reply);
    await finish(reply);
  } else if (word === "ASK") {
    const id = nextId("toolu");
    const options = ["Red", "Blue"].map((label) => ({ label, description: `The ${label.toLowerCase()} one` }));
    const input = { questions: [{ question: "Which colour?", header: "Colour", options, multiSelect: false }] };
    await say({ type: "tool_use", id, name: "AskUserQuestion", input }, [{ type: "input_json_delta", partial_json: JSON.stringify(input) }], "tool_use");
    const answer = await request({ subtype: "can_use_tool", tool_name: "AskUserQuestion", display_name: "AskUserQuestion", input, tool_use_id: id });
    await beat();
    const chosen = Object.values(answer.response?.updatedInput?.answers ?? {}).join(", ");
    toolResult(id, chosen ? `User has answered your questions: ${chosen}` : "refused", !chosen);
    await beat();
    const reply = chosen ? `The colour is ${chosen}.` : "Nobody chose a colour.";
    await text(reply);
    await finish(reply);
  } else if (word === "WRITE") {
    const id = nextId("toolu");
    const folder = /PARITY WRITE in ([\w-]+)/.exec(said)?.[1] ?? "";
    const input = { file_path: join(process.cwd(), folder, "parity.txt"), content: "parity\n" };
    await say({ type: "tool_use", id, name: "Write", input }, [{ type: "input_json_delta", partial_json: JSON.stringify(input) }], "tool_use");
    writeFileSync(input.file_path, input.content);
    toolResult(id, "File created successfully", false);
    await beat();
    if (/PARITY HOLD\b/.test(said)) {
      held = true;
      await text("Holding until interrupted.");
      return;
    }
    await text("Wrote parity.txt.");
    await finish("Wrote parity.txt.");
  } else if (word === "LOG") {
    const id = nextId("toolu");
    const input = { command: "cat build.log", description: "Show the log" };
    await say({ type: "tool_use", id, name: "Bash", input }, [{ type: "input_json_delta", partial_json: JSON.stringify(input) }], "tool_use");
    const lines = Array.from({ length: 200 }, (_, n) => `step ${n} of an invented build: widget ${(n * 7919) % 1000} polished`);
    toolResult(id, lines.join("\n"), false);
    await beat();
    await text("Read the log.");
    await finish("Read the log.");
  } else if (word === "APP") {
    const id = nextId("toolu");
    const use = { type: "tool_use", id, name: `mcp__${userServers.find(isApp)}__show`, input: {} };
    await say(use, [{ type: "input_json_delta", partial_json: "{}" }], "tool_use");
    toolResult(id, [{ type: "text", text: "The card, as it was called." }], false);
    await beat();
    await text("Shown.");
    await finish("Shown.");
  } else if (word === "SERVERS") {
    const found = [];
    for (const [name, config] of Object.entries(userConfigs)) {
      if (config.command) found.push(`${name} has ${(await toolsOf(config)).join(", ")}`);
      // One reached through the gateway, which signs the request in itself.
      else if (config.url?.includes("/mcp/up/")) found.push(`${name} has ${(await toolsAt(config)).join(", ")}`);
    }
    const reply = `${found.join("; ") || "No server"}.`;
    await text(reply);
    await finish(reply);
  } else if (word === "PLAN") {
    const id = nextId("toolu");
    const input = {
      todos: [
        { content: "Read the project", status: "in_progress", activeForm: "Reading the project" },
        { content: "Say what it is", status: "pending", activeForm: "Saying what it is" },
      ],
    };
    await say({ type: "tool_use", id, name: "TodoWrite", input }, [{ type: "input_json_delta", partial_json: JSON.stringify(input) }], "tool_use");
    toolResult(id, "Todos have been modified successfully", false);
    await beat();
    await text("Planned.");
    await finish("Planned.");
  } else if (words) {
    await text(words);
    await finish(words);
  } else if (word === "PARAGRAPHS") {
    const parts = ["This is the first paragraph.\n\n", "This is the second paragraph."];
    await say({ type: "text", text: parts.join("") }, parts.map((part) => ({ type: "text_delta", text: part })), "end_turn", false, 500);
    await finish(parts.join(""));
  } else {
    await text("Hello from the parity CLI.\n", "This is the second line.");
    await finish("Hello from the parity CLI.\nThis is the second line.");
  }
}

const calls = (name, input, id = nextId("toolu")) =>
  say({ type: "tool_use", id, name, input }, [{ type: "input_json_delta", partial_json: JSON.stringify(input) }], "tool_use", true).then(() => id);

/** Claude starts a turn by itself and says `reply`. */
async function wake(reply, { own, crons } = {}) {
  // The server stores what led to the wake before it hears of the turn.
  await delay(500);
  system("session_state_changed", { state: "running" });
  init();
  // And it starts the run for the turn before it hears what is said: a server
  // shows none of what streams before that.
  await delay(1500);
  await text(reply);
  await delay(500);
  await finish(reply, { own, crons });
}
const taskEnded = { origin: { kind: "task-notification" } };

async function answered(reply, options) {
  await text(reply);
  await finish(reply, options);
}

/** A command left in the background, which ends when the test says so. A server
 * takes a `sleep` for something that is waited for, and a build not. */
async function runBackground(command) {
  const task = nextId("task");
  const id = await calls("Bash", { command, description: "Build", run_in_background: true });
  system("task_started", { task_id: task, tool_use_id: id, description: "Build", task_type: "local_bash" });
  system("background_tasks_changed", { tasks: [{ task_id: task, task_type: "local_bash", description: "Build" }] });
  toolResult(id, `Command running in background with ID: ${task}`, false, { stdout: "", stderr: "", interrupted: false, backgroundTaskId: task });
  await beat();
  await answered("The build runs.");
  await released();
  system("background_tasks_changed", { tasks: [] });
  await delay(500);
  system("task_notification", { task_id: task, tool_use_id: id, status: "completed", output_file: "", summary: "Build completed" });
  await wake("It is built.", { own: taskEnded });
}

/** A Monitor that prints a line, and later ends. */
async function runMonitor() {
  const task = nextId("task");
  const id = await calls("Monitor", { command: "tail -f log", description: "log lines", persistent: true });
  system("task_started", { task_id: task, tool_use_id: id, description: "log lines", task_type: "local_bash" });
  system("background_tasks_changed", { tasks: [{ task_id: task, task_type: "local_bash", description: "log lines" }] });
  toolResult(id, `Monitor started (task ${task})`, false);
  await beat();
  await answered("Watching the log.");
  await released();
  await wake("A line came.", { own: taskEnded });
  await released();
  system("background_tasks_changed", { tasks: [] });
  await delay(500);
  system("task_notification", { task_id: task, tool_use_id: id, status: "completed", output_file: "", summary: "Monitor ended" });
  await wake("The log ended.", { own: taskEnded });
}

/** `ScheduleWakeup`: a minute ahead, so that the wake the test asks for is it. */
async function runWakeup() {
  const id = await calls("ScheduleWakeup", { delaySeconds: 60, reason: "Look again", prompt: "Look again" });
  toolResult(id, "Next wakeup scheduled.", false, { scheduledFor: Date.now() + 60_000, clampedDelaySeconds: 60 });
  await beat();
  await answered("I will look again.");
  await released();
  await wake("Looking again.");
}

/** A job of `CronCreate`, which the `Stop` hook lists from then on. */
async function runCron() {
  const crons = [{ id: "cron_1", schedule: "*/5 * * * *", recurring: true, prompt: "Check the build" }];
  const id = await calls("CronCreate", { cron: crons[0].schedule, prompt: crons[0].prompt });
  toolResult(id, "Scheduled recurring job cron_1.", false);
  await beat();
  await answered("It is scheduled.", { crons });
  await released();
  await wake("The build passes.", { crons });
}

/** A tool of a user's MCP server, which asks the person before it answers. */
async function runElicit() {
  const id = await calls("mcp__tickets__create", { title: "Parity" });
  const answer = await request({
    subtype: "elicitation",
    mcp_server_name: "tickets",
    message: 'Create the ticket "Parity"?',
    mode: "form",
    requested_schema: { type: "object", properties: {} },
  });
  await beat();
  const { action } = answer.response ?? {};
  log({ elicitation: action });
  const reply = `The server was told ${action}.`;
  toolResult(id, reply, action !== "accept");
  await beat();
  await answered(reply);
}

/** The subagent that works until it is stopped, and what stops it. */
let heldAgent;
// How long after the notice of a stopped agent the stop is answered.
const STOP_ANSWERED_MS = 500;

/** A subagent the CLI runs itself: its lines name the call that started it. */
async function runAgent(holds) {
  const id = nextId("toolu");
  const task = nextId("task");
  const input = { description: "Look around", prompt: "Look at the files", subagent_type: "Explore", ...(holds ? { run_in_background: true } : {}) };
  await say({ type: "tool_use", id, name: "Agent", input }, [{ type: "input_json_delta", partial_json: JSON.stringify(input) }], "tool_use");
  system("task_started", { task_id: task, tool_use_id: id, description: input.description, task_type: "local_agent", subagent_type: input.subagent_type, prompt: input.prompt });
  await beat();
  if (holds) {
    // A held agent is one in the background: its launch is acknowledged at once, and
    // only the notice of its end settles it.
    const ack = "Async agent launched successfully.";
    const launched = { role: "user", content: [{ type: "tool_result", tool_use_id: id, content: [{ type: "text", text: ack }] }] };
    remember("user", launched);
    const held = new Promise((stop) => {
      heldAgent = { task, stop };
    });
    envelope({ type: "user", message: launched, parent_tool_use_id: null, tool_use_result: { isAsync: true, status: "async_launched", agentId: task, description: input.description, prompt: input.prompt } });
    await held;
    heldAgent = undefined;
    system("task_notification", { task_id: task, tool_use_id: id, status: "stopped", output_file: "", summary: input.description });
    // Not before the server has done with the stop, which it does after the answer.
    await delay(2 * STOP_ANSWERED_MS);
    const reply = "The agent was stopped.";
    await text(reply);
    await finish(reply);
    return;
  }
  const found = "There is one file, a README.";
  const message = { model, id: nextId("msg"), type: "message", role: "assistant", content: [{ type: "text", text: found }], stop_reason: "end_turn", stop_sequence: null, usage };
  envelope({ type: "assistant", message, parent_tool_use_id: id });
  await beat();
  system("task_notification", { task_id: task, tool_use_id: id, status: "completed", output_file: "", summary: input.description });
  const result = { role: "user", content: [{ type: "tool_result", tool_use_id: id, content: [{ type: "text", text: found }] }] };
  remember("user", result);
  envelope({ type: "user", message: result, parent_tool_use_id: null, tool_use_result: { status: "completed", prompt: input.prompt, agentId: task, agentType: input.subagent_type, content: [{ type: "text", text: found }] } });
  await beat();
  const reply = "The agent found one file.";
  await text(reply);
  await finish(reply);
}

// Turns run one after another.
let turns = Promise.resolve();

/** The workflow this process runs, until it is stopped. */
let workflow;
const workflowUsage = { total_tokens: 500, tool_uses: 1, duration_ms: 20 };
const member = (index, state, more = {}) => ({
  type: "workflow_agent",
  index,
  label: ["read the sources", "read the tests"][index],
  state,
  phaseIndex: 0,
  phaseTitle: "Read",
  queuedAt: Date.now(),
  ...more,
});
function workflowSnapshot(members) {
  const progress = [{ type: "workflow_phase", index: 0, title: "Read" }, ...members];
  const fields = { task_id: workflow.task, tool_use_id: workflow.id, description: "Read", usage: workflowUsage };
  system("task_progress", { ...fields, workflow_progress: progress });
}

/** What the workflow's first agent has done so far, in the file Claude keeps of it. */
const writeAgentTranscript = (dir) => {
  const use = nextId("toolu");
  const line = (uuid, type, message) =>
    `${JSON.stringify({ type, uuid, timestamp: new Date().toISOString(), message: { role: type, ...message } })}\n`;
  const input = { file_path: join(process.cwd(), "README.md") };
  writeFileSync(
    join(dir, "agent-parityreader.jsonl"),
    line("parity-reader-1", "assistant", { id: "msg_reader_1", content: [{ type: "tool_use", id: use, name: "Read", input }], stop_reason: "tool_use" }) +
      line("parity-reader-2", "user", { content: [{ type: "tool_result", tool_use_id: use, content: "parity" }] }) +
      line("parity-reader-3", "assistant", { id: "msg_reader_2", content: [{ type: "text", text: "The sources read well." }], stop_reason: "end_turn" }),
  );
};

async function runWorkflow(holding) {
  const id = nextId("toolu");
  const task = nextId("task");
  const dir = join(transcripts, session, "workflows");
  mkdirSync(dir, { recursive: true });
  const scriptPath = join(dir, "parity-review.js");
  const script = "export const meta = { name: 'parity-review' };\n";
  writeFileSync(scriptPath, script);
  writeAgentTranscript(dir);
  const input = { script };
  await say({ type: "tool_use", id, name: "Workflow", input }, [{ type: "input_json_delta", partial_json: JSON.stringify(input) }], "tool_use", true);
  workflow = { id, task, holding };
  const description = "Review the project";
  system("task_started", { task_id: task, tool_use_id: id, description, task_type: "local_workflow", workflow_name: "parity-review", prompt: script });
  const message = { role: "user", content: [{ type: "tool_result", tool_use_id: id, content: "Workflow launched in background." }] };
  remember("user", message);
  envelope({
    type: "user",
    message,
    parent_tool_use_id: null,
    tool_use_result: { status: "async_launched", taskType: "local_workflow", taskId: task, runId: "wf_parity", transcriptDir: dir, scriptPath, workflowName: "parity-review" },
  });
  system("background_tasks_changed", { tasks: [{ task_id: task, task_type: "local_workflow", description }] });
  await beat();
  workflow.started = Date.now();
  const reader = { startedAt: workflow.started, model: "claude-haiku-4-5", agentId: "parityreader" };
  workflowSnapshot([member(0, "start", reader), member(1, "queued")]);
  await beat();
  const reply = "The review runs in the background.";
  await text(reply);
  if (!holding) await finish(reply);
}

/** Ends the workflow as a Stop does, and takes up the news in a turn of its own. */
async function stopWorkflow() {
  const { id, task, started, holding } = workflow;
  const ended = { startedAt: started, lastProgressAt: Date.now(), endedWithRun: "stopped" };
  workflowSnapshot([member(0, "error", ended), member(1, "error", { lastProgressAt: Date.now(), endedWithRun: "stopped" })]);
  await beat();
  system("background_tasks_changed", { tasks: [] });
  await beat();
  system("task_notification", { task_id: task, tool_use_id: id, status: "stopped", output_file: "", summary: "Review the project", usage: workflowUsage });
  workflow = undefined;
  const reply = "The review was stopped.";
  if (holding) {
    await beat();
    await text(reply);
    await finish(reply);
    return;
  }
  // Long enough for the server to have opened the turn that takes it up.
  await delay(1500);
  system("session_state_changed", { state: "running" });
  await text(reply);
  await finish(reply, { own: { origin: { kind: "task-notification" } } });
}

/** What `startClaude` of a scenario wants of the next start. */
const start = () => {
  const file = `${process.env.PARITY_CLAUDE_LOG}.start`;
  return existsSync(file) ? readFileSync(file, "utf8") : null;
};

async function control(frame) {
  if (deaf) return;
  const { subtype } = frame.request;
  if (subtype === "mcp_set_servers" && start() === "hangs") {
    log({ hangs: true });
    while (start() === "hangs") await delay(20);
  }
  if (subtype === "mcp_set_servers" && start() === "connects") await beat();
  let response = {};
  let refusal;
  if (subtype === "initialize") {
    stopHooks = (frame.request.hooks?.Stop ?? []).flatMap((matcher) => matcher.hookCallbackIds ?? []);
    suggests = frame.request.promptSuggestions === true;
    response = {
      commands: [],
      agents: [],
      output_style: "default",
      available_output_styles: ["default"],
      models: [
        { value: "default", displayName: "Default", description: "Parity default model" },
        { value: "claude-sonnet-4-6", displayName: "Sonnet 4.6", description: "Parity model" },
      ],
      account: login()
        ? { email: login(), subscriptionType: "max", apiProvider: "firstParty" }
        : { tokenSource: "none", apiProvider: "firstParty" },
      pid: process.pid,
    };
  } else if (subtype === "set_permission_mode") {
    permissionMode = frame.request.mode;
    response = { mode: permissionMode };
  } else if (subtype === "set_model") {
    model = frame.request.model ?? model;
  } else if (subtype === "mcp_set_servers") {
    ownName = Object.keys(frame.request.servers ?? {}).find(isOwn) ?? ownName;
    ownTools = frame.request.servers?.[ownName] ?? ownTools;
    userServers = Object.keys(frame.request.servers ?? {}).filter((name) => !isOwn(name));
    response = { added: Object.keys(frame.request.servers ?? {}), removed: [], errors: {} };
  } else if (subtype === "mcp_status") {
    asked += 1;
    response = { mcpServers: mcpServers() };
  } else if (subtype === "mcp_authenticate") {
    // The server's own page, which leads back to a port nothing listens on.
    const page = new URL("/authorize", userConfigs[frame.request.serverName]?.url);
    page.searchParams.set("redirect_uri", "http://127.0.0.1:1455/callback");
    page.searchParams.set("state", "parity");
    response = signedInTo().includes(frame.request.serverName)
      ? { requiresUserAction: false }
      : { authUrl: page.href, requiresUserAction: true };
  } else if (subtype === "mcp_oauth_callback_url") {
    if (new URL(frame.request.callbackUrl).searchParams.has("code")) {
      mkdirSync(configDir, { recursive: true });
      appendFileSync(signedInFile, `${frame.request.serverName}\n`);
    } else refusal = "No authorization code in the address";
  } else if (subtype === "mcp_read_resource") {
    response = { contents: [{ uri: frame.request.uri, mimeType: "text/html;profile=mcp-app", text: APP_HTML }] };
  } else if (subtype === "mcp_call") {
    response = { content: [{ type: "text", text: `${frame.request.tool} answered the app.` }] };
  } else if (subtype === "list_permission_rules") {
    response = { state: { rules: [] } };
  } else if (subtype === "interrupt") {
    response = { still_queued: [] };
  }
  // What the user's servers are given to it as; the server's own entry has a
  // port and a token of its own on each side.
  const given = subtype === "mcp_set_servers" ? frame.request.servers : undefined;
  const users = Object.entries(given ?? {}).filter(([name]) => !isOwn(name));
  if (given) userConfigs = Object.fromEntries(users);
  // The redesign asks what fills the window before a result; the pin does not.
  if (subtype !== "get_context_usage") log({ control: subtype, ...(users.length > 0 ? { servers: userConfigs } : {}) });
  const outcome = refusal ? { subtype: "error", error: refusal } : { subtype: "success", response };
  const answer = () => send({ type: "control_response", response: { ...outcome, request_id: frame.request_id } });
  // The answer to the stop of a held agent comes after the notice of its end, so
  // that a server has stored what the notice says before it goes on.
  const stopsAgent = subtype === "stop_task" && heldAgent?.task === frame.request.task_id;
  if (!stopsAgent) answer();
  if (subtype === "stop_task" && workflow?.task === frame.request.task_id) {
    turns = turns.then(stopWorkflow).catch((error) => log({ error: String(error?.stack ?? error) }));
  }
  if (stopsAgent) {
    heldAgent.stop();
    delay(STOP_ANSWERED_MS).then(answer);
  }
  if (subtype === "interrupt" && held) {
    held = false;
    envelope({
      type: "user",
      message: { role: "user", content: [{ type: "text", text: "[Request interrupted by user]" }] },
      parent_tool_use_id: null,
    });
    void finish("", { interrupted: true });
  }
}

// Turns run one after another; control traffic is answered at any time.
for await (const line of createInterface({ input: process.stdin })) {
  const frame = JSON.parse(line);
  if (deaf) continue;
  if (frame.type === "control_request") void control(frame);
  else if (frame.type === "control_response") {
    pending.get(frame.response.request_id)?.(frame.response);
    pending.delete(frame.response.request_id);
  } else if (frame.type === "user") {
    const content = frame.message.content;
    const prompt =
      typeof content === "string"
        ? content
        : content.filter((part) => part.type === "text").map((part) => part.text).join("\n");
    log({ prompt });
    turns = turns.then(() => turn(prompt)).catch((error) => log({ error: String(error?.stack ?? error) }));
  }
}
if (!deaf) process.exit(0);
