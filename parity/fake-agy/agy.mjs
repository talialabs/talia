// A scripted stand-in for `agy`, Google's Antigravity CLI, as an ACP agent. Its
// answer to `initialize` is what release 1.6.1 says with an empty profile; what
// a turn sends has the shapes upstream's tests use. What a turn does is decided
// by a word in the prompt, as for the fake `claude`:
//
//   PARITY HOLD   say something, then wait to be cancelled
//   PARITY STEER  say something, wait for another prompt, and answer that one
//   PARITY TOOL   ask permission to run a command, then report the answer
//   PARITY WRITE  write parity.txt in the working directory
//   PARITY PLAN   go through a two-step checklist
//   PARITY ASK    ask the user a question with two answers
//   PARITY RECALL say how many prompts the session has had
//   PARITY AGENTS start a subagent, then a swarm worker with a session of its own
//   PARITY DETACH record a subagent that goes on by itself, then wait as HOLD
//   PARITY LATER  answer while a command runs; when released, end the command,
//                 when released again, say something nobody asked for, and
//                 when released once more, end that reply
//   PARITY LEAVE  answer while a subagent works; when released, it reports, and
//                 when released again, that reply ends
//   anything else answer in two paragraphs
//
// A question for a short text is answered with a title.
//
// A sign-in with a code leaves a login file in the profile, which `agy usage
// --json` answers for and a sign-out removes.
//
// Real `agy` keeps files about its subagents beside its conversations, which the
// server reads. PARITY AGENTS writes the transcript of the swarm worker. PARITY
// DETACH writes the records of one at work; the prompt that carries on after a
// restart finds it done and has it report.
//
// A session is a file in the profile, so that it can be resumed after a restart.
// With `.parity-agy-conversations` in the home it is a database in the folder where
// real `agy` has it, open as long as the agent runs, as `talia import` finds it.
//
// `agy acp --login` prints Google's link and reads the code: `4/good` signs in,
// any other fails. It is signed in until somebody signs out, unless
// `.parity-agy-signed-out` in the home says that nobody ever was.
// `agy usage --json` answers for a login file, which a sign-in with a code
// leaves in the profile and a sign-out removes.
import { appendFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as delay } from "node:timers/promises";

const VERSION = process.env.FAKE_AGY_VERSION ?? "1.6.1";
const args = process.argv.slice(2);
const logFile = process.env.PARITY_CLAUDE_LOG;
const log = (entry) => {
  if (logFile) appendFileSync(logFile, `${JSON.stringify({ pid: process.pid, agy: true, ...entry })}\n`);
};
if (args[0] === "--version") {
  console.log(VERSION);
  process.exit(0);
}
if (args[0] === "acp" && args.includes("--help")) {
  console.log("Usage: agy acp");
  process.exit(0);
}
const flag = (name) => args[args.indexOf(name) + 1];
if (args.includes("usage")) {
  const token = join(process.env.HOME, ".gemini", "antigravity-cli", "antigravity-oauth-token");
  if (!existsSync(token)) {
    console.error("Please sign in.");
    process.exit(1);
  }
  const bucket = (id, window, fraction) => ({ id, window, remaining_fraction: fraction, reset_time: "2040-01-01T00:00:00Z" });
  const groups = [{ name: "Gemini Models", buckets: [bucket("gemini-5h", "5h", 0.75), bucket("gemini-weekly", "weekly", 0.4)] }];
  console.log(JSON.stringify({ status: "SUCCESS", command: { name: "usage", data: { groups } } }));
  process.exit(0);
}
if (args[0] !== "acp" || !args.includes("--gemini-dir")) {
  console.error(`fake agy: unsupported arguments: ${args.join(" ")}`);
  process.exit(1);
}
const kept = [
  "AGY_ACP_FORCE_FILE_STORAGE",
  "AGY_CLI_DISABLE_AUTO_UPDATE",
  "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
  "GEMINI_API_KEY",
  "GEMINI_HOME",
  "GOOGLE_API_KEY",
  "SSH_CONNECTION",
  "SSL_CERT_FILE",
  "T3CODE_THREAD_ID",
];
log({ args, cwd: process.cwd(), env: Object.fromEntries(kept.map((name) => [name, process.env[name]])) });

const login = join(flag("--gemini-dir"), "parity-login");
const isSignedIn = () =>
  existsSync(login) ? readFileSync(login, "utf8") === "in" : !existsSync(join(process.env.HOME, ".parity-agy-signed-out"));
if (args.includes("--login")) {
  const link = new URL("https://accounts.google.com/o/oauth2/auth");
  link.search = new URLSearchParams({
    response_type: "code",
    redirect_uri: "https://antigravity.google/oauth-callback",
    state: "parity-state",
  });
  console.log(`Open this link to sign in:\n  ${link}\nThen paste the code.`);
  for await (const code of createInterface({ input: process.stdin })) {
    log({ code });
    // The address of the page with the code will do too.
    const pasted = URL.canParse(code) ? new URL(code).searchParams.get("code") : code;
    if (pasted !== "4/good") process.exit(1);
    writeFileSync(login, "in");
    const profile = join(flag("--gemini-dir"), flag("--app-data-dir"));
    mkdirSync(profile, { recursive: true });
    writeFileSync(join(profile, "antigravity-oauth-token"), JSON.stringify({ id_token_email: "person@parity.invalid" }));
    process.exit(0);
  }
  process.exit(1);
}

const sessions = join(flag("--gemini-dir"), flag("--app-data-dir"), "parity-sessions");
mkdirSync(sessions, { recursive: true });
const file = (id) => join(sessions, `${id}.json`);

const databases = new Map();
/** The database of a session; none where there is none and it is not to be made. */
function database(id, create = false) {
  const folder = join(flag("--gemini-dir"), flag("--app-data-dir"), "conversations");
  const path = join(folder, `${id}.db`);
  if (!databases.has(id) && (create || existsSync(path))) {
    mkdirSync(folder, { recursive: true });
    const opened = new DatabaseSync(path);
    opened.exec("PRAGMA journal_mode = WAL; CREATE TABLE IF NOT EXISTS parity (known TEXT)");
    databases.set(id, opened);
  }
  return databases.get(id);
}
const inDatabases = existsSync(join(process.env.HOME, ".parity-agy-conversations"));
const isKept = (id) => (inDatabases ? database(id) !== undefined : existsSync(file(id)));
const recall = (id) => JSON.parse(inDatabases ? database(id).prepare("SELECT known FROM parity").get().known : readFileSync(file(id), "utf8"));
function keep(id, known) {
  if (!inDatabases) return writeFileSync(file(id), JSON.stringify(known));
  const kept = database(id, true);
  kept.exec("DELETE FROM parity");
  kept.prepare("INSERT INTO parity VALUES (?)").run(JSON.stringify(known));
}

// The records of `agy` about a conversation, as release 1.5 writes them.
const brain = join(flag("--gemini-dir"), flag("--app-data-dir"), "brain");
const CHILD = "parity-detached-child";
function note(conversation, folder, name, body) {
  const directory = join(brain, conversation, ".system_generated", folder);
  mkdirSync(directory, { recursive: true });
  writeFileSync(join(directory, name), JSON.stringify(body));
}
function detach(parent, prompt) {
  note(parent, "subagents", `${CHILD}.json`, {
    conversationId: CHILD,
    subagentDescriptor: { typeName: "self", role: "Watcher" },
    state: "SUBAGENT_STATE_ALIVE",
  });
  const call = { id: "call-detached", name: "invoke_subagent", argumentsJson: JSON.stringify({ Role: "Watcher", Prompt: prompt }) };
  note(CHILD, "messages", "launch.json", {
    id: "launch",
    sender: parent,
    priority: "MESSAGE_PRIORITY_HIGH",
    timestamp: new Date().toISOString(),
    content: prompt,
    sourceMetadata: { tool: { conversationId: parent, toolCall: call } },
  });
}
const detached = () => existsSync(join(brain, CHILD, ".system_generated", "messages", "launch.json"));
/** What a worker with a session of its own has thought, done and answered. */
function record(conversation, ...steps) {
  const directory = join(brain, conversation, ".system_generated", "logs");
  mkdirSync(directory, { recursive: true });
  writeFileSync(join(directory, "transcript.jsonl"), steps.map((step, step_index) => `${JSON.stringify({ step_index, ...step })}\n`).join(""));
}
const reportBack = (parent) =>
  note(parent, "messages", "report.json", { id: "report", sender: CHILD, timestamp: new Date().toISOString(), content: "Watched." });

// Ids end up in the server's own, so they count up from a file beside the log:
// the same on both servers, and unique across restarts. talia opens a session
// more, to learn the models, so sessions have a count of their own, and that one
// another: a thread's session id is inside ids that cannot be matched up, such
// as the digest that names a subagent's thread.
const counts = {};
function next(what = "ids") {
  const counter = logFile && `${logFile}.${what}`;
  if (counter && existsSync(counter)) counts[what] = Number(readFileSync(counter, "utf8"));
  counts[what] = (counts[what] ?? 0) + 1;
  if (counter) writeFileSync(counter, String(counts[what]));
  return counts[what];
}

const send = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
const waiting = new Map();
let requests = 0;
const ask = (method, params) =>
  new Promise((resolve) => {
    const id = `agy-${++requests}`;
    waiting.set(id, resolve);
    send({ id, method, params });
  });

const select = (id, name, category, currentValue, values) => ({
  type: "select",
  id,
  name,
  category,
  currentValue,
  options: values.map(([value, name]) => ({ value, name })),
});
let model = "gemini-parity-pro";
let level = "high";
const configOptions = () => [
  select("model", "Model", "model", model, [["gemini-parity-pro", "Gemini Parity Pro"], ["gemini-parity-flash", "Gemini Parity Flash"]]),
  select("thinking", "Thinking", "thought_level", level, [["low", "Low"], ["high", "High"]]),
];
let mode = "default";
const setup = () => ({
  configOptions: configOptions(),
  modes: { currentModeId: mode, availableModes: [{ id: "default", name: "Default" }, { id: "auto", name: "Auto" }] },
});

let session;
let cancelled = false;
let onCancel = () => {};
let onSteer;
const update = (fields) => send({ method: "session/update", params: { sessionId: session, update: fields } });
const say = (text) => update({ sessionUpdate: "agent_message_chunk", content: { type: "text", text } });
const usage = () => update({ sessionUpdate: "usage_update", used: 1200, size: 1000000 });
/** Waits for the scenario to let `step` happen. */
const released = async (step) => {
  while (!existsSync(`${logFile}.${step}`)) await delay(10);
};
const ended = (stopReason = "end_turn") => ({
  stopReason,
  usage: { totalTokens: 30, inputTokens: 20, outputTokens: 10, cachedReadTokens: 0, thoughtTokens: 0 },
});

async function permitted(call, question) {
  const answer = await ask("session/request_permission", {
    sessionId: session,
    toolCall: { ...call, title: question },
    options: [
      { optionId: "allow_once", name: "Allow once", kind: "allow_once" },
      { optionId: "allow_always", name: "Always allow", kind: "allow_always" },
      { optionId: "reject_once", name: "Deny", kind: "reject_once" },
    ],
  });
  return answer.outcome?.optionId ?? answer.outcome?.outcome;
}

async function turn(text) {
  // A question for a short text holds the user's words, so it comes first.
  if (text.startsWith("Use only the input below.")) {
    say(JSON.stringify({ title: "A title by Antigravity", needsRefinement: false }));
    return ended();
  }
  const has = (word) => text.includes(`PARITY ${word}`);
  if (has("WAIT")) while (!existsSync(`${logFile}.go`)) await delay(10);
  if (text.includes("Continue where you left off") && detached()) reportBack(session);
  if (has("HOLD") || has("DETACH")) {
    if (has("DETACH")) detach(session, "Watch the logs.");
    say("Holding until interrupted.");
    await new Promise((resolve) => {
      onCancel = resolve;
      if (cancelled) resolve();
    });
    return ended("cancelled");
  }
  if (has("LATER")) {
    const call = { toolCallId: `call-${next()}`, title: "Running run_command", kind: "execute" };
    update({ sessionUpdate: "tool_call", ...call, status: "in_progress", rawInput: { CommandLine: "sleep 100" } });
    say("It runs in the background.");
    usage();
    (async () => {
      await released("done");
      update({ sessionUpdate: "tool_call_update", toolCallId: call.toolCallId, status: "completed" });
      await delay(20);
      say("It is done.");
      usage();
      await released("wake");
      say("I woke up by myself.");
      await released("woke");
      usage();
    })();
    return ended();
  }
  if (has("LEAVE")) {
    detach(session, "Watch the logs.");
    const call = { toolCallId: "call-detached", title: "Running invoke_subagent", kind: "other" };
    const rawInput = { Role: "Watcher", Prompt: "Watch the logs." };
    update({ sessionUpdate: "tool_call", ...call, status: "in_progress", rawInput });
    await delay(20);
    update({ sessionUpdate: "tool_call_update", toolCallId: call.toolCallId, status: "completed", rawOutput: "Started." });
    await delay(20);
    say("The watcher is at work.");
    usage();
    const conversation = session;
    (async () => {
      await released("report");
      reportBack(conversation);
      say("The watcher reported.");
      await released("reported");
      usage();
    })();
    return ended();
  }
  if (has("STEER")) {
    const steered = new Promise((resolve) => (onSteer = resolve));
    say("First I look around.");
    usage();
    const more = await steered;
    say(`Then I was told: ${more}`);
    usage();
    return ended();
  }
  if (has("TOOL")) {
    const command = "printf 'one\\ntwo\\n'";
    const call = {
      toolCallId: `call-${next()}`,
      title: "Running run_command",
      kind: "execute",
      rawInput: { CommandLine: command, Cwd: process.cwd() },
    };
    say("I run a command.");
    await delay(20);
    update({ sessionUpdate: "tool_call", ...call, status: "pending" });
    const answer = await permitted({ ...call, status: "pending" }, "Run run_command?");
    if (answer?.startsWith("allow")) {
      update({ sessionUpdate: "tool_call_update", toolCallId: call.toolCallId, status: "in_progress" });
      update({
        sessionUpdate: "tool_call_update",
        toolCallId: call.toolCallId,
        status: "completed",
        rawOutput: { combinedOutput: "one\ntwo\n", exitCode: 0 },
      });
      say("It printed two lines.");
    } else {
      update({ sessionUpdate: "tool_call_update", toolCallId: call.toolCallId, status: "failed" });
      say(`I may not: ${answer}.`);
    }
  } else if (has("WRITE")) {
    const path = join(process.cwd(), "parity.txt");
    const call = {
      toolCallId: `call-${next()}`,
      title: "Running write_to_file",
      kind: "edit",
      rawInput: { TargetFile: path, CodeContent: "written\n" },
      locations: [{ path }],
      content: [{ type: "diff", path, oldText: null, newText: "written\n" }],
    };
    update({ sessionUpdate: "tool_call", ...call, status: "pending" });
    const answer = await permitted({ ...call, status: "pending" }, "Run write_to_file?");
    if (answer?.startsWith("allow")) writeFileSync(path, "written\n");
    update({
      sessionUpdate: "tool_call_update",
      toolCallId: call.toolCallId,
      status: answer?.startsWith("allow") ? "completed" : "failed",
    });
    say("The file is written.");
  } else if (has("PLAN")) {
    const step = async (id, first, second) => {
      const rawInput = { steps: [{ title: "Look", status: first }, { title: "Leap", status: second }] };
      const call = { toolCallId: id, title: "Run update_steps", kind: "other" };
      update({ sessionUpdate: "tool_call", ...call, status: "in_progress", rawInput });
      update({ sessionUpdate: "tool_call_update", toolCallId: id, status: "completed" });
      await delay(20);
    };
    await step(`call-${next()}`, "in_progress", "pending");
    await step(`call-${next()}`, "done", "done");
    say("Both steps are done.");
  } else if (has("ASK")) {
    const answer = await ask("session/request_permission", {
      sessionId: session,
      toolCall: { toolCallId: `interaction_${next()}`, title: "Which colour?", kind: "other" },
      options: [
        { optionId: "red", name: "Red", kind: "allow_once" },
        { optionId: "blue", name: "Blue", kind: "allow_once" },
      ],
    });
    say(`You chose ${answer.outcome?.optionId ?? "nothing"}.`);
  } else if (has("AGENTS")) {
    say("I ask for help.");
    await delay(20);
    const started = async (title, rawInput, rawOutput) => {
      const toolCallId = `call-${next()}`;
      const call = { toolCallId, title, kind: "other", status: "in_progress", rawInput };
      update({ sessionUpdate: "tool_call", ...call });
      await delay(20);
      update({ sessionUpdate: "tool_call_update", toolCallId, status: "completed", rawOutput });
      await delay(20);
    };
    const Prompt = "Read the change and say what you see.";
    await started("Running invoke_subagent", { Subagents: [{ Role: "Reviewer", Prompt }] }, "Started.");
    const worker = { action: "add", name: "scout", brief: "Look around." };
    record(
      "parity-child",
      { type: "SYSTEM_MESSAGE", content: "Look around." },
      { type: "PLANNER_RESPONSE", thinking: "Where to look?", tool_calls: [{ name: "run_command", args: { CommandLine: '"ls"' } }] },
      { type: "GENERIC", status: "DONE", content: "parity.txt" },
      { type: "PLANNER_RESPONSE", content: "There is one file." },
    );
    await started("Run swarm", worker, { conversation_id: "parity-child", model: "gemini-parity-flash" });
    say("They are at work.");
    // The usage update ends the reply, and with it the subagents' work. The
    // prompt's answer waits, so that the end of the turn cannot overtake that.
    usage();
    await delay(200);
    return ended();
  } else if (has("RECALL")) {
    say(`This is prompt ${recall(session).prompts}.`);
  } else {
    update({ sessionUpdate: "agent_thought_chunk", content: { type: "text", text: "I think. " } });
    // Items of the same millisecond would be sorted by their id.
    await delay(20);
    say("The first paragraph.\n\n");
    say("The second one.");
  }
  if (cancelled) return ended("cancelled");
  usage();
  return ended();
}

const running = new Set();
const methods = {
  initialize: () => ({
    protocolVersion: 1,
    agentCapabilities: {
      loadSession: true,
      promptCapabilities: { image: true, audio: true, embeddedContext: true },
      sessionCapabilities: { resume: {}, close: {}, load: {}, list: {}, additionalDirectories: {}, fork: {} },
      mcpCapabilities: { http: true },
      auth: { logout: {} },
      _meta: { antigravity: { tier: true, systemPrompt: { append: true }, autoReview: true, turnUsage: true } },
    },
    agentInfo: { name: "Antigravity ACP Server", version: VERSION },
    authMethods: [
      { id: "oauth-personal", name: "Continue with Google", description: "Log in with your Google account" },
      { id: "gemini-api-key", name: "Gemini API key", description: "Use an API key with Gemini Developer API" },
    ],
  }),
  authenticate: () => {
    if (!isSignedIn()) throw { code: -32000, message: "Authentication required" };
    return {};
  },
  logout: () => {
    writeFileSync(login, "out");
    rmSync(join(flag("--gemini-dir"), flag("--app-data-dir"), "antigravity-oauth-token"), { force: true });
    return {};
  },
  "session/new": ({ cwd }) => {
    // Sessions nobody sees are numbered apart.
    const [group, what] = cwd?.endsWith("/talia-probe")
      ? ["9000", "probes"]
      : cwd?.includes("t3-antigravity-text-") ? ["a000", "texts"] : ["8000", "sessions"];
    session = `00000000-0000-4000-${group}-${String(next(what)).padStart(12, "0")}`;
    keep(session, { prompts: 0 });
    return { sessionId: session, ...setup() };
  },
  "session/fork": ({ sessionId }) => {
    if (!existsSync(file(sessionId))) throw { code: -32602, message: `Session not found: ${sessionId}` };
    session = `00000000-0000-4000-8000-${String(next("sessions")).padStart(12, "0")}`;
    writeFileSync(file(session), readFileSync(file(sessionId)));
    return { sessionId: session, ...setup() };
  },
  "session/resume": async ({ sessionId }) => {
    // Held back while a scenario asks, so that it can watch what follows.
    while (existsSync(`${logFile}.hold-resume`)) await delay(10);
    if (!isKept(sessionId)) throw { code: -32602, message: `Session not found: ${sessionId}` };
    session = sessionId;
    return setup();
  },
  "session/set_config_option": ({ configId, value }) => {
    if (configId === "model") model = value;
    else level = value;
    return { configOptions: configOptions() };
  },
  "session/set_mode": ({ modeId }) => {
    if (!["default", "auto"].includes(modeId)) throw { code: -32602, message: `Unknown mode: ${modeId}` };
    mode = modeId;
    return {};
  },
  "session/prompt": async ({ prompt }) => {
    const text = prompt.flatMap((block) => (block.type === "text" ? [block.text] : [])).join("\n");
    keep(session, { prompts: recall(session).prompts + 1 });
    // A prompt sent into a running one is read there, and ends with it.
    const before = [...running].at(-1);
    let answer;
    if (before) {
      onSteer?.(text);
      answer = before;
    } else {
      cancelled = false;
      answer = turn(text);
    }
    running.add(answer);
    try {
      return await answer;
    } finally {
      running.delete(answer);
    }
  },
};
methods["session/load"] = methods["session/resume"];

for await (const line of createInterface({ input: process.stdin })) {
  if (line.trim() === "") continue;
  const { id, method, params, result, error } = JSON.parse(line);
  if (method === undefined) {
    log({ answer: result ?? error });
    waiting.get(id)?.(result ?? {});
    waiting.delete(id);
  } else if (method === "session/prompt") {
    // What the instructions say depends on the tools a server has.
    const known = /<((?:t3_code|talia)_\w+)>[^]*<\/\1>/g;
    const blocks = params.prompt.map((block) => (block.text ? { ...block, text: block.text.replace(known, "<$1>") } : block));
    log({ prompt: blocks.map((block) => block.text ?? "").join("\n"), blocks });
  } else if (method === "initialize") {
    // Upstream also offers the protocol's second generation and prompt
    // suggestions. talia has neither.
    const { promptSuggestions, ...sessionCapabilities } = params.clientCapabilities.session;
    log({ method, clientInfo: params.clientInfo, clientCapabilities: { ...params.clientCapabilities, session: sessionCapabilities } });
  } else {
    // Each server makes its own token.
    const secret = (key, value) => (typeof value === "string" ? value.replace(/^Bearer .+/, "Bearer ...") : value);
    log({ method, params: JSON.parse(JSON.stringify(params ?? null), secret) });
  }
  if (method === "session/cancel") {
    cancelled = true;
    onCancel();
  } else if (method !== undefined && id !== undefined) {
    const answer = (async () => {
      const run = methods[method];
      if (run === undefined) throw { code: -32601, message: `Method not found: ${method}` };
      return run(params);
    })();
    answer.then(
      (result) => send({ id, result }),
      ({ code = -32603, message }) => send({ id, error: { code, message } }),
    );
  }
}
