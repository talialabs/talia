// A scripted `pi`, made from upstream's `fakePi.testkit.ts`: enough of
// `pi --version`, `pi auth check` and `pi --mode rpc` that a server built for
// the real one runs turns against it. What a turn does is chosen by words in the
// prompt:
//
//   PARITY RUN       thinking, a comment, a command with output, a final answer
//   PARITY ITEMS     an edit, a read and a tool of an extension
//   PARITY HOLD      a comment, a command that goes on, then nothing until it is aborted.
//                    The abort is answered at once, and the run ends once the server asks
//                    for the state: its Stop is then ahead of the end
//   PARITY HOLD OUT  the same, but the run ends at once, and the abort is answered when
//                    the server has read the usage: the end is then ahead of its Stop.
//                    The real Pi writes the end and the answer in this order, but with
//                    nothing between them, and which one a server handles first is chance
//   PARITY STEPS     with RUN, ITEMS or HOLD: each call waits for `$PARITY_SANDBOX/pi.step`,
//                    which the scenario writes once it saw what was before the call
//   PARITY STEER     waits for a second prompt and answers with it
//   PARITY ASK       asks whether a command may run, and says what the answer was
//   PARITY QUESTION  asks the user to pick, and says what was picked
//   PARITY SURVEY    asks as `ask_user_question` does, and says what was answered
//   PARITY DELEGATE  subagents of `pi-subagents`: one that answers, one whose
//                    launch is refused, and a run that goes on in the background
//                    until `$PARITY_SANDBOX/pi.done` is there, then starts Pi
//   PARITY FAIL      the model reports an error
//   PARITY CRASH     the process ends in the middle of an answer
//   PARITY RECALL    says what the user said before in this session
//   PARITY REWIND    takes the conversation back by one exchange itself, as `/tree` does, and answers
//   PARITY TOOLS     lists the server's tools, as the extension it is given would
//   PARITY WAKE      leaves a call running; once `$PARITY_SANDBOX/pi.wake` is there,
//                    starts by itself, ends the call and answers
//   anything else    one final answer
//
// Asked to predict the user's next message, it says `Run the tests next.`
//
// A `pi` that keeps no session is asked for titles and commit messages.
//
// `PARITY WAIT` in any of them holds the turn back until the scenario creates
// `$PARITY_SANDBOX/pi.go`. Sessions are files under HOME, as Pi keeps them.
// Every start and command is written to `$PARITY_SANDBOX/pi.log`.
import { appendFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { basename, join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const VERSION = "1.4.0";
const args = process.argv.slice(2);
const sandbox = process.env.PARITY_SANDBOX ?? homedir();
const LOG = join(sandbox, "pi.log");
const log = (entry) => appendFileSync(LOG, `${JSON.stringify({ pid: process.pid, ...entry })}\n`);

if (args[0] === "--version") {
  console.log(VERSION);
  process.exit(0);
}
if (args[0] === "auth") {
  console.log(JSON.stringify({ reason: "ok" }));
  process.exit(0);
}
const valueOf = (name) => {
  const at = args.indexOf(name);
  return at < 0 ? undefined : args[at + 1];
};
if (valueOf("--mode") !== "rpc") {
  console.error(`the scripted pi has no command ${args.join(" ")}`);
  process.exit(2);
}
const ephemeral = args.includes("--no-session");

const MODELS = [
  {
    provider: "anthropic",
    id: "claude-parity",
    name: "Claude Parity",
    api: "anthropic-messages",
    reasoning: true,
    contextWindow: 200_000,
  },
  { provider: "openai", id: "gpt-parity", name: "GPT Parity", reasoning: false, contextWindow: 128_000 },
];
const COMMANDS = [
  { name: "fix-tests", description: "Fix the failing tests", source: "extension" },
  { name: "skill:review", description: "Review the changes", source: "skill" },
];

let model = MODELS[0];
let thinkingLevel = "medium";
let streaming = false;
let compacting = false;
const queued = [];

// The session: a header line, then one entry a line.
const sessions = valueOf("--session-dir") ?? join(homedir(), ".pi", "agent", "sessions", "parity");
const session = { file: undefined, entries: [] };
// A copy is named after its source: a server starts the Pi that copies (`--fork`)
// beside a fresh one, and which of the two is up first is chance.
const newSession = (source) => {
  mkdirSync(sessions, { recursive: true });
  let at = 1;
  const stem = source === undefined ? undefined : basename(source, ".jsonl");
  const name = () => (stem === undefined ? String(at).padStart(4, "0") : `${stem}.${at}`);
  while (existsSync(join(sessions, `${name()}.jsonl`))) at += 1;
  session.file = join(sessions, `${name()}.jsonl`);
  session.entries = [];
  if (ephemeral) return;
  const header = { type: "session", version: 3, id: `parity-${name()}`, cwd: process.cwd() };
  writeFileSync(session.file, `${JSON.stringify(header)}\n`);
};
const openSession = (file) => {
  if (!existsSync(file)) return false;
  session.file = file;
  session.entries = readFileSync(file, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line))
    .filter((entry) => entry.type !== "session");
  return true;
};
// Goes on in a new file with these entries, as a fork does.
const branch = (entries) => {
  newSession(session.file);
  session.entries = entries;
  for (const entry of entries) appendFileSync(session.file, `${JSON.stringify(entry)}\n`);
};
const remember = (role, content, parentId = session.entries.at(-1)?.id ?? null) => {
  const id = `e${String(session.entries.length + 1).padStart(4, "0")}`;
  const entry = {
    type: "message",
    id,
    parentId,
    timestamp: new Date().toISOString(),
    message: { role, content, timestamp: 1_767_225_600_000 + session.entries.length * 1000 },
  };
  session.entries.push(entry);
  if (!ephemeral) appendFileSync(session.file, `${JSON.stringify(entry)}\n`);
};
if (!ephemeral && valueOf("--session") !== undefined) {
  if (!openSession(valueOf("--session"))) {
    console.error(`No session found at ${valueOf("--session")}`);
    process.exit(1);
  }
} else if (valueOf("--fork") !== undefined) {
  if (!openSession(valueOf("--fork"))) {
    console.error(`No session found at ${valueOf("--fork")}`);
    process.exit(1);
  }
  branch(session.entries);
} else {
  newSession();
}
log({
  start: true,
  ephemeral,
  resumed: valueOf("--session") !== undefined,
  forked: valueOf("--fork") !== undefined,
  file: ephemeral ? undefined : basename(session.file),
  // What a copy of a session is started with.
  ...(valueOf("--session-dir") === undefined
    ? {}
    : {
        guarded: args.some((arg) => arg.endsWith("suggestion-guard.ts")),
        mode: process.env.T3_PI_RUNTIME_MODE,
        cache: process.env.T3_PI_CACHE_SESSION_ID,
      }),
});

const send = (record) => process.stdout.write(`${JSON.stringify(record)}\n`);
const reply = (request, data, error) =>
  send({
    type: "response",
    id: request.id,
    command: request.type,
    success: error === undefined,
    ...(data === undefined ? {} : { data }),
    ...(error === undefined ? {} : { error }),
  });

// One answer of the model: what it wrote, and why it stopped.
let answer;
const usage = { input: 120, output: 30, cacheRead: 40, cacheWrite: 10, totalTokens: 200 };
const begin = () => {
  answer = { blocks: 0 };
  send({ type: "message_start", message: { role: "assistant", content: [] } });
};
const update = (assistantMessageEvent) => send({ type: "message_update", assistantMessageEvent });
const block = (kind, text) => {
  const contentIndex = answer.blocks;
  answer.blocks += 1;
  update({ type: `${kind}_start`, contentIndex });
  const middle = Math.ceil(text.length / 2);
  update({ type: `${kind}_delta`, contentIndex, delta: text.slice(0, middle) });
  update({ type: `${kind}_delta`, contentIndex, delta: text.slice(middle) });
  update({ type: `${kind}_end`, contentIndex, content: text });
  if (kind === "text") remember("assistant", [{ type: "text", text }]);
};
const end = (stopReason = "stop", errorMessage) =>
  send({
    type: "message_end",
    message: {
      role: "assistant",
      provider: model.provider,
      model: model.id,
      content: [],
      stopReason,
      usage,
      ...(errorMessage === undefined ? {} : { errorMessage }),
    },
  });
const say = (text) => {
  begin();
  block("text", text);
  end();
};
// A call starts a moment after what was said before it: items are listed by when
// they started, and in the same millisecond by their ids. A busy server may read
// both in one millisecond all the same, so `PARITY STEPS` waits for the scenario.
let inSteps = false;
const toolStart = async (id, name, input) => {
  const step = join(sandbox, "pi.step");
  if (inSteps) {
    while (!existsSync(step)) await delay(20);
    rmSync(step);
  } else await delay(10);
  send({ type: "tool_execution_start", toolCallId: id, toolName: name, args: input });
};
const toolEnd = (id, name, text, isError = false, details) =>
  send({
    type: "tool_execution_end",
    toolCallId: id,
    toolName: name,
    isError,
    result: { content: [{ type: "text", text }], ...(details === undefined ? {} : { details }) },
  });

let settle;
/** How a run that holds ends when it is aborted: "behind" its Stop or "ahead" of it. */
let holding;
/** What goes on once the server asks for the state, or for the usage. */
let onState;
let onStats;
const waiting = new Map();
const ask = (request) =>
  new Promise((resolve) => {
    waiting.set(request.id, resolve);
    send({ type: "extension_ui_request", ...request });
  });

// What the server gave the extension, and whether its tools answer.
async function tools() {
  const { T3_MCP_URL: url, T3_MCP_BEARER_TOKEN: token } = process.env;
  const extension = valueOf("--extension");
  const seen = [
    `mode ${process.env.T3_PI_RUNTIME_MODE ?? "unset"}`,
    `extension ${extension !== undefined && existsSync(extension) ? "loaded" : "missing"}`,
    `browser ${process.env.T3_MCP_BROWSER_TOOLS ?? "unset"}`,
  ].join(", ");
  if (url === undefined || token === undefined) return `${seen}, no tools`;
  let session;
  const post = async (body) => {
    const response = await fetch(url, {
      method: "POST",
      headers: {
        accept: "application/json, text/event-stream",
        authorization: token.startsWith("Bearer ") ? token : `Bearer ${token}`,
        "content-type": "application/json",
        "mcp-protocol-version": "2025-06-18",
        ...(session === undefined ? {} : { "mcp-session-id": session }),
      },
      body: JSON.stringify({ jsonrpc: "2.0", ...body }),
    });
    session = response.headers.get("mcp-session-id") ?? session;
    const text = await response.text();
    const data = text.split("\n").find((line) => line.startsWith("data:"));
    return text === "" ? undefined : JSON.parse(data === undefined ? text : data.slice(5));
  };
  await post({
    id: 1,
    method: "initialize",
    params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "pi", version: VERSION } },
  });
  await post({ method: "notifications/initialized", params: {} });
  const listed = await post({ id: 2, method: "tools/list", params: {} });
  const names = listed.result.tools.map((tool) => tool.name);
  const known = ["delegate_task", "preview_status", "t3_thread_read"].filter(
    (name) => names.includes(name) || names.includes(name.replace(/^t3_/, "")),
  );
  return `${seen}, tools ${known.join(" ")}`;
}

let turns = 0;
async function run(text) {
  streaming = true;
  inSteps = text.includes("PARITY STEPS");
  turns += 1;
  const call = (name) => `call-${name}-${turns}`;
  let aborted = false;
  const stopped = new Promise((resolve) => {
    settle = () => {
      aborted = true;
      resolve();
    };
  });
  send({ type: "agent_start" });
  send({ type: "message_start", message: { role: "user", content: [{ type: "text", text }] } });
  // A rewound conversation goes on from before the last thing the user said.
  const asked = session.entries.findLast((entry) => entry.message.role === "user");
  const from = text.includes("PARITY REWIND") ? (asked?.parentId ?? null) : undefined;
  remember("user", [{ type: "text", text }], from);
  // What the run's start stores is in before anything of the turn is.
  await delay(300);
  if (text.includes("PARITY WAIT")) {
    while (!existsSync(join(sandbox, "pi.go"))) await delay(20);
  }

  if (text.startsWith("Predict the human user's next message")) {
    say("Run the tests next.");
  } else if (text.includes("PARITY RUN")) {
    begin();
    block("thinking", "The command is safe to run.");
    block("text", "Running the command.");
    end("toolUse");
    const id = call("bash");
    await toolStart(id, "bash", { command: "echo parity" });
    send({
      type: "tool_execution_update",
      toolCallId: id,
      toolName: "bash",
      args: { command: "echo parity" },
      partialResult: { content: [{ type: "text", text: "parity\n" }] },
    });
    toolEnd(id, "bash", "parity\n");
    say("The command printed parity.");
  } else if (text.includes("PARITY ITEMS")) {
    say("Looking around.");
    const read = call("read");
    await toolStart(read, "read", { path: "README.md" });
    toolEnd(read, "read", "# parity\n");
    const edit = call("edit");
    await toolStart(edit, "edit", { path: "README.md", edits: [{ oldText: "parity", newText: "pi" }] });
    toolEnd(edit, "edit", "Successfully replaced 1 block in README.md.", false, {
      diff: "-1 # parity\n+1 # pi",
    });
    const other = call("lookup");
    await toolStart(other, "lookup", { word: "parity" });
    toolEnd(other, "lookup", "found it");
    say("Done with the items.");
  } else if (text.includes("PARITY HOLD")) {
    say("Holding until interrupted.");
    const id = call("bash");
    await toolStart(id, "bash", { command: "sleep 600" });
    holding = text.includes("PARITY HOLD OUT") ? "ahead" : "behind";
    await stopped;
    holding = undefined;
    toolEnd(id, "bash", "Command aborted", true);
    begin();
    end("aborted");
  } else if (text.includes("PARITY STEER")) {
    say("Waiting for a second word.");
    while (queued.length === 0 && !aborted) await delay(20);
    const second = queued.shift();
    if (second !== undefined) {
      send({ type: "message_start", message: { role: "user", content: [{ type: "text", text: second }] } });
      remember("user", [{ type: "text", text: second }]);
      say(`Then: ${second}`);
    }
  } else if (text.includes("PARITY ASK")) {
    const id = call("bash");
    begin();
    block("text", "I need to run a command.");
    end("toolUse");
    await toolStart(id, "bash", { command: "touch asked" });
    const answered = await ask({
      id: `ask-${turns}`,
      method: "confirm",
      title: "Allow bash?",
      message: "touch asked",
    });
    const allowed = answered.confirmed === true;
    toolEnd(id, "bash", allowed ? "" : "Tool execution was declined", !allowed);
    say(allowed ? "The command was allowed." : "The command was refused.");
  } else if (text.includes("PARITY SURVEY")) {
    const id = call("ask");
    const options = [
      { label: "Red", description: "A warm one" },
      { label: "Blue", description: "A cool one" },
    ];
    await toolStart(id, "ask_user_question", { questions: [{ header: "Color", question: "Which color?", options }] });
    const lines = options.map((option, index) => `${index + 1}. ${option.label} \u2014 ${option.description}`);
    const picked = await ask({
      id: `survey-${turns}`,
      method: "select",
      title: "[Color] Which color?",
      options: [...lines, "3. Type something."],
    });
    let answer = picked.value;
    if (answer === "3. Type something.") {
      // The words of the user's own are asked for in an input of their own.
      const typed = await ask({
        id: `typed-${turns}`,
        method: "input",
        title: `[Color] Which color?\n\n${lines.join("\n")}\n\nType your answer:`,
        placeholder: "",
      });
      answer = typed.value;
    }
    toolEnd(id, "ask_user_question", `${answer}`);
    say(`Answered ${answer}.`);
  } else if (text.includes("PARITY QUESTION")) {
    const answered = await ask({
      id: `question-${turns}`,
      method: "select",
      title: "Which color?",
      options: ["Red", "Blue"],
    });
    say(answered.value === undefined ? "No color was picked." : `Picked ${answered.value}.`);
  } else if (text.includes("PARITY FAIL")) {
    begin();
    end("error", "The model is over capacity.");
  } else if (text.includes("PARITY CRASH")) {
    begin();
    const contentIndex = 0;
    update({ type: "text_start", contentIndex });
    update({ type: "text_delta", contentIndex, delta: "About to go away." });
    // Long enough for the piece to be shown.
    await delay(500);
    process.exit(3);
  } else if (text.includes("PARITY RECALL")) {
    const said = session.entries
      .filter((entry) => entry.message.role === "user")
      .map((entry) => entry.message.content[0].text);
    say(`Before this: ${said.slice(0, -1).join(" | ")}`);
  } else if (text.includes("PARITY WAKE")) {
    const id = call("lookup");
    await toolStart(id, "lookup", { query: "parity" });
    say("The lookup goes on.");
    void wake(id);
  } else if (text.includes("PARITY DELEGATE")) {
    await delegate(call);
  } else if (text.includes("PARITY TOOLS")) {
    say(await tools());
  } else if (ephemeral) {
    // Only a title or a commit message is asked of a session that is not kept.
    say('Here it is: {"title": "A title from Pi", "subject": "Change the files", "body": "", "branch": "pi-parity"}');
  } else {
    say(`Reply to: ${text}`);
  }

  streaming = false;
  settle = undefined;
  send({ type: "agent_end", messages: [], willRetry: false });
  send({ type: "agent_settled", ...(aborted ? { aborted: true } : {}) });
}

const partial = (id, name, args, text, details) =>
  send({
    type: "tool_execution_update",
    toolCallId: id,
    toolName: name,
    args,
    partialResult: { content: [{ type: "text", text }], details },
  });

// The widget `pi-subagents` shows its background runs in.
const widget = (runs) =>
  send({
    type: "extension_ui_request",
    id: `widget-${turns}-${runs[0].state}`,
    method: "setWidget",
    widgetKey: "subagent-async",
    widgetLines: [
      `PI_SUBAGENT_ASYNC_JSON:${JSON.stringify({ kind: "pi-subagents.async-status-snapshot", version: 1, generatedAt: 2_000, runs })}`,
    ],
  });
const background = (state) => [
  {
    id: "run-parity",
    kind: "single",
    state,
    children: [{ id: "step-1", kind: "step", state, agent: "delegate", model: "anthropic/claude-parity" }],
  },
];

async function delegate(call) {
  const asked = { agent: "scout", task: "map the repo" };
  const member = (said, more) => ({
    ...asked,
    messages: [{ role: "assistant", content: [{ type: "text", text: said }] }],
    ...more,
  });
  const first = call("scout");
  await toolStart(first, "subagent", asked);
  await delay(150);
  partial(first, "subagent", asked, "(running...)", { mode: "single", results: [member("scanning files", { exitCode: 0 })] });
  await delay(150);
  toolEnd(first, "subagent", "done", false, {
    mode: "single",
    results: [member("the repo has one file", { exitCode: 0, stopReason: "stop", model: "anthropic/claude-parity" })],
  });
  const refused = call("refused");
  await toolStart(refused, "subagent", asked);
  await delay(150);
  partial(refused, "subagent", asked, "(running...)", { mode: "single", results: [member("", { exitCode: 0 })] });
  await delay(150);
  toolEnd(refused, "subagent", "403 Key limit exceeded.", true, {});
  const later = call("background");
  await toolStart(later, "subagent", { agent: "delegate", task: "review", async: true });
  await delay(150);
  widget(background("running"));
  toolEnd(later, "subagent", "Async run started: run-parity", false, { asyncId: "run-parity", results: [] });
  // The members are stored before the turn's end changes the session, which is
  // written ahead of what still waits.
  await delay(500);
  say("The subagents are at work.");
  void finish();
}

// The background run ends, and its result wakes Pi.
async function finish() {
  while (!existsSync(join(sandbox, "pi.done"))) await delay(20);
  widget(background("complete"));
  // The member is stored before the run that reads the result is made.
  await delay(500);
  streaming = true;
  send({ type: "agent_start" });
  await delay(500);
  say("The background run is done.");
  streaming = false;
  send({ type: "agent_end", messages: [], willRetry: false });
  send({ type: "agent_settled" });
}

// An extension wakes Pi when the call it left running is done.
async function wake(id) {
  while (!existsSync(join(sandbox, "pi.wake"))) await delay(20);
  streaming = true;
  send({ type: "agent_start" });
  // The run for this is made before the call's end is stored, and that before
  // the answer.
  await delay(500);
  toolEnd(id, "lookup", "found");
  await delay(300);
  say("The lookup found it.");
  streaming = false;
  send({ type: "agent_end", messages: [], willRetry: false });
  send({ type: "agent_settled" });
}

async function compact(request) {
  compacting = true;
  send({ type: "compaction_start", reason: "manual" });
  await delay(20);
  compacting = false;
  send({
    type: "compaction_end",
    reason: "manual",
    result: { summary: "What was said, shorter.", tokensBefore: 10_000, estimatedTokensAfter: 2_000 },
    aborted: false,
    willRetry: false,
  });
  reply(request);
}

function handle(request) {
  switch (request.type) {
    case "get_state":
      if (onState !== undefined) {
        onState();
        onState = undefined;
        // The run writes its end first.
        return void setImmediate(handle, request);
      }
      return reply(request, {
        model,
        thinkingLevel,
        isStreaming: streaming,
        isCompacting: compacting,
        sessionFile: session.file,
        sessionId: "parity",
        messageCount: session.entries.length,
        pendingMessageCount: queued.length,
      });
    case "get_available_models":
      return reply(request, { models: MODELS });
    case "get_commands":
      return reply(request, { commands: COMMANDS });
    case "set_model": {
      const found = MODELS.find((it) => it.provider === request.provider && it.id === request.modelId);
      if (found === undefined) return reply(request, undefined, "Model not found");
      model = found;
      return reply(request, model);
    }
    case "set_thinking_level":
      thinkingLevel = request.level;
      return reply(request);
    case "set_session_name":
      return reply(request);
    case "new_session":
      newSession();
      return reply(request, { cancelled: false });
    case "switch_session":
      if (!openSession(request.sessionPath)) return reply(request, undefined, "Session not found");
      return reply(request, { cancelled: false });
    case "fork": {
      const byId = new Map(session.entries.map((entry) => [entry.id, entry]));
      const target = byId.get(request.entryId);
      if (target === undefined) return reply(request, undefined, "Invalid entry ID for forking");
      const path = [];
      for (let id = target.parentId; id !== null; id = byId.get(id).parentId) path.unshift(byId.get(id));
      branch(path);
      return reply(request, { text: target.message.content[0].text, cancelled: false });
    }
    case "get_entries": {
      const after = session.entries.findIndex((entry) => entry.id === request.since) + 1;
      return reply(request, {
        entries: request.since === undefined ? session.entries : session.entries.slice(after),
        leafId: session.entries.at(-1)?.id ?? null,
      });
    }
    case "get_last_assistant_text": {
      const last = session.entries.findLast((entry) => entry.message.role === "assistant");
      return reply(request, { text: last?.message.content[0].text ?? null });
    }
    case "get_messages":
      return reply(request, { messages: session.entries.map((entry) => entry.message) });
    case "get_session_stats":
      reply(request, { contextUsage: { contextWindow: model.contextWindow, tokens: 1_234 } });
      onStats?.();
      onStats = undefined;
      return;
    case "clear_queue":
      return reply(request, { steering: queued.splice(0), followUp: [] });
    case "abort":
      if (holding === "ahead") {
        onStats = () => reply(request);
        return settle();
      }
      if (holding === "behind") onState = settle;
      else settle?.();
      return reply(request);
    case "compact":
      return void compact(request);
    case "extension_ui_response": {
      const resolve = waiting.get(request.id);
      waiting.delete(request.id);
      return resolve?.(request);
    }
    case "prompt": {
      const message = String(request.message);
      if (message.startsWith("/t3-") || message.startsWith("/fix-tests")) {
        return reply(request, { disposition: "handled" });
      }
      if (streaming) {
        queued.push(message);
        return reply(request, { disposition: "queued" });
      }
      reply(request);
      return void run(message);
    }
    default:
      return reply(request, undefined, `Unknown command: ${request.type}`);
  }
}

let input = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  input += chunk;
  for (let at = input.indexOf("\n"); at >= 0; at = input.indexOf("\n")) {
    const line = input.slice(0, at);
    input = input.slice(at + 1);
    if (line === "") continue;
    const request = JSON.parse(line);
    // Without the words of a prompt: a scenario records its own.
    log({ command: request.type });
    handle(request);
  }
});
process.stdin.on("end", () => process.exit(0));
