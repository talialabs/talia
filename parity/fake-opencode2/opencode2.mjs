// A scripted OpenCode 2: enough of `--version` and `serve` that a server built
// for the real one lists it and runs turns on it. The shapes are those of
// upstream's own tests and of the protocol's schemas. A provider instance uses
// it with `binaryPath: "opencode2"`. Every start and request is written to
// `$PARITY_SANDBOX/opencode2.log`, and sessions outlast a restart. The words of
// a prompt say what the turn does: RUN a command, ASK a question, HOLD until
// stopped, FAIL; SCRIPT shows the user a message and a page from inside a Code
// Mode script, over T3's own tools; DELEGATE has a subagent do the work, which
// asks before it runs a command; anything else is answered. With BACKGROUND a
// SCRIPT, a SHELL or a DELEGATE goes on after its turn, until `opencode2.wake`
// in the sandbox names it: then its report wakes the model, or is read by the
// turn that runs, if that waits for it (READ). A DELEGATE only starts to work
// when it says `begin`. `output` there has the shell
// write more, and `other` is a prompt of another client. With MARK the model
// says that it waits for the shell, and a DELEGATE with PERMIT has its subagent
// ask for a permission when it is told to end. Shells and scripts outlast a
// restart, as on a server that somebody else runs; `opencode2.deaf` makes the
// next reads of the running scripts fail, as often as it says. `/goal` has the
// model work at a goal until it is reached, in two executions; with QUIETLY it is
// paused after the first, and nobody is told. With DROP the event stream of
// every client breaks in the middle of the turn, which goes on unheard and then
// heard again; with ASK it asks for a permission meanwhile, with FINISHED it
// ends. `drop shell` in `opencode2.wake` breaks it between the turns and ends the
// shell meanwhile, `drop rest` the subagent and the script, and `opencode2.heard`
// counts how often somebody listened again. A DELEGATE that is KEPT writes a
// history.
// A server lists what
// it knows at its start; the file `opencode2-discovered` in the sandbox says
// that it has learned more, which it then announces as OpenCode 2 does.
// `upgrade` installs the next release, which only a server started after it
// runs. `serve --service` is the background service a user registers: it
// listens where the file `opencode2-service-port` says, asks for a password of
// its own, writes its registration, and hands its terminals to the next one.
import { appendFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { textRoute } from "./texts.mjs";

const args = process.argv.slice(2);
const sandbox = process.env.PARITY_SANDBOX ?? homedir();
const INSTALLED = join(sandbox, "opencode2-version");
const VERSION = existsSync(INSTALLED) ? readFileSync(INSTALLED, "utf8") : "2.3.4";
const SERVICE_PASSWORD = "parity-service";
const LOG = join(sandbox, "opencode2.log");
const log = (entry) => appendFileSync(LOG, `${JSON.stringify({ pid: process.pid, ...entry })}\n`);

if (args[0] === "--version") {
  console.log(VERSION);
  process.exit(0);
}
if (args[0] === "upgrade") {
  writeFileSync(INSTALLED, "2.4.0");
  log({ upgrade: args.slice(1) });
  process.exit(0);
}
if (args[0] !== "serve") {
  console.error(`the scripted opencode2 has no command ${args.join(" ")}`);
  process.exit(2);
}
const option = (name) => args.find((arg) => arg.startsWith(`--${name}=`))?.split("=")[1];
const hostname = option("hostname") ?? "127.0.0.1";
const service = args.includes("--service");
const port = service ? Number(readFileSync(join(sandbox, "opencode2-service-port"), "utf8")) : Number(option("port") ?? 4096);
const password = service ? SERVICE_PASSWORD : (process.env.OPENCODE_PASSWORD ?? "");
log({
  start: true,
  args: args.map((arg) => arg.replace(/^--port=\d+$/, "--port=N")),
  cwd: process.cwd(),
  config: process.env.OPENCODE_CONFIG_CONTENT ?? null,
  password: password === "" ? "none" : "set",
  // What a service that replaces another is given.
  ...(service
    ? {
        handoff: process.env.OPENCODE_PTY_HANDOFF ?? null,
        configured: process.env.PARITY_SERVICE_ENV ?? null,
        electron: process.env.ELECTRON_RUN_AS_NODE ?? null,
      }
    : {}),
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

/** Written by a scenario once discovery is to end. */
const DISCOVERED = join(sandbox, "opencode2-discovered");
const discovered = () => existsSync(DISCOVERED);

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
  ...(discovered() ? [model("opencode", "late-parity", "Late Parity", { variants: variants("low") })] : []),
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
  ...(discovered() ? [{ id: "parity-late", name: "parity-late", path: join(homedir(), "late", "SKILL.md"), content: "Late." }] : []),
];
const commands = () => [
  { name: "parity", description: "A command of the scripted OpenCode 2" },
  { name: "init" },
  { name: "goal", description: "Work until a goal is reached" },
  ...(discovered() ? [{ name: "late", description: "A command learned later" }] : []),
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

const HEARD = join(sandbox, "opencode2.heard");
/** How often the event stream broke, and until when nobody gets another one. */
let drops = 0;
let silent = 0;
/** Until a client came back and read what it missed. */
let heard = Promise.resolve();
let back;
/** The event stream of every client breaks, and none gets another for `ms`. */
function drop(ms) {
  drops += 1;
  silent = Date.now() + ms;
  heard = new Promise((resolve) => {
    back = resolve;
  });
  for (const listener of listeners) listener.end();
  listeners.clear();
}
/** Somebody asks what runs, as a client does that is back: it reads on for a moment. */
function returned() {
  if (back === undefined || Date.now() < silent) return;
  const done = back;
  back = undefined;
  delay(1500).then(() => {
    writeFileSync(HEARD, String(drops));
    done();
  });
}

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

// A server that starts later knows it from the start, and says nothing.
let announced = discovered();
setInterval(() => {
  if (announced || !discovered()) return;
  announced = true;
  // One change is announced as a burst of events.
  for (let count = 0; count < 3; count += 1) emit("model.updated", {});
  for (const directory of scanned) emit("skill.updated", {}, { directory });
}, 50).unref();

const STORE = join(sandbox, "opencode2-sessions.json");
const sessions = existsSync(STORE) ? JSON.parse(readFileSync(STORE, "utf8")) : {};
const save = () => writeFileSync(STORE, JSON.stringify(sessions));
const NO_TOKENS = { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } };
/** A message of a session's history. */
const keep = (session, message) => {
  (session.history ??= []).push({ time: { created: Date.now() }, ...message });
  save();
};
/** Cuts the history where a revert is staged. A prompt does it too, as OpenCode does. */
const commit = (session) => {
  if (!session.revert) return;
  const from = (session.history ?? []).findIndex((it) => it.id === session.revert.messageID);
  if (from >= 0) session.history = session.history.slice(0, from);
  delete session.revert;
  save();
};
/** Takes a message out of the inbox: the model read it, or it was taken back. */
const leave = (session, id) => {
  session.inbox = (session.inbox ?? []).filter((it) => it.id !== id);
  save();
};
const agent = (id, name) => ({
  id,
  name,
  request: { settings: {}, headers: {}, body: {} },
  mode: "primary",
  hidden: false,
  permissions: [{ action: "*", resource: "*", effect: "allow" }],
});

/** The turns that wait to be steered, by the session. */
const steered = new Map();
/** Waiting turns: by the session for a Stop, by the request for an answer. */
const held = new Map();
const waiting = new Map();
const asked = (id) => new Promise((resolve) => waiting.set(id, resolve));
/** The permissions that were asked for while nobody listened. */
const unheard = new Map();
// Ids stay apart across restarts.
const COUNTED = join(sandbox, "opencode2-messages");
let messages = existsSync(COUNTED) ? Number(readFileSync(COUNTED, "utf8")) : 0;
let sequence = 0;

/** An event of a session, as OpenCode keeps it. */
function tell(sessionID, type, data, version = 1) {
  sequence += 1;
  const durable = type.endsWith(".delta") ? {} : { durable: { aggregateID: sessionID, seq: sequence, version } };
  events += 1;
  const event = { id: `evt_parity${String(events).padStart(4, "0")}`, created: Date.now(), type, data: { sessionID, ...data }, ...durable };
  for (const listener of listeners) listener.write(`data: ${JSON.stringify(event)}\n\n`);
}

const WAKE = join(sandbox, "opencode2.wake");
/** What runs on after its turn, by the word that ends it. */
const beside = new Map();
const ends = (word) => new Promise((resolve) => beside.set(word, resolve));

const DEAF = join(sandbox, "opencode2.deaf");
/** Whether this read of the scripts is one to fail. */
function deaf() {
  const left = existsSync(DEAF) ? Number(readFileSync(DEAF, "utf8")) : 0;
  if (left > 0) writeFileSync(DEAF, String(left - 1));
  return left > 0;
}

const JOBS = join(sandbox, "opencode2-jobs.json");
/** The shells and scripts that run, by their ids. */
const jobs = existsSync(JOBS) ? JSON.parse(readFileSync(JOBS, "utf8")) : {};
const keepJobs = () => writeFileSync(JOBS, JSON.stringify(jobs));
/** The sessions that work beside the turns, each with how to stop it. */
const working = new Map();

const shellInfo = (id) => {
  const { command, sessionID, status, exit, started } = jobs[id];
  return {
    id,
    status,
    command,
    cwd: sessions[sessionID].location.directory,
    shell: "/bin/bash",
    file: `/tmp/${id}.out`,
    ...(exit === undefined ? {} : { exit }),
    metadata: { sessionID },
    time: { started },
  };
};
/** A shell of `sessionID` ends when it is told to, and its report comes. */
function follow(id) {
  const job = jobs[id];
  if (job.kind === "codemode") {
    ends("script").then(async () => {
      if (jobs[id] === undefined) return;
      delete jobs[id];
      keepJobs();
      const metadata = { source: "codemode", jobID: id, state: "completed" };
      await reported(job.sessionID, { text: "The script is done.", metadata }, "The script has ended.");
    });
    return;
  }
  const write = () =>
    ends("output").then(() => {
      if (jobs[id] === undefined) return;
      job.output += "more of it\n";
      keepJobs();
      write();
    });
  write();
  ends("shell").then(async () => {
    if (jobs[id] === undefined) return;
    // In a gap without a word: whether it is read once more before the gap ends is chance.
    const output = back === undefined ? `${job.output}the end\n` : job.output;
    Object.assign(job, { output, status: "exited", exit: 0 });
    keepJobs();
    emit("shell.exited", { id, exit: 0, status: "exited" });
    // Apart: whether anyone still listens for the turn that left it is chance, and on a busy machine for longer.
    await delay(2000);
    // A report in the gap would be lost.
    await heard;
    delete jobs[id];
    keepJobs();
    const metadata = { source: "shell", shellID: id, state: "completed" };
    await reported(
      job.sessionID,
      { text: `<shell id="${id}" state="completed">\nthe end\n</shell>`, description: job.command, metadata },
      "The shell has ended.",
    );
  });
}
for (const id of Object.keys(jobs)) follow(id);
setInterval(() => {
  if (!existsSync(WAKE)) return;
  const word = readFileSync(WAKE, "utf8").trim();
  // Read while it is written.
  if (word === "") return;
  rmSync(WAKE);
  if (word === "other") return void prompted();
  if (word.startsWith("drop ")) {
    const rest = word === "drop rest";
    // What the reports of the rest wake is over before anybody listens.
    drop(rest ? 5000 : 1000);
    delay(300).then(() => {
      for (const ended of rest ? ["subagent", "script"] : ["shell"]) {
        beside.get(ended)?.();
        beside.delete(ended);
      }
    });
    return;
  }
  beside.get(word)?.();
  beside.delete(word);
}, 20).unref();

/** Something waits in the inbox: a report of work beside the turns, or a prompt. */
function enqueue(sessionID, type, payload) {
  messages += 1;
  writeFileSync(COUNTED, String(messages));
  const id = `msg_parity_${type}${messages}`;
  tell(sessionID, "session.inbox.enqueued", { inboxID: id, item: { type, payload, delivery: "steer" } });
  keep(sessions[sessionID], { id, type, text: payload.text });
  return id;
}

/** The sessions whose turn waits for a report, each with who reads it. */
const readers = new Map();
/** A report reaches the turn that waits for it, or the model starts for it. */
async function reported(sessionID, payload, reply) {
  const id = enqueue(sessionID, "synthetic", payload);
  // Apart, so that a server's own writes keep one order: the row of what is over, and the run that is asked for.
  await delay(1000);
  const reader = readers.get(sessionID);
  if (reader) reader(id);
  else await turn(sessionID, id, "REPLY", reply);
}

/** Another client writes to the first session. */
async function prompted() {
  const [sessionID] = Object.keys(sessions);
  const id = enqueue(sessionID, "user", { text: "Said elsewhere.", files: [] });
  await turn(sessionID, id, "REPLY", "Answered elsewhere.");
}

async function turn(sessionID, inboxID, words, reply, reached) {
  const session = sessions[sessionID];
  messages += 1;
  writeFileSync(COUNTED, String(messages));
  const assistantMessageID = `msg_parity${String(messages).padStart(4, "0")}`;
  const step = (type, data, version) => tell(sessionID, type, { assistantMessageID, ...data }, version);
  const text = async (parts, ordinal = 0) => {
    step("session.text.started", { ordinal });
    for (const delta of parts) {
      await delay(30);
      step("session.text.delta", { ordinal, delta });
    }
    await delay(30);
    step("session.text.ended", { ordinal, text: parts.join("") });
    keep(session, { id: assistantMessageID, type: "assistant", agent: session.agent ?? "build", model: session.model, content: [{ type: "text", text: parts.join("") }] });
  };
  const end = async (outcome = "succeeded") => {
    step("session.step.ended", {
      finish: "stop",
      cost: 0,
      tokens: { input: 1200, output: 34, reasoning: 5, cache: { read: 100, write: 0 } },
    });
    await delay(20);
    tell(sessionID, `session.execution.${outcome}`, {});
  };
  await delay(30);
  leave(session, inboxID);
  // One that nobody asked for can be stopped from its start.
  const woken = /_(synthetic|user)\d/.test(inboxID);
  const stopped = woken && new Promise((resolve) => held.set(sessionID, () => resolve(true)));
  // The execution that nobody asked for begins before it reads what it is for.
  if (reply !== undefined) tell(sessionID, "session.execution.started", {});
  tell(sessionID, "session.inbox.delivered", { inboxID });
  if (reply === undefined) tell(sessionID, "session.execution.started", {});
  step("session.step.started", { agent: session.agent ?? "build", model: session.model, started: Date.now() });
  await delay(30);
  if (words.includes("FAIL")) {
    tell(sessionID, "session.execution.failed", { error: { type: "unknown", message: "The scripted model failed." } });
    return;
  }
  // As a used-up Console budget: 429, unlike an empty balance.
  if (words.includes("QUOTA")) {
    const error = { type: "provider.quota", status: 429, message: "The scripted budget is used up." };
    tell(sessionID, "session.execution.failed", { error });
    return;
  }
  if (words.includes("HOLD")) {
    step("session.text.started", { ordinal: 0 });
    step("session.text.delta", { ordinal: 0, delta: "Holding until interrupted." });
    await new Promise((resolve) => held.set(sessionID, resolve));
    tell(sessionID, "session.execution.interrupted", { reason: "user" });
    return;
  }
  if (words.includes("WAIT")) {
    const next = new Promise((resolve) => steered.set(sessionID, resolve));
    await text(["Waiting for more."]);
    const more = await next;
    steered.delete(sessionID);
    // LATE: the execution ends before the model has read it, so another one does.
    if (words.includes("LATE")) {
      await end();
      await delay(100);
      await turn(sessionID, more.id, "PARITY more");
      return;
    }
    await delay(30);
    leave(session, more.id);
    tell(sessionID, "session.inbox.delivered", { inboxID: more.id });
    await delay(30);
    await text([`You said: ${more.text}`], 1);
    await end();
    return;
  }
  if (words.includes("DROP")) {
    const content = [{ type: "text", text: "Before the gap." }];
    const message = { id: assistantMessageID, type: "assistant", agent: session.agent ?? "build", model: session.model, content, time: { created: Date.now() } };
    keep(session, message);
    const say = (ordinal, words) => {
      step("session.text.started", { ordinal });
      step("session.text.delta", { ordinal, delta: words });
      step("session.text.ended", { ordinal, text: words });
    };
    say(0, content[0].text);
    held.set(sessionID, () => {});
    // Apart, so that what was said is stored before the gap.
    await delay(1000);
    drop(1000);
    await delay(100);
    say(1, "Sent while down.");
    const at = Date.now();
    const state = { status: "completed", input: { command: "echo gap" }, content: [{ type: "text", text: "gap\n" }], metadata: { exit: 0 } };
    // Named so that it comes last also when a server reads all of it within a millisecond.
    const id = `tool_parity${messages}`;
    const time = { created: at, ran: at, completed: at };
    content.push({ type: "text", text: "Sent while down." }, { type: "tool", id, name: "shell", executed: false, state, time });
    save();
    if (words.includes("FINISHED")) {
      message.time.streamed = at;
      held.delete(sessionID);
      keep(session, { id: `msg_parity_idle${messages}`, type: "idle", outcome: "succeeded" });
      await end();
      return;
    }
    if (words.includes("ASK")) {
      const request = { id: `per_parity${messages}`, sessionID, action: "shell", resources: ["echo gap"], save: ["echo *"] };
      unheard.set(request.id, request);
      await asked(request.id);
      unheard.delete(request.id);
    }
    await heard;
    held.delete(sessionID);
    say(2, "After the gap.");
    content.push({ type: "text", text: "After the gap." });
    save();
    await delay(30);
    await end();
    return;
  }
  if (words.includes("ASK")) {
    const id = `frm_parity${messages}`;
    const option = (value) => ({ value, label: value, description: `The ${value.toLowerCase()} one` });
    tell(sessionID, "form.created", {
      form: {
        id,
        sessionID,
        title: "Questions",
        metadata: { kind: "question" },
        fields: [{ key: "q0", title: "Color", description: "Which color?", type: "string", options: [option("Red"), option("Blue")], custom: true }],
      },
    });
    const answer = await asked(id);
    await text([`You chose ${answer?.q0 ?? "nothing"}.`]);
    await end();
    return;
  }
  if (words.includes("RUN")) {
    const id = `call_parity${messages}`;
    const input = { command: "echo parity" };
    step("session.tool.input.started", { id, name: "shell" });
    step("session.tool.input.ended", { id, text: JSON.stringify(input) });
    // Apart, so that what is published of each does not depend on the load.
    await delay(100);
    step("session.tool.called", { id, input, executed: false });
    await delay(100);
    let decision = "once";
    if (session.permissions?.some((rule) => rule.action === "shell" && rule.effect === "ask")) {
      const request = `per_parity${messages}`;
      tell(sessionID, "permission.asked", {
        id: request,
        action: "shell",
        resources: [input.command],
        save: ["echo *"],
        source: { type: "tool", messageID: assistantMessageID, id },
      });
      decision = await asked(request);
    }
    await delay(30);
    if (decision === "reject") {
      step("session.tool.failed", { id, error: { type: "permission.rejected", message: "Permission rejected." }, executed: false }, 2);
    } else {
      step("session.tool.success", { id, content: [{ type: "text", text: "parity\n" }], metadata: { exit: 0 }, executed: false }, 2);
    }
    await text([decision === "reject" ? "I did not run it." : "Ran it."]);
    await end();
    return;
  }
  if (words === "REPLY") {
    // A model takes its time: the run that is asked for begins before it speaks.
    if (stopped) {
      const cut = await Promise.race([delay(2500), stopped]);
      held.delete(sessionID);
      if (cut) {
        tell(sessionID, "session.execution.interrupted", { reason: "user" });
        return;
      }
    }
    await text([reply]);
    if (reached) goal(sessionID, reached);
    await end();
    return;
  }
  const called = async (name, input) => {
    const id = `call_parity${messages}`;
    step("session.tool.input.started", { id, name });
    step("session.tool.input.ended", { id, text: JSON.stringify(input) });
    // Apart: a server writes two changes of a row that come at once as one or two, and a busy one takes longer.
    await delay(400);
    step("session.tool.called", { id, input, executed: false });
    // What it runs must not overtake the call.
    await delay(400);
    return (metadata, words) =>
      step("session.tool.success", { id, content: [{ type: "text", text: words }], metadata, executed: false }, 2);
  };
  if (words.includes("BACKGROUND")) {
    // A busy server may still store the start of the run, and what comes
    // meanwhile it writes together.
    await delay(1500);
    if (words.includes("SHELL")) {
      const input = { command: "watch parity", description: "Watches", background: true };
      const launched = await called("shell", input);
      const id = `sh_parity${messages}`;
      jobs[id] = { kind: "shell", sessionID, command: input.command, status: "running", started: Date.now(), output: "watching\n" };
      keepJobs();
      emit("shell.created", { info: shellInfo(id) });
      await delay(50);
      launched({ shellID: id }, "The command runs in the background.");
      follow(id);
      if (words.includes("MARK")) {
        // Apart, so that a server's own writes keep one order.
        await delay(300);
        const needsUserAction = words.includes("PERSON");
        await script([["t3_background_wait", { taskIds: [id], ...(needsUserAction ? { needsUserAction } : {}) }]]);
      }
    } else if (words.includes("SCRIPT")) {
      const launched = await called("execute", { code: "work()" });
      const jobID = `cm_parity${messages}`;
      jobs[jobID] = { kind: "codemode", sessionID, status: "running" };
      keepJobs();
      launched({ jobID }, "The script runs in the background.");
      follow(jobID);
    } else {
      const description = "Look around";
      const launched = await called("subagent", { description, prompt: "Look around the project.", agent: "general", background: true });
      const childID = `ses_parity_child${messages}`;
      const over = work(sessionID, childID, words.includes("PERMIT"), words.includes("KEPT"));
      await delay(150);
      launched({ sessionID: childID, status: "running" }, "The subagent works in the background.");
      over.then((state) => {
        const said = state === "completed" ? "A project with a README." : "Cancelled";
        const report = `<subagent sessionID="${childID}" state="${state}" description="${description}">\n${said}\n</subagent>`;
        const metadata = { source: "subagent", childID, agent: "General", state };
        return reported(sessionID, { text: report, description, metadata }, "The subagent has reported.");
      });
    }
    await text(["It works on."]);
    if (words.includes("READ")) {
      const report = await new Promise((resolve) => readers.set(sessionID, resolve));
      readers.delete(sessionID);
      tell(sessionID, "session.inbox.delivered", { inboxID: report });
      await delay(30);
      await text(["It is done."], 1);
    }
    await end();
    return;
  }
  if (words.includes("SCRIPT")) {
    const id = `call_parity${messages}`;
    const input = { code: "show()" };
    step("session.tool.input.started", { id, name: "execute" });
    step("session.tool.input.ended", { id, text: JSON.stringify(input) });
    step("session.tool.called", { id, input, executed: false });
    // The script's own calls must not overtake the call that runs it.
    await delay(150);
    const toolCalls = await script([
      ["send_to_user", { message: "Said from a script." }],
      ["html_render", { title: "Parity page", html: "<p>Shown from a script.</p>", height: 120 }],
    ]);
    step("session.tool.success", { id, content: [{ type: "text", text: "done" }], metadata: { toolCalls }, executed: false }, 2);
    await text(["Shown."]);
    await end();
    return;
  }
  if (words.includes("DELEGATE")) {
    const id = `call_parity${messages}`;
    const input = { description: "Look around", prompt: "Look around the project.", agent: "general" };
    step("session.tool.input.started", { id, name: "subagent" });
    step("session.tool.input.ended", { id, text: JSON.stringify(input) });
    step("session.tool.called", { id, input, executed: false });
    const childID = await delegate(sessionID, (metadata) => step("session.tool.progress", { id, metadata }));
    const report = `<subagent sessionID="${childID}">\nA project with a README.\n</subagent>`;
    step("session.tool.success", { id, content: [{ type: "text", text: report }], metadata: { sessionID: childID, status: "completed" }, executed: false }, 2);
    await text(["Delegated."]);
    await end();
    return;
  }
  step("session.reasoning.started", { ordinal: 0 });
  step("session.reasoning.delta", { ordinal: 0, delta: "Thinking about it." });
  step("session.reasoning.ended", { ordinal: 0, text: "Thinking about it." });
  await text(["Hello ", "from OpenCode 2."]);
  await end();
}

/** The goal of a session changes, and OpenCode says so. */
function goal(sessionID, value) {
  sessions[sessionID].goal = value;
  save();
  emit("rpc.opencode.goal.changed", { sessionID, goal: value }, sessions[sessionID].location);
}

/** Works at a goal in two executions. The first ends before it is reached. */
async function pursue(sessionID, id, objective) {
  const session = sessions[sessionID];
  goal(sessionID, { objective, status: "active", rounds: 0 });
  // Apart, so that a server's own writes keep one order.
  await delay(150);
  if (objective.includes("QUIETLY")) {
    // It is asked for when the execution has ended.
    setTimeout(() => {
      session.goal = { ...session.goal, status: "paused" };
      save();
    }, 60);
    return turn(sessionID, id, "REPLY", "Worked at it.");
  }
  await turn(sessionID, id, "REPLY", "Worked at it.");
  await delay(400);
  await turn(sessionID, id, "REPLY", "Finished it.", { objective, status: "complete", rounds: 1, reason: "It is written." });
}

/** A subagent of `parent`: a session of its own, which asks before it lists. */
async function delegate(parent, progress) {
  const session = sessions[parent];
  const childID = `ses_parity_child${messages}`;
  const about = { title: "Look around (@general subagent)", agent: "general", model: session.model, location: session.location };
  sessions[childID] = { id: childID, parentID: parent, ...about };
  save();
  tell(childID, "session.created", { projectID: "global", parentID: parent, slug: "child", version: VERSION, ...about });
  // Apart, so that a server's own writes keep one order.
  await delay(150);
  progress({ sessionID: childID });
  await delay(150);
  const assistantMessageID = `msg_parity_child${messages}`;
  const say = (type, data, version) => tell(childID, type, { assistantMessageID, ...data }, version);
  tell(childID, "session.execution.started", {});
  say("session.step.started", { agent: "general", model: session.model, started: Date.now() });
  const id = `call_parity_child${messages}`;
  const input = { command: "ls" };
  say("session.tool.input.started", { id, name: "shell" });
  say("session.tool.input.ended", { id, text: JSON.stringify(input) });
  say("session.tool.called", { id, input, executed: false });
  await delay(150);
  const request = `per_parity_child${messages}`;
  tell(childID, "permission.asked", {
    id: request,
    action: "shell",
    resources: [input.command],
    save: ["ls *"],
    source: { type: "tool", messageID: assistantMessageID, id },
  });
  await asked(request);
  await delay(30);
  say("session.tool.success", { id, content: [{ type: "text", text: "README.md\n" }], metadata: { exit: 0 }, executed: false }, 2);
  // It has T3's own tools of the thread that called it.
  const shows = `call_parity_shows${messages}`;
  const code = { code: "show()" };
  say("session.tool.input.started", { id: shows, name: "execute" });
  say("session.tool.input.ended", { id: shows, text: JSON.stringify(code) });
  say("session.tool.called", { id: shows, input: code, executed: false });
  await delay(150);
  const toolCalls = await script([
    ["send_to_user", { message: "Said by a subagent." }],
    ["html_render", { title: "A subagent's page", html: "<p>Shown by a subagent.</p>", height: 120 }],
  ]);
  say("session.tool.success", { id: shows, content: [{ type: "text", text: "done" }], metadata: { toolCalls }, executed: false }, 2);
  say("session.text.started", { ordinal: 0 });
  say("session.text.delta", { ordinal: 0, delta: "A project with a README." });
  say("session.text.ended", { ordinal: 0, text: "A project with a README." });
  say("session.step.ended", { finish: "stop", cost: 0, tokens: { input: 300, output: 8, reasoning: 0, cache: { read: 0, write: 0 } } });
  await delay(20);
  tell(childID, "session.execution.succeeded", {});
  await delay(30);
  return childID;
}

/** A subagent of `parent` that works beside its turns until it is told to end. */
async function work(parent, childID, asks, kept) {
  const { model, location } = sessions[parent];
  const about = { title: "Look around (@general subagent)", agent: "general", model, location };
  sessions[childID] = { id: childID, parentID: parent, ...about };
  save();
  tell(childID, "session.created", { projectID: "global", parentID: parent, slug: "child", version: VERSION, ...about });
  const assistantMessageID = `msg_parity_child${messages}`;
  const say = (type, data, version) => tell(childID, type, { assistantMessageID, ...data }, version);
  const stopped = new Promise((resolve) => working.set(childID, () => resolve("stopped")));
  const over = Promise.race([ends("subagent"), stopped]);
  // When the scenario says so, after the turn that called it: a server writes the two threads side by side.
  await Promise.race([ends("begin"), stopped]);
  if (kept) {
    const inboxID = enqueue(childID, "user", { text: "Look around the project.", files: [] });
    await delay(100);
    tell(childID, "session.execution.started", {});
    tell(childID, "session.inbox.delivered", { inboxID });
  } else {
    tell(childID, "session.execution.started", {});
  }
  say("session.step.started", { agent: "general", model, started: Date.now() });
  if ((await over) === "stopped") {
    working.delete(childID);
    tell(childID, "session.execution.interrupted", { reason: "user" });
    await delay(30);
    return "cancelled";
  }
  if (asks) {
    const id = `call_parity_child${messages}`;
    const input = { command: "ls" };
    say("session.tool.input.started", { id, name: "shell" });
    say("session.tool.input.ended", { id, text: JSON.stringify(input) });
    say("session.tool.called", { id, input, executed: false });
    await delay(150);
    const request = `per_parity_child${messages}`;
    const source = { type: "tool", messageID: assistantMessageID, id };
    tell(childID, "permission.asked", { id: request, action: "shell", resources: [input.command], save: ["ls *"], source });
    await asked(request);
    await delay(30);
    say("session.tool.success", { id, content: [{ type: "text", text: "README.md\n" }], metadata: { exit: 0 }, executed: false }, 2);
  }
  working.delete(childID);
  say("session.text.started", { ordinal: 0 });
  say("session.text.delta", { ordinal: 0, delta: "A project with a README." });
  say("session.text.ended", { ordinal: 0, text: "A project with a README." });
  say("session.step.ended", { finish: "stop", cost: 0, tokens: { input: 300, output: 8, reasoning: 0, cache: { read: 0, write: 0 } } });
  if (kept) {
    const content = [{ type: "text", text: "A project with a README." }];
    const now = Date.now();
    keep(sessions[childID], { id: assistantMessageID, type: "assistant", agent: "general", model, content, time: { created: now, streamed: now } });
    keep(sessions[childID], { id: `msg_parity_idle_${childID}`, type: "idle", outcome: "succeeded" });
  }
  await delay(20);
  tell(childID, "session.execution.succeeded", {});
  await delay(30);
  return "completed";
}

/** T3's own server, as added for a folder: its name and how to reach it. */
let tools;

/** One request to it; the answer is JSON or the last event of a stream. */
async function mcp(of, body) {
  const headers = { "content-type": "application/json", accept: "application/json, text/event-stream", ...tools.headers };
  if (of) Object.assign(headers, { "mcp-session-id": of, "mcp-protocol-version": "2025-06-18" });
  const response = await fetch(tools.url, { method: "POST", headers, body: JSON.stringify({ jsonrpc: "2.0", ...body }) });
  const whole = await response.text();
  const sent = whole.split("\n").filter((line) => line.startsWith("data:")).map((line) => line.slice(5));
  const text = sent.at(-1) ?? whole;
  return { session: response.headers.get("mcp-session-id"), answer: text.trim() ? JSON.parse(text) : {} };
}

/** Calls the tools as a script does, and says of each what OpenCode says. */
async function script(calls) {
  if (tools === undefined) return [];
  const hello = { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "opencode", version: VERSION } };
  const { session } = await mcp(undefined, { id: 0, method: "initialize", params: hello });
  await mcp(session, { method: "notifications/initialized" });
  const made = [];
  for (const [index, [name, input]] of calls.entries()) {
    const { answer } = await mcp(session, { id: index + 1, method: "tools/call", params: { name, arguments: input } });
    const failed = !answer.result || answer.result.isError === true;
    log({ tool: name, failed });
    made.push({ tool: `${tools.name}.${name}`, status: failed ? "error" : "completed", input });
  }
  return made;
}

/** One page of a history. A cursor keeps the order of the page it came from. */
function page(history, query) {
  const cursor = /^(next|previous)-(asc|desc)-(.*)$/.exec(query.get("cursor") ?? "");
  const [, way, ordered, from] = cursor ?? [];
  const order = ordered ?? query.get("order") ?? "desc";
  const limit = Number(query.get("limit") ?? 50);
  const type = query.get("type");
  const all = history.filter((it) => !type || it.type === type);
  if (order === "desc") all.reverse();
  const at = all.findIndex((it) => it.id === from);
  const start = way === "next" ? at + 1 : way === "previous" ? Math.max(0, at - limit) : 0;
  const data = all.slice(start, way === "previous" ? at : start + limit);
  const to = {};
  if (data.length > 0) to.previous = `previous-${order}-${data[0].id}`;
  if (data.length > 0 && data.at(-1) !== all.at(-1)) to.next = `next-${order}-${data.at(-1).id}`;
  return { data, cursor: to };
}

const refused = (status, _tag) => ({ refused: status, body: { _tag, message: _tag } });

/** What changes or reads a session; `undefined` for anything else. */
function sessionRoute(method, path, body, query) {
  if (method === "POST" && path === "/api/session") {
    const id = `ses_parity${Object.keys(sessions).length + 1}`;
    const now = Date.now();
    sessions[id] = {
      id,
      projectID: "global",
      model: body.model,
      permissions: body.permissions,
      cost: 0,
      tokens: NO_TOKENS,
      time: { created: now, updated: now },
      location: body.location,
    };
    save();
    return { data: sessions[id] };
  }
  if (method === "GET" && path === "/api/session/active") {
    returned();
    return { data: Object.fromEntries([...held.keys(), ...working.keys()].map((id) => [id, { type: "running" }])) };
  }
  if (method === "POST" && path === "/api/rpc/opencode.goal/get") {
    const session = sessions[body.input?.sessionID];
    const answer = { location: {}, output: session?.goal ?? null };
    // Several are asked for at once: the answers keep one order.
    return session?.parentID ? delay(150).then(() => answer) : answer;
  }
  const added = /^\/api\/experimental\/mcp\/([^/]+)$/.exec(path);
  if (added) {
    // A body without its `config` is refused, as OpenCode refuses it.
    if (method === "PUT" && !body.config) return undefined;
    // The user's own servers begin `t3u-`; only T3's is called.
    const name = decodeURIComponent(added[1]);
    if (method === "PUT" && /^(t3-code|talia)-/.test(name)) tools = { name, url: body.config.url, headers: body.config.headers };
    return null;
  }
  const instructions = /^\/api\/experimental\/session\/[^/]+\/instructions\/entries\/[^/]+$/.exec(path);
  if (instructions && method === "PUT") return null;
  const [, sessionID, rest = ""] = /^\/api\/session\/([^/]+)(\/.*)?$/.exec(path) ?? [];
  const session = sessions[sessionID];
  if (session === undefined) return undefined;
  if (method === "GET" && rest === "") return { data: session };
  if (method === "PATCH" && rest === "") {
    Object.assign(session, body);
    save();
    return null;
  }
  if (method === "GET" && rest === "/permission") return { data: [...unheard.values()].filter((it) => it.sessionID === sessionID) };
  if (method === "GET" && rest === "/form") return { data: [] };
  // OpenCode runs an execution to clear a revert.
  if (method === "DELETE" && rest === "/revert") {
    delete session.revert;
    save();
    delay(30).then(async () => {
      tell(sessionID, "session.execution.started", {});
      await delay(30);
      tell(sessionID, "session.execution.succeeded", {});
    });
    return null;
  }
  const history = session.history ?? [];
  if (method === "GET" && rest === "/message") return page(history, query);
  const one = /^\/message\/([^/]+)$/.exec(rest);
  if (method === "GET" && one) {
    const message = history.find((it) => it.id === decodeURIComponent(one[1]));
    return message === undefined ? refused(404, "MessageNotFoundError") : { data: message };
  }
  if (method === "POST" && rest === "/revert/stage") {
    if (!history.some((it) => it.id === body.messageID)) return refused(404, "MessageNotFoundError");
    session.revert = { messageID: body.messageID };
    save();
    return { data: session.revert };
  }
  if (method === "POST" && rest === "/revert/commit") {
    commit(session);
    return null;
  }
  if (method === "POST" && rest === "/fork") {
    const id = `ses_parity${Object.keys(sessions).length + 1}`;
    const now = Date.now();
    const before = history.findIndex((it) => it.id === body.before);
    const { history: _, revert: _staged, ...copied } = session;
    const info = { ...copied, id, time: { created: now, updated: now } };
    sessions[id] = { ...info, history: before < 0 ? history : history.slice(0, before) };
    save();
    return { data: info };
  }
  // A command of its own: its prompt is OpenCode's to name, and its reply
  // waits for the whole execution.
  if (method === "POST" && rest === "/command") {
    messages += 1;
    const words = `/${body.name} ${body.text ?? ""}`;
    const id = `msg_parity_command${messages}`;
    commit(session);
    if (body.name === "goal" && /^(pause|clear)$/.test(body.text)) {
      goal(sessionID, body.text === "clear" ? null : { ...session.goal, status: "paused" });
      // The turn ends with the answer: the event must not come after it.
      return delay(150).then(() => null);
    }
    keep(session, { id, type: "user", text: words });
    if (body.name === "goal") return pursue(sessionID, id, body.text).then(() => null);
    return turn(sessionID, id, words).then(() => null);
  }
  if (method === "POST" && rest === "/move") {
    session.location = { ...session.location, directory: body.directory };
    save();
    return null;
  }
  if (method === "POST" && (rest === "/model" || rest === "/agent")) {
    Object.assign(session, body);
    save();
    return null;
  }
  const admitted = (type, payload) => ({
    data: { id: body.id ?? "msg_parity_admitted", sessionID, time: { created: Date.now() }, type, payload, delivery: "steer" },
  });
  // A message into a turn that waits for it.
  const steer = steered.get(sessionID);
  if (method === "POST" && rest === "/prompt" && steer) {
    keep(session, { id: body.id, type: "user", text: body.text });
    const item = { id: body.id, sessionID, time: { created: Date.now() }, type: "user", payload: { text: body.text }, delivery: "steer" };
    (session.inbox ??= []).push(item);
    save();
    delay(30).then(() => steer(body));
    return { data: item };
  }
  if (method === "GET" && rest === "/inbox") return { data: session.inbox ?? [] };
  if (method === "DELETE" && rest.startsWith("/inbox/")) {
    leave(session, decodeURIComponent(rest.slice("/inbox/".length)));
    return null;
  }
  if (method === "POST" && rest === "/prompt") {
    commit(session);
    keep(session, { id: body.id, type: "user", text: body.text });
    turn(sessionID, body.id, body.text);
    return admitted("user", { text: body.text });
  }
  if (method === "POST" && rest === "/compact") {
    delay(50).then(async () => {
      tell(sessionID, "session.execution.started", {});
      tell(sessionID, "session.compaction.started", { reason: "manual", recent: "" });
      // Upstream drops the running compaction when its end arrives before it is
      // stored (ProviderCommitBatch.ts `coalesce`); a busy machine takes more than 50 ms.
      await delay(500);
      tell(sessionID, "session.compaction.ended", { reason: "manual", text: "What was said, in short.", recent: "" });
      await delay(20);
      tell(sessionID, "session.execution.succeeded", {});
    });
    return admitted("compaction", {});
  }
  if (method === "POST" && rest === "/interrupt") {
    const stop = held.get(sessionID) ?? working.get(sessionID);
    held.delete(sessionID);
    if (stop) delay(30).then(stop);
    return { interrupted: stop !== undefined };
  }
  const permission = /^\/permission\/([^/]+)\/reply$/.exec(rest);
  if (method === "POST" && permission) {
    waiting.get(permission[1])?.(body.decision);
    return null;
  }
  const form = /^\/form\/([^/]+)(\/reply)?$/.exec(rest);
  if (form && (method === "DELETE" || form[2])) {
    waiting.get(form[1])?.(body?.answer);
    return null;
  }
  return undefined;
}

/** What the shells and scripts beside the turns are asked; `undefined` for anything else. */
function jobRoute(method, path, query, directory) {
  const located = (data) => ({ location: { directory }, data });
  if (method === "GET" && path === "/api/experimental/job") {
    const [kind, of] = [query.get("kind"), query.get("sessionID")];
    if (kind === "codemode" && deaf()) return refused(503, "ServiceUnavailableError");
    const mine = Object.entries(jobs).filter(([, job]) => job.kind === kind && job.sessionID === of);
    return {
      data: mine.map(([id, { sessionID, status, command }]) =>
        kind === "shell" ? { kind, shellID: id, sessionID, command, status: status === "exited" ? "completed" : status } : { kind, id, sessionID, status },
      ),
    };
  }
  const cancelled = /^\/api\/experimental\/job\/([^/]+)\/cancel$/.exec(path);
  if (method === "POST" && cancelled) {
    delete jobs[cancelled[1]];
    keepJobs();
    return null;
  }
  const [, id, rest = ""] = /^\/api\/shell\/([^/]+)(\/output)?$/.exec(path) ?? [];
  if (id === undefined) return undefined;
  if (method === "DELETE") {
    if (jobs[id]) delay(30).then(() => emit("shell.deleted", { id }));
    delete jobs[id];
    keepJobs();
    return null;
  }
  if (jobs[id] === undefined) return refused(404, "ShellNotFoundError");
  if (rest === "") return located(shellInfo(id));
  const { output } = jobs[id];
  const from = Number(query.get("cursor") ?? 0);
  const data = output.slice(from, from + Number(query.get("limit") ?? 65_536));
  return located({ output: data, cursor: from + data.length, size: output.length, truncated: false });
}

function route(method, path, directory) {
  const located = (data) => ({ location: { directory }, data });
  if (method !== "GET") return undefined;
  if (path === "/api/agent") return located([agent("build", "Build"), agent("plan", "Plan")]);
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
  request.on("end", async () => {
    const expected = `Basic ${Buffer.from(`opencode:${password}`).toString("base64")}`;
    if (password !== "" && request.headers.authorization !== expected) {
      response.writeHead(401).end();
      return;
    }
    if (textRoute(request.method, url.pathname, Buffer.concat(chunks).toString("utf8"), response, listeners)) {
      log({ method: request.method, path: url.pathname, body: chunks.length ? JSON.parse(Buffer.concat(chunks)) : undefined });
      return;
    }
    // Only talia asks for these, so that is not told.
    if (request.method === "GET" && url.pathname === "/api/permission/saved") {
      response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ data: [] }));
      return;
    }
    const directory = url.searchParams.get("location[directory]") ?? process.cwd();
    const text = Buffer.concat(chunks).toString("utf8");
    // A client may send what it leaves unset as null.
    const body = text ? JSON.parse(text, (_, value) => value ?? undefined) : undefined;
    const query = Object.fromEntries([...url.searchParams].filter(([key]) => key !== "location[directory]"));
    log({ method: request.method, path: url.pathname, directory: url.searchParams.get("location[directory]"), ...(Object.keys(query).length > 0 ? { query } : {}), ...(body === undefined ? {} : { body }) });
    if (request.method === "GET" && url.pathname === "/api/event") {
      if (Date.now() < silent) {
        response.writeHead(503, { "content-type": "application/json" }).end(JSON.stringify({ _tag: "ServiceUnavailableError", message: "It rests." }));
        return;
      }
      response.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
      response.write(`data: ${JSON.stringify({ id: "evt_parity0000", type: "server.connected", data: {} })}\n\n`);
      listeners.add(response);
      response.on("close", () => listeners.delete(response));
      return;
    }
    if (request.method === "POST" && url.pathname === "/api/experimental/persistent-pty/handoff") {
      const handoff = { directory: sandbox, instanceID: "parity", ticket: "parity-ticket", expiresAt: 4102444800000 };
      response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ handoff }));
      return;
    }
    let answer = await sessionRoute(request.method, url.pathname, body ?? {}, url.searchParams);
    if (answer === undefined) answer = jobRoute(request.method, url.pathname, url.searchParams, directory);
    if (answer === undefined) answer = route(request.method, url.pathname, directory);
    if (answer?.refused) {
      response.writeHead(answer.refused, { "content-type": "application/json" }).end(JSON.stringify(answer.body));
    } else if (answer === null) {
      response.writeHead(204).end();
    } else if (answer === undefined) {
      response.writeHead(404, { "content-type": "application/json" }).end(JSON.stringify({ _tag: "NotFoundError", message: `no ${url.pathname}` }));
    } else {
      response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(answer));
    }
  });
});
server.listen(port, hostname, () => {
  if (service) {
    const state = process.env.XDG_STATE_HOME ?? join(homedir(), ".local", "state");
    mkdirSync(join(state, "opencode"), { recursive: true });
    const registration = { url: `http://${hostname}:${port}`, pid: process.pid, version: VERSION, password };
    writeFileSync(join(state, "opencode", "service.json"), JSON.stringify(registration));
  }
  console.log(`opencode server listening on http://${hostname}:${port}`);
});
// Silence longer than the client's patience would read as a stuck stream.
setInterval(() => emit("server.connected", {}), 10_000).unref();
process.on("SIGTERM", () => process.exit(0));
