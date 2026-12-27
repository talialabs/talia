// A scripted `codex`: enough of `codex app-server` that a server built for the
// real one runs turns against it. What it does is chosen by words in the prompt:
//
//   PARITY RUN      a comment, a command with output, a final answer
//   PARITY ITEMS    reasoning, a file change, a web search, a list of steps, an MCP call
//   PARITY PLAN     a proposed plan
//   PARITY APP      a tool of an MCP server that has an app; `APPS` for three such
//                   calls, `APP LATE` for one read only once the scenario creates
//                   `$PARITY_CODEX_LOG.go`, `APP HOLD` for one never read, in a
//                   turn that goes on until it is interrupted
//   PARITY HOLD     a comment, a command that goes on, then nothing until it is interrupted
//   PARITY LEAVE    a command that goes on after the turn, until the scenario
//                   creates `$PARITY_CODEX_LOG.go`
//   PARITY STEER    waits for a steer and answers with it
//   PARITY ASK      asks whether a command may run, and says what the answer was
//   PARITY QUESTION asks the user a question, and says what the answer was
//   PARITY FORM     an MCP server asks something, and it says what the answer was
//   PARITY TOOL     asks whether a tool of the server's own MCP server may run
//   PARITY LATER    a message with questions, and goes on without the answers
//   PARITY SPAWN    a subagent runs a command and answers, and so does the turn
//   PARITY NEST     a subagent whose own subagent asks whether a command may run
//   PARITY OUTLIVE  a subagent that is done only after its turn
//   PARITY AGAIN    says something to the latest subagent of the thread
//   PARITY CREW     a subagent that goes on, as the turn does, until it is interrupted
//   PARITY FAIL     the turn fails
//   PARITY RECALL   names every "the password is X" its conversation has
//   anything else   one final answer
//
// A goal (`thread/goal/set`) that is active goes on in turns of its own:
//
//   PARITY GOAL n     n turns, and then it is complete
//   PARITY GOAL HOLD  one turn, and one that goes on until it is interrupted
//   PARITY GOAL REST  one turn, and then nothing, though it is active
//
// `PARITY WAIT` in any of them holds the turn back until the scenario creates
// `$PARITY_CODEX_LOG.go`.
//
// A login (`account/login/start`) waits until the scenario writes how it went to
// `$PARITY_CODEX_LOG.login`: `ok`, or what went wrong. No device code is given
// while `.parity-no-device-code` is in HOME, and no key that starts with `bad`
// is taken. The account is kept in `auth.json`; without one of these it is the
// API key that every scenario begins with.
//
// What it answers to a method (`config/read`, `account/rateLimits/read`, …) can
// be given in `parity-answers.json` in CODEX_HOME, by method.
//
// `codex exec` writes a short text that fits the schema it is given.
//
// Threads are kept in CODEX_HOME with their turns, so that they can be resumed,
// by one process at a time (`thread-writer-locks`), copied (`thread/fork`) and
// cut off (`thread/revert`). One with `"legacy": true` in the file has the old
// history, which cannot be cut off. Each request the
// server makes is written to PARITY_CODEX_LOG.
import { randomUUID } from "node:crypto";
import { appendFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";

const VERSION = process.env.FAKE_CODEX_VERSION ?? "0.177.0";
const args = process.argv.slice(2);
if (args.includes("--version")) {
  console.log(`codex-cli ${VERSION}`);
  process.exit(0);
}
if (args.at(-1) === "--json" && args.includes("mcp")) {
  console.log(JSON.stringify([{ name: "notes", enabled: true }, { name: "a.b", enabled: true }, { name: "off", enabled: false }]));
  process.exit(0);
}
if (args[0] === "exec") {
  const after = (flag) => args[args.indexOf(flag) + 1];
  const prompt = readFileSync(0, "utf8");
  const { properties } = JSON.parse(readFileSync(after("--output-schema"), "utf8"));
  const shown = args.map((arg, at) => (args[at - 1]?.startsWith("--output-") ? "<file>" : arg));
  const entry = { exec: shown, prompt, cwd: process.cwd(), schema: Object.keys(properties) };
  if (process.env.PARITY_CODEX_LOG) appendFileSync(process.env.PARITY_CODEX_LOG, `${JSON.stringify(entry)}\n`);
  if (prompt.includes("PARITY NOTEXT")) {
    console.error("no text today");
    process.exit(1);
  }
  const texts = { title: "A title by Codex", branch: "a-branch-by-codex", subject: "A subject by Codex", body: "A body by Codex" };
  const answer = Object.fromEntries(Object.keys(properties).map((key) => [key, texts[key] ?? false]));
  writeFileSync(after("--output-last-message"), JSON.stringify(answer));
  process.exit(0);
}
if (!args.includes("app-server")) {
  console.error(`the scripted codex has no command ${args.join(" ")}`);
  process.exit(2);
}

const LOG = process.env.PARITY_CODEX_LOG;
const home = process.env.CODEX_HOME || join(homedir(), ".codex");
const store = join(home, "parity-threads.json");
const log = (entry) => LOG && appendFileSync(LOG, `${JSON.stringify({ pid: process.pid, ...entry })}\n`);
log({ args, home, databases: process.env.CODEX_SQLITE_HOME ?? null });

const send = (message) => process.stdout.write(`${JSON.stringify(message)}\n`);
const notify = (method, params) => send({ method, params, emittedAtMs: Date.now() });
const seconds = () => Math.floor(Date.now() / 1000);

const readThreads = () => (existsSync(store) ? JSON.parse(readFileSync(store, "utf8")) : {});
function writeThread(id, thread) {
  mkdirSync(home, { recursive: true });
  writeFileSync(store, JSON.stringify({ ...readThreads(), [id]: thread }));
}

let serverRequests = 0;
const awaited = new Map();
function ask(method, params) {
  const id = `ask-${++serverRequests}`;
  send({ id, method, params });
  return new Promise((resolve) => awaited.set(id, resolve));
}

/** Turns that run, by thread. */
const running = new Map();

function threadRecord({ id, cwd, createdAt, legacy, forkedFromId = null }) {
  return {
    id,
    environments: [{ environmentId: "local", cwd, runtimeWorkspaceRoots: [cwd] }],
    extra: null,
    sessionId: id,
    forkedFromId,
    parentThreadId: null,
    preview: "",
    ephemeral: false,
    section: null,
    sectionEnteredAt: null,
    projectId: null,
    historyMode: legacy ? "legacy" : "paginated",
    modelProvider: "openai",
    model: "gpt-parity",
    reasoningEffort: null,
    createdAt,
    updatedAt: createdAt,
    recencyAt: createdAt,
    status: { type: holds.has(id) ? "idle" : "notLoaded" },
    path: join(home, "sessions", `rollout-${id}.jsonl`),
    cwd,
    cliVersion: VERSION,
    originator: "T3 Code",
    source: "vscode",
    canAcceptDirectInput: true,
    threadSource: null,
    agentNickname: null,
    agentRole: null,
    gitInfo: null,
    name: null,
    daybreakEnabled: null,
    turns: [],
  };
}

/** The server's own MCP server, as the thread was given it: `t3-code` by upstream, `talia` by talia. */
let ownServer = "t3-code";

function loaded(thread, params) {
  if (params.config?.["mcp_servers.talia"]) ownServer = "talia";
  return {
    thread: threadRecord(thread),
    model: params.model ?? "gpt-parity",
    modelProvider: "openai",
    serviceTier: null,
    disabledPluginIds: [],
    cwd: thread.cwd,
    runtimeWorkspaceRoots: [thread.cwd],
    instructionSources: [],
    approvalPolicy: "on-request",
    approvalsReviewer: "user",
    sandbox: {
      type: "workspaceWrite",
      writableRoots: [],
      networkAccess: false,
      excludeTmpdirEnvVar: false,
      excludeSlashTmp: false,
    },
    activePermissionProfile: { id: ":workspace", extends: null },
    reasoningEffort: null,
    multiAgentMode: "explicitRequestOnly",
  };
}

const effort = (reasoningEffort) => ({ reasoningEffort, description: `${reasoningEffort} effort` });
const MODELS = [
  {
    id: "gpt-parity",
    model: "gpt-parity",
    displayName: "GPT Parity",
    description: "The scripted model",
    hidden: false,
    isDefault: true,
    defaultReasoningEffort: "medium",
    supportedReasoningEfforts: [effort("low"), effort("medium"), effort("high")],
    inputModalities: ["text", "image"],
    serviceTiers: [{ id: "priority", name: "Fast", description: "1.5x speed" }],
  },
  {
    id: "gpt-parity-mini",
    model: "gpt-parity-mini",
    displayName: "GPT Parity Mini",
    description: "The small scripted model",
    hidden: false,
    isDefault: false,
    defaultReasoningEffort: "low",
    supportedReasoningEfforts: [effort("low")],
    // The one that hears; `gpt-parity` does not.
    inputModalities: ["text", "audio"],
  },
];

class Interrupted extends Error {}

/** The server orders what is shown by time, and then by random ids. */
const apart = () => delay(5);

function saveGoal(threadId, change) {
  const thread = readThreads()[threadId];
  const goal = change && { threadId, tokenBudget: null, tokensUsed: 0, timeUsedSeconds: 0, createdAt: 1, updatedAt: 1, steps: 0, ...thread.goal, ...change };
  writeThread(threadId, { ...thread, goal });
  return goal;
}
const shownGoal = (goal) => {
  if (!goal) return null;
  const { steps: _, ...shown } = goal;
  return shown;
};
const tellGoal = (threadId, turnId = null) => {
  const goal = shownGoal(readThreads()[threadId].goal);
  if (goal) notify("thread/goal/updated", { threadId, turnId, goal });
  else notify("thread/goal/cleared", { threadId });
};
const isAtWork = (goal) => goal?.status === "active" && !(goal.steps > 0 && goal.objective.includes("PARITY GOAL REST"));

/** The next turn of an active goal, which nobody asked for. */
function goOn(threadId) {
  if (running.has(threadId) || !isAtWork(readThreads()[threadId]?.goal)) return;
  start({ threadId, input: [], goes: true });
}

/** Codex tells whole seconds, which would come before or after what is shown beside
 * them by chance. So subagents begin an hour before everything else. Not days before: a thread
 * that was quiet for days is settled on its own, at a moment that differs from run to run. */
const LONG_AGO = Math.floor(Date.now() / 1000) - 3600;

/** How many more turns of a thread the model is overloaded for. */
const overloads = new Map();

/** Who waits for the server to have read a thread. */
const reads = new Map();

function start(params) {
  const turn = new Turn(params.threadId, params);
  running.set(params.threadId, turn);
  setImmediate(() =>
    turn.play().catch((error) => {
      if (!(error instanceof Interrupted)) throw error;
      left.set(turn.threadId, turn.processes);
      turn.end("interrupted");
    }),
  );
  return turn;
}

class Turn {
  constructor(threadId, params) {
    this.threadId = threadId;
    this.id = randomUUID();
    this.params = params;
    this.startedAt = seconds();
    this.answers = [];
    this.steers = [];
    this.processes = new Map();
    this.stopped = new Promise((_, reject) => (this.stop = () => reject(new Interrupted())));
    this.stopped.catch(() => {});
    this.steered = new Promise((resolve) => (this.steer = resolve));
  }

  record(status, more = {}) {
    return {
      id: this.id,
      items: [],
      itemsView: "notLoaded",
      status,
      error: null,
      startedAt: this.startedAt,
      completedAt: null,
      durationMs: null,
      ...more,
    };
  }

  notify(method, params) {
    notify(method, { threadId: this.threadId, turnId: this.id, ...params });
  }

  started(item) {
    this.notify("item/started", { item, startedAtMs: Date.now() });
  }

  completed(item) {
    this.notify("item/completed", { item, completedAtMs: Date.now() });
  }

  whole(item) {
    this.started(item);
    this.completed(item);
  }

  user(input, clientId = null) {
    const content = input.map((it) => (it.type === "text" ? { ...it, text_elements: [] } : it));
    this.whole({ type: "userMessage", id: randomUUID(), clientId, content });
  }

  /**
   * Upstream leaves out the first of two states of an item when the second comes
   * while its writer is still busy (`ProviderCommitBatch.ts`, `coalesce`), and then
   * stores one event less. So the end waits until the start is stored.
   */
  async told(text) {
    const item = { type: "userMessage", id: randomUUID(), clientId: null, content: [{ type: "text", text, text_elements: [] }] };
    this.started(item);
    await delay(60);
    this.completed(item);
  }

  say(text, phase) {
    const item = { type: "agentMessage", id: randomUUID(), text: "", phase, memoryCitation: null, delivery: null, questions: null };
    this.started(item);
    for (const delta of text.split(/(?<= )/u)) this.notify("item/agentMessage/delta", { itemId: item.id, delta });
    const done = { ...item, text };
    this.completed(done);
    if (phase === "final_answer") this.answers.push(done);
  }

  command(command) {
    const item = {
      type: "commandExecution",
      id: randomUUID(),
      pluginId: null,
      scriptPath: null,
      command: `/bin/bash -lc '${command}'`,
      cwd: this.params.cwd ?? process.cwd(),
      processId: String(40_000 + ++serverRequests),
      source: "unifiedExecStartup",
      status: "inProgress",
      commandActions: [{ type: "unknown", command }],
      aggregatedOutput: null,
      exitCode: null,
      durationMs: null,
    };
    this.started(item);
    this.processes.set(item.processId, item);
    return item;
  }

  /** Asks whether a command may run, and runs it. */
  async asks(command) {
    const item = this.command(command);
    await apart();
    const answer = await Promise.race([
      ask("item/commandExecution/requestApproval", {
        threadId: this.threadId,
        turnId: this.id,
        itemId: item.id,
        startedAtMs: Date.now(),
        reason: "It writes a file.",
        command,
        cwd: item.cwd,
        commandActions: item.commandActions,
      }),
      this.stopped,
    ]);
    this.ran(item, "", String(answer.decision).startsWith("accept") ? 0 : 1);
    return answer;
  }

  /** Starts a subagent's turn: `does` is what it does, the end is its answer. */
  child(threadId, does) {
    const turn = new Turn(threadId, { ...this.params, input: [] });
    turn.startedAt = LONG_AGO + 60 * (1 + (readThreads()[threadId].turns ?? []).length);
    running.set(threadId, turn);
    turn.begun = new Promise((done) => (turn.begins = done));
    turn.done = (async () => {
      // The server first asks what one runs on that it does not know.
      await Promise.race([new Promise((done) => reads.set(threadId, done)), delay(1000)]);
      await delay(60);
      notify("thread/status/changed", { threadId, status: { type: "active", activeFlags: [] } });
      notify("turn/started", { threadId, turn: turn.record("inProgress") });
      turn.begins();
      const error = await does(turn);
      turn.usage();
      if (error) turn.fail(error);
      else turn.end("completed");
    })().catch((error) => {
      if (!(error instanceof Interrupted)) throw error;
      left.set(threadId, turn.processes);
      turn.end("interrupted");
    });
    return turn;
  }

  /** Its id is the same in every run: the server makes a digest of it. */
  newChild() {
    const count = Object.values(readThreads()).filter((thread) => thread.agent).length;
    const id = `01a0d600-0000-7000-8000-${String(count).padStart(12, "0")}`;
    writeThread(id, { id, agent: true, cwd: this.params.cwd ?? process.cwd(), createdAt: LONG_AGO + count });
    writeThread(this.threadId, { ...readThreads()[this.threadId], child: id });
    return id;
  }

  /** One of older models: `does` is as for {@link child}. */
  spawns(prompt, does) {
    const id = this.newChild();
    const asked = { prompt, model: "", reasoningEffort: "low" };
    const states = { [id]: { status: "pendingInit", message: null } };
    this.collab("spawnAgent", asked, { model: "gpt-parity-mini", receiverThreadIds: [id], agentsStates: states })();
    return this.goesOn(id, prompt, does);
  }

  /** A turn of a subagent of older models. */
  goesOn(id, prompt, does) {
    return this.child(id, async (child) => {
      child.user([{ type: "text", text: prompt }]);
      await apart();
      return does(child);
    });
  }

  /** A call about subagents that are there: what it says of each. */
  async agents(tool, states, until) {
    const receiverThreadIds = Object.keys(states);
    const over = this.collab(tool, { receiverThreadIds }, { agentsStates: states });
    await until;
    over();
    await apart();
  }

  /** A subagent as newer models start one. */
  agent(name, does) {
    const agentThreadId = this.newChild();
    const activity = (id, kind) => this.whole({ type: "subAgentActivity", id, kind, agentThreadId, agentPath: `/root/${name}` });
    activity(`call-${randomUUID()}`, "started");
    const turn = this.child(agentThreadId, does);
    turn.over = turn.done.then(() => activity(`subagent-completed-${turn.id}`, "completed"));
    return turn;
  }

  /** A tool call about subagents, as older models make them. */
  collab(tool, before, after) {
    const call = {
      type: "collabAgentToolCall",
      id: `call-${randomUUID()}`,
      tool,
      status: "inProgress",
      senderThreadId: this.threadId,
      receiverThreadIds: [],
      prompt: null,
      model: null,
      reasoningEffort: null,
      agentsStates: {},
      ...before,
    };
    this.started(call);
    return () => this.completed({ ...call, status: "completed", ...after });
  }

  ran(item, output, exitCode = 0) {
    this.processes.delete(item.processId);
    this.completed({
      ...item,
      status: exitCode === 0 ? "completed" : "failed",
      aggregatedOutput: output,
      exitCode,
      durationMs: 5,
    });
  }

  async play() {
    const { input } = this.params;
    notify("thread/status/changed", { threadId: this.threadId, status: { type: "active", activeFlags: [] } });
    notify("turn/started", { threadId: this.threadId, turn: this.record("inProgress") });
    if (input.length > 0) this.user(input, this.params.clientUserMessageId ?? null);
    const text = input.find((it) => it.type === "text")?.text ?? "";
    const does = (word) => text.includes(`PARITY ${word}`);
    const overloaded = input.length === 0 ? overloads.get(this.threadId) : Number(/PARITY OVERLOAD (\d+)/u.exec(text)?.[1]);
    overloads.delete(this.threadId);
    if (does("WAIT")) while (!existsSync(`${LOG}.go`)) await delay(20);
    if (overloaded > 0) {
      overloads.set(this.threadId, overloaded - 1);
      if (input.length > 0) this.say("I begin.", "commentary");
      await apart();
      this.fail({ message: "Selected model is at capacity. Please try a different model.", codexErrorInfo: "serverOverloaded", additionalDetails: null });
      return;
    }
    if (this.params.goes || does("GOAL") || (input.length === 0 && readThreads()[this.threadId].goal)) {
      await this.goal();
    } else if (overloaded === 0) {
      this.say("There is room again.", "final_answer");
    } else if (does("PAIR")) {
      const one = this.spawns("Look one up.", async (child) => child.say("One.", "final_answer"));
      await one.done;
      await apart();
      const two = this.spawns("Look two up.", async (child) => {
        await apart();
        child.say("Two.", "final_answer");
      });
      const completed = (message) => ({ status: "completed", message });
      await this.agents("wait", { [one.threadId]: completed("One."), [two.threadId]: completed("Two.") }, two.done);
      this.say("One and two.", "final_answer");
    } else if (does("WRECK")) {
      const turn = this.spawns("Break.", async () => ({ message: "The subagent broke.", codexErrorInfo: "other", additionalDetails: null }));
      await this.agents("wait", { [turn.threadId]: { status: "errored", message: "The subagent broke." } }, turn.done);
      this.say("It broke.", "final_answer");
    } else if (does("CLOSE")) {
      const turn = this.spawns("Say yes.", async (child) => child.say("Yes.", "final_answer"));
      await this.agents("wait", { [turn.threadId]: { status: "completed", message: "Yes." } }, turn.done);
      await this.agents("closeAgent", { [turn.threadId]: { status: "shutdown", message: null } });
      this.say("It is closed.", "final_answer");
    } else if (does("REOPEN")) {
      const id = readThreads()[this.threadId].child;
      await this.agents("resumeAgent", { [id]: { status: "pendingInit", message: null } });
      const turn = this.goesOn(id, "Say no.", async (child) => child.say("No.", "final_answer"));
      await this.agents("sendInput", { [id]: { status: "running", message: null } });
      await this.agents("wait", { [id]: { status: "completed", message: "No." } }, turn.done);
      this.say("It was open again.", "final_answer");
    } else if (does("RUN")) {
      this.say("I'll print a line.", "commentary");
      const item = this.command("printf parity");
      this.notify("item/commandExecution/outputDelta", { itemId: item.id, delta: "parity" });
      this.ran(item, "parity");
      this.say("The command printed parity.", "final_answer");
    } else if (does("APP")) {
      await this.apps(does);
    } else if (does("ITEMS")) {
      this.items();
    } else if (does("PLAN")) {
      const id = `${this.id}-plan`;
      const plan = "1. Read the code.\n2. Change it.\n";
      this.started({ type: "plan", id, text: "" });
      this.notify("item/plan/delta", { itemId: id, delta: plan });
      this.completed({ type: "plan", id, text: plan });
    } else if (does("LEAVE")) {
      this.say("I'll leave a build running.", "commentary");
      await apart();
      const item = this.command("make all");
      left.set(this.threadId, this.processes);
      await apart();
      this.say("The build goes on in the background.", "final_answer");
      (async () => {
        while (!existsSync(`${LOG}.go`)) await delay(20);
        this.ran(item, "built");
      })();
    } else if (does("HOLD")) {
      this.say("Holding until interrupted.", "commentary");
      await apart();
      this.command("sleep 600");
      await this.stopped;
    } else if (does("STEER")) {
      this.say("Waiting for more.", "commentary");
      const steer = await Promise.race([this.steered, this.stopped]);
      this.user(steer.input, steer.clientUserMessageId ?? null);
      this.say(`You added: ${steer.input.find((it) => it.type === "text")?.text ?? ""}`, "final_answer");
    } else if (does("ASK")) {
      const answer = await this.asks("touch asked");
      this.say(`The answer was ${answer.decision}.`, "final_answer");
    } else if (does("QUESTION")) {
      const answer = await Promise.race([
        ask("item/tool/requestUserInput", {
          threadId: this.threadId,
          turnId: this.id,
          itemId: randomUUID(),
          isBlocking: true,
          questions: [
            {
              id: "color",
              header: "Color",
              question: "Which color?",
              options: [
                { label: "Red", description: "Warm" },
                { label: "Blue", description: "Cold" },
              ],
            },
          ],
        }),
        this.stopped,
      ]);
      this.say(`You chose ${answer.answers.color?.answers.join(", ")}.`, "final_answer");
    } else if (does("FORM") || does("TOOL")) {
      const own = does("TOOL");
      const tool = ownServer === "talia" ? "thread_list" : "t3_thread_list";
      const answer = await Promise.race([
        ask("mcpServer/elicitation/request", {
          threadId: this.threadId,
          turnId: this.id,
          serverName: own ? ownServer : "notes",
          mode: "form",
          message: own ? `Allow the ${ownServer} MCP server to run tool "${tool}"?` : "May I keep a note?",
          _meta: own
            ? { codex_approval_kind: "mcp_tool_call", tool_name: tool, persist: ["session", "always"] }
            : { app_name: "Notes" },
          requestedSchema: {
            type: "object",
            properties: own
              ? {}
              : {
                  how: { type: "string", title: "How long", enum: ["once", "for_session"], enumNames: ["Once", "For this session"] },
                  folder: { type: "string", title: "Folder", default: "inbox" },
                },
            ...(own ? {} : { required: ["how"] }),
          },
        }),
        this.stopped,
      ]);
      this.say(`The answer was ${JSON.stringify(answer)}.`, "final_answer");
    } else if (does("LATER")) {
      const item = { type: "agentMessage", id: randomUUID(), text: "", phase: null, memoryCitation: null, delivery: "async", questions: null };
      const questions = [
        { title: "Which color?", options: ["Red", "Blue"] },
        { title: "Anything else?", options: null },
      ];
      this.started(item);
      this.completed({ ...item, text: "Which color?\nAnything else?", questions });
      this.say("I go on meanwhile.", "final_answer");
    } else if (does("SPAWN")) {
      const id = this.newChild();
      const prompt = "Look the word up.";
      this.collab(
        "spawnAgent",
        { prompt, model: "", reasoningEffort: "low" },
        {
          model: "gpt-parity-mini",
          receiverThreadIds: [id],
          agentsStates: { [id]: { status: "pendingInit", message: null } },
        },
      )();
      const turn = this.child(id, async (child) => {
        child.user([{ type: "text", text: prompt }]);
        await apart();
        const item = child.command("printf child");
        await apart();
        child.ran(item, "child");
        child.say("The word is child.", "final_answer");
      });
      const waited = this.collab(
        "wait",
        { receiverThreadIds: [id] },
        { agentsStates: { [id]: { status: "completed", message: "The word is child." } } },
      );
      await turn.done;
      waited();
      await apart();
      this.say("The subagent says child.", "final_answer");
    } else if (does("NEST")) {
      const first = this.agent("first", async (child) => {
        const second = child.agent("first/second", async (grandchild) => {
          await apart();
          const answer = await grandchild.asks("touch asked");
          await apart();
          grandchild.say(`I was told ${answer.decision}.`, "final_answer");
        });
        await Promise.race([second.over, child.stopped]);
        await apart();
        child.say("The second is done.", "final_answer");
      });
      await Promise.race([first.over, this.stopped]);
      await apart();
      this.say("Both are done.", "final_answer");
    } else if (does("OUTLIVE")) {
      const turn = this.agent("late", async (child) => {
        while (!existsSync(`${LOG}.go`)) await delay(20);
        child.say("Done at last.", "final_answer");
      });
      await turn.begun;
      await delay(60);
      this.say("A subagent goes on.", "final_answer");
    } else if (does("AGAIN")) {
      const agentThreadId = readThreads()[this.threadId].child;
      await apart();
      this.whole({ type: "subAgentActivity", id: `call-${randomUUID()}`, kind: "interacted", agentThreadId, agentPath: "/root/late" });
      const turn = this.child(agentThreadId, async (child) => {
        await child.told("Once more.");
        await apart();
        child.say("Done once more.", "final_answer");
      });
      await turn.done;
      await apart();
      this.say("It is done once more.", "final_answer");
    } else if (does("CREW")) {
      const turn = this.agent("crew", async (child) => {
        await apart();
        child.command("sleep 700");
        await child.stopped;
      });
      await turn.begun;
      await delay(60);
      this.command("sleep 600");
      await this.stopped;
    } else if (does("RECALL")) {
      const said = (readThreads()[this.threadId]?.turns ?? []).map((turn) => /password is (\w+)/u.exec(turn.prompt)?.[1]);
      this.say(`I recall ${said.filter(Boolean).join(" and ") || "nothing"}.`, "final_answer");
    } else if (does("FAIL")) {
      const error = { message: "The scripted model is out of order.", codexErrorInfo: "badRequest", additionalDetails: null };
      this.fail(error);
      return;
    } else {
      const words = /PARITY (\w[^,.]*)/u.exec(text)?.[1] ?? "nothing";
      this.say(`Parity says ${words}.`, "final_answer");
    }
    this.usage();
    this.end("completed");
  }

  /** A call of {@link APP_SERVER}'s tool that has an app. */
  app(ui, failed = false) {
    const call = {
      type: "mcpToolCall",
      id: randomUUID(),
      server: APP_SERVER,
      tool: "show",
      status: "inProgress",
      arguments: { name: "parity" },
      ...ui,
      result: null,
      error: null,
      durationMs: null,
    };
    this.started(call);
    this.completed({
      ...call,
      status: failed ? "failed" : "completed",
      result: { content: [{ type: "text", text: "The card, as it was called." }], structuredContent: null },
      durationMs: 3,
    });
  }

  async apps(does) {
    const at = (name) => ({ mcpAppUi: { resourceUri: `ui://walk/${name}`, preferredModelDisplayMode: "inline" } });
    if (does("APPS")) {
      this.app(at("card"));
      // Apart, so that the reads are asked in the order of the calls.
      await delay(50);
      this.app({ mcpAppResourceUri: "ui://walk/second" }, true);
      await delay(50);
      this.app({ appContext: { connectorId: "walk", resourceUri: "ui://walk/gone" } });
    } else if (does("APP LATE")) {
      this.app(at("late"));
    } else if (does("APP HOLD")) {
      this.app(at("never"));
      this.say("The card is on its way.", "commentary");
      await this.stopped;
    } else {
      this.app(at("card"));
    }
    // The reads are under way, and those that answer have answered, before the
    // turn ends: what is written beside them then comes in one order.
    await delay(1000);
    this.say("Shown.", "final_answer");
  }

  items() {
    const thought = randomUUID();
    this.started({ type: "reasoning", id: thought, summary: [], content: [] });
    this.notify("item/reasoning/summaryPartAdded", { itemId: thought, summaryIndex: 0 });
    this.notify("item/reasoning/summaryTextDelta", { itemId: thought, delta: "Thinking about parity", summaryIndex: 0 });
    this.completed({ type: "reasoning", id: thought, summary: ["Thinking about parity"], content: [] });
    this.notify("turn/plan/updated", {
      explanation: null,
      plan: [
        { step: "Look around", status: "completed" },
        { step: "Change a file", status: "inProgress" },
        { step: "Check it", status: "pending" },
      ],
    });
    const path = join(this.params.cwd ?? process.cwd(), "items.txt");
    writeFileSync(path, "one\ntwo\n");
    const change = {
      type: "fileChange",
      id: randomUUID(),
      changes: [{ path, kind: { type: "add" }, diff: "one\ntwo\n" }],
      status: "inProgress",
    };
    this.started(change);
    this.completed({ ...change, status: "completed" });
    const search = { type: "webSearch", id: randomUUID(), query: "", action: { type: "other" }, results: null };
    this.started(search);
    this.completed({
      ...search,
      query: "parity",
      action: { type: "search", query: "parity", queries: null },
      results: [
        {
          type: "text_result",
          domain: "example.com",
          ref_id: "turn0search0",
          snippet: "Being equal",
          title: "Parity",
          url: "https://example.com/parity",
        },
      ],
    });
    const call = {
      type: "mcpToolCall",
      id: randomUUID(),
      server: "notes",
      tool: "read_note",
      status: "inProgress",
      arguments: { name: "parity" },
      result: null,
      error: null,
      durationMs: null,
    };
    this.started(call);
    this.completed({
      ...call,
      status: "completed",
      result: { content: [{ type: "text", text: "The note says parity." }], structuredContent: null },
      durationMs: 3,
    });
    this.notify("turn/plan/updated", {
      explanation: null,
      plan: [
        { step: "Look around", status: "completed" },
        { step: "Change a file", status: "completed" },
        { step: "Check it", status: "completed" },
      ],
    });
    this.say("Everything is done.", "final_answer");
  }

  /** One step of the thread's goal, which the server makes active once this turn runs. */
  async goal() {
    const goalOf = () => readThreads()[this.threadId].goal;
    while (goalOf()?.status !== "active") await Promise.race([delay(5), this.stopped]);
    const steps = goalOf().steps + 1;
    // The server shows the goal once it has the answer that made it active.
    if (!this.params.goes) await delay(60);
    const wanted = Number(/PARITY GOAL (\d+)/u.exec(goalOf().objective)?.[1]);
    this.say(`Step ${steps}.`, "final_answer");
    if (steps > 1 && goalOf().objective.includes("PARITY GOAL HOLD")) await this.stopped;
    saveGoal(this.threadId, { steps, tokensUsed: steps * 100, ...(steps === wanted ? { status: "complete" } : {}) });
    tellGoal(this.threadId, this.id);
    await apart();
  }

  /** The turn Codex makes for `thread/compact/start`. */
  compact() {
    notify("thread/status/changed", { threadId: this.threadId, status: { type: "active", activeFlags: [] } });
    notify("turn/started", { threadId: this.threadId, turn: this.record("inProgress") });
    const item = { type: "contextCompaction", id: randomUUID() };
    this.started(item);
    this.usage(300);
    this.completed(item);
    this.end("completed");
  }

  usage(totalTokens = 1200) {
    const count = {
      totalTokens,
      inputTokens: 1000,
      cachedInputTokens: 400,
      cacheWriteInputTokens: 0,
      outputTokens: 200,
      reasoningOutputTokens: 50,
    };
    this.notify("thread/tokenUsage/updated", {
      tokenUsage: { total: count, last: count, modelContextWindow: 258_400 },
    });
  }

  fail(error) {
    this.notify("error", { error, willRetry: false });
    this.end("failed", { error });
  }

  end(status, more = {}) {
    running.delete(this.threadId);
    const thread = readThreads()[this.threadId];
    const prompt = this.params.input.find((it) => it.type === "text")?.text ?? "";
    const turn = { id: this.id, status, prompt, answers: this.answers.slice(-1), startedAt: this.startedAt, completedAt: seconds() };
    if (thread) writeThread(this.threadId, { ...thread, turns: [...(thread.turns ?? []), turn] });
    notify("thread/status/changed", { threadId: this.threadId, status: { type: "idle" } });
    notify("turn/completed", {
      threadId: this.threadId,
      turn: this.record(status, {
        items: this.answers.slice(-1),
        itemsView: "summary",
        completedAt: seconds(),
        durationMs: 10,
        ...more,
      }),
    });
    if (status === "completed") setImmediate(() => goOn(this.threadId));
  }
}

/** The server whose tool `show` has an app. */
const APP_SERVER = "app-walk";
const APP_TOOLS = {
  show: {
    name: "show",
    description: "Shows the card",
    inputSchema: { type: "object" },
    annotations: { readOnlyHint: true, title: "The card" },
    _meta: { ui: { resourceUri: "ui://walk/card" } },
  },
  refresh: { name: "refresh", inputSchema: { type: "object" }, annotations: { readOnlyHint: true } },
  write: { name: "write", inputSchema: { type: "object" } },
  model_only: { name: "model_only", inputSchema: { type: "object" }, _meta: { ui: { visibility: ["model"] } } },
};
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

/** What is asked of an MCP server through a thread, which has to be loaded. */
const loadedThread = (threadId) => {
  if (!holds.has(threadId)) refuse(`thread not found: ${threadId}`);
};

async function readResource({ threadId, server, uri }) {
  loadedThread(threadId);
  if (server !== APP_SERVER) refuse(`resource not found: ${uri}`, -32603);
  // Apps of one turn are read at once: these answers come in the order of the calls.
  if (uri === "ui://walk/second") await delay(200);
  if (uri === "ui://walk/gone") await delay(400);
  if (uri === "ui://walk/late") while (!existsSync(`${LOG}.go`)) await delay(20);
  if (uri === "ui://walk/never") await new Promise(() => {});
  if (uri === "ui://walk/gone") refuse(`resource not found: ${uri}`, -32603);
  return { contents: [{ uri, mimeType: "text/html;profile=mcp-app", text: APP_HTML }] };
}

const refuse = (message, code = -32600) => {
  throw Object.assign(new Error(message), { code });
};

/**
 * As the real one: a thread that is loaded here can be loaded nowhere else, in
 * whichever home that shares the locks.
 */
const holds = new Set();
const lockOf = (threadId) => join(home, "thread-writer-locks", `${threadId}.lock`);
function hold(threadId) {
  const path = lockOf(threadId);
  const writer = existsSync(path) ? Number(readFileSync(path, "utf8")) : process.pid;
  if (writer !== process.pid && existsSync(`/proc/${writer}`)) {
    refuse(`thread ${threadId} already has an active writer`);
  }
  mkdirSync(join(home, "thread-writer-locks"), { recursive: true });
  writeFileSync(path, `${process.pid}`);
  holds.add(threadId);
}
const release = (threadId) => rmSync(lockOf(threadId), { force: true });
process.on("exit", () => holds.forEach(release));

const threadOf = (threadId) => readThreads()[threadId] ?? refuse(`no rollout found for thread id ${threadId}`);
const turnRecord = ({ id, status, prompt, answers, startedAt, completedAt }) => ({
  id,
  items: [
    { type: "userMessage", id: `${id}-user`, clientId: null, content: [{ type: "text", text: prompt, text_elements: [] }] },
    ...answers,
  ],
  itemsView: "summary",
  status,
  error: null,
  startedAt,
  completedAt,
  durationMs: 10,
});

const authFile = join(home, "auth.json");
function readAccount() {
  try {
    const { parity } = JSON.parse(readFileSync(authFile, "utf8"));
    if (parity !== undefined) return parity;
  } catch {
    // None, or one that another scenario made up.
  }
  return { type: "apiKey" };
}
function saveAccount(account) {
  mkdirSync(home, { recursive: true });
  writeFileSync(authFile, JSON.stringify({ parity: account }), { mode: 0o600 });
}

/** Logins that wait for the person. */
const logins = new Set();
async function awaitLogin(loginId, email) {
  const said = `${LOG}.login`;
  logins.add(loginId);
  while (!existsSync(said)) {
    await delay(20);
    if (!logins.has(loginId)) return;
  }
  const outcome = readFileSync(said, "utf8");
  rmSync(said);
  logins.delete(loginId);
  if (outcome === "ok") saveAccount({ type: "chatgpt", email, planType: "pro" });
  notify("account/login/completed", { loginId, success: outcome === "ok", error: outcome === "ok" ? null : outcome });
}
const LOGINS = {
  chatgpt: () => {
    const loginId = randomUUID();
    awaitLogin(loginId, "browser@localhost");
    return { type: "chatgpt", loginId, authUrl: "https://auth.openai.com/oauth/authorize?state=parity" };
  },
  chatgptDeviceCode: () => {
    if (existsSync(join(homedir(), ".parity-no-device-code"))) {
      refuse("failed to request device code: device code login is not enabled for this Codex server.", -32603);
    }
    const loginId = randomUUID();
    awaitLogin(loginId, "device@localhost");
    return { type: "chatgptDeviceCode", loginId, verificationUrl: "https://auth.openai.com/codex/device", userCode: "PARI-TY12" };
  },
  apiKey: ({ apiKey }) => {
    if (apiKey.startsWith("bad")) refuse(`the key ${apiKey} is not valid`, -32603);
    saveAccount({ type: "apiKey" });
    return { type: "apiKey" };
  },
};

/** What the next reset of the account's limits comes to, if one is left. */
function nextReset() {
  const file = join(homedir(), ".parity-resets");
  if (!existsSync(file)) return undefined;
  const [next, ...left] = readFileSync(file, "utf8").split("\n").filter(Boolean);
  writeFileSync(file, left.join("\n"));
  return next;
}

/** Commands that go on after their turn, by thread. */
const left = new Map();

const METHODS = {
  "mcpServerStatus/list": ({ threadId, serverName }) => {
    if (serverName !== APP_SERVER) refuse("Method not found: mcpServerStatus/list", -32601);
    loadedThread(threadId);
    const status = { name: APP_SERVER, tools: APP_TOOLS, resources: [], resourceTemplates: [], authStatus: "unsupported" };
    return { data: [status], nextCursor: null };
  },
  "mcpServer/resource/read": readResource,
  "mcpServer/tool/call": ({ threadId, server, tool }) => {
    loadedThread(threadId);
    if (server !== APP_SERVER || !APP_TOOLS[tool]) refuse(`unknown tool: ${tool}`, -32603);
    return { content: [{ type: "text", text: `${tool} answered the app.` }] };
  },
  initialize: () => ({
    userAgent: `T3 Code/${VERSION} (Linux; x86_64) unknown (T3 Code)`,
    codexHome: home,
    platformFamily: "unix",
    platformOs: "linux",
  }),
  "account/read": () => ({ account: readAccount(), requiresOpenaiAuth: true }),
  "account/login/start": (params) => LOGINS[params.type](params),
  "account/login/cancel": ({ loginId }) => ({ status: logins.delete(loginId) ? "canceled" : "notFound" }),
  "account/logout": () => {
    saveAccount(null);
    return {};
  },
  "account/rateLimits/read": () => refuse("chatgpt authentication required to read rate limits"),
  // Outcomes to give, one each time: `.parity-resets` in HOME, or none is banked.
  "account/rateLimitResetCredit/consume": () => ({ outcome: nextReset() ?? "noCredit" }),
  "feedback/upload": ({ threadId, reason }) => {
    if (reason === "refuse") refuse("feedback is disabled by configuration");
    return { threadId };
  },
  "model/list": () => ({ data: MODELS, nextCursor: null }),
  "skills/list": ({ cwds }) => ({ data: (cwds ?? []).map((cwd) => ({ cwd, skills: [], errors: [] })) }),
  "config/read": () => ({ config: {}, origins: {} }),
  "configRequirements/read": () => ({ requirements: null }),
  "thread/start": (params) => {
    const thread = { id: randomUUID(), cwd: params.cwd ?? process.cwd(), createdAt: seconds() };
    writeThread(thread.id, thread);
    hold(thread.id);
    return loaded(thread, params);
  },
  "thread/resume": (params) => {
    const thread = readThreads()[params.threadId];
    if (!thread) refuse(`no rollout found for thread id ${params.threadId}`);
    hold(params.threadId);
    if (thread.goal) setImmediate(() => (tellGoal(params.threadId), goOn(params.threadId)));
    return { ...loaded(thread, params), initialTurnsPage: null };
  },
  "thread/read": ({ threadId, includeTurns }) => {
    const thread = threadOf(threadId);
    reads.get(threadId)?.();
    return { thread: { ...threadRecord(thread), turns: includeTurns ? (thread.turns ?? []).map(turnRecord) : [] } };
  },
  "thread/turns/list": ({ threadId, cursor, limit, sortDirection }) => {
    const turns = (threadOf(threadId).turns ?? []).map(turnRecord);
    if (sortDirection === "desc") turns.reverse();
    const from = Number(cursor ?? 0);
    // Smaller pages than asked for, as the real one may give.
    const to = from + Math.min(limit ?? 25, 2);
    return { data: turns.slice(from, to), nextCursor: to < turns.length ? String(to) : null, backwardsCursor: null };
  },
  "thread/revert": ({ threadId, beforeTurnId }) => {
    const thread = threadOf(threadId);
    if (!holds.has(threadId)) refuse(`thread not found: ${threadId}`);
    if (thread.legacy) refuse("thread/revert requires paginated history");
    if (running.has(threadId)) refuse("cannot revert while a turn is running");
    const at = (thread.turns ?? []).findIndex((turn) => turn.id === beforeTurnId);
    if (at < 0) refuse(`turn not found: ${beforeTurnId}`);
    const cut = { ...thread, turns: thread.turns.slice(0, at) };
    writeThread(threadId, cut);
    // As recorded: the thread is loaded anew under the same id.
    for (const type of ["notLoaded", "idle"]) notify("thread/status/changed", { threadId, status: { type } });
    setImmediate(() => notify("thread/reverted", { threadId }));
    return { thread: threadRecord(cut), turnsBackwardsCursor: null, itemsBackwardsCursor: null };
  },
  "thread/fork": (params) => {
    const source = threadOf(params.threadId);
    const turns = source.turns ?? [];
    const at = params.lastTurnId ? turns.findIndex((turn) => turn.id === params.lastTurnId) : turns.length - 1;
    if (params.lastTurnId && at < 0) refuse(`turn not found: ${params.lastTurnId}`);
    const copy = {
      ...source,
      id: randomUUID(),
      cwd: params.cwd ?? source.cwd,
      createdAt: seconds(),
      forkedFromId: source.id,
      turns: turns.slice(0, at + 1),
    };
    writeThread(copy.id, copy);
    hold(copy.id);
    return loaded(copy, params);
  },
  "thread/name/set": ({ threadId, name }) => {
    setImmediate(() => notify("thread/name/updated", { threadId, threadName: name }));
    return {};
  },
  "thread/goal/get": ({ threadId }) => ({ goal: shownGoal(threadOf(threadId).goal) }),
  "thread/goal/set": ({ threadId, ...change }) => {
    if (!change.objective && !threadOf(threadId).goal) refuse("no goal exists");
    const goal = saveGoal(threadId, change);
    if (change.status === "paused" && !running.has(threadId)) tellGoal(threadId);
    else setImmediate(() => (tellGoal(threadId), goOn(threadId)));
    return { goal: shownGoal(goal) };
  },
  "thread/goal/clear": ({ threadId }) => {
    const cleared = Boolean(threadOf(threadId).goal);
    saveGoal(threadId, null);
    // Before the answer: right behind it, either could be handled first, and the
    // thread is shown once or twice.
    if (cleared) tellGoal(threadId);
    return { cleared };
  },
  "thread/unsubscribe": ({ threadId }) => {
    if (!holds.delete(threadId)) return { status: "notLoaded" };
    release(threadId);
    setImmediate(() => notify("thread/closed", { threadId }));
    return { status: "unsubscribed" };
  },
  "thread/backgroundTerminals/list": ({ threadId }) => ({
    data: [...(left.get(threadId) ?? [])].map(([processId, item]) => ({
      processId,
      itemId: item.id,
      command: item.command,
      cwd: item.cwd,
      osPid: null,
      cpuPercent: null,
      rssKb: null,
    })),
    nextCursor: null,
  }),
  "thread/backgroundTerminals/terminate": ({ threadId, processId }) => {
    const processes = running.get(threadId)?.processes;
    const terminated = Boolean(processes?.delete(processId) || left.get(threadId)?.delete(processId));
    return { terminated };
  },
  "turn/start": (params) => {
    if (running.has(params.threadId)) refuse("a turn is already running");
    return { turn: start(params).record("inProgress") };
  },
  "thread/compact/start": ({ threadId }) => {
    if (running.has(threadId)) refuse("a turn is already running");
    const turn = new Turn(threadId, { threadId, input: [] });
    running.set(threadId, turn);
    setImmediate(() => turn.compact());
    return {};
  },
  "turn/steer": (params) => {
    const turn = running.get(params.threadId);
    if (turn?.id !== params.expectedTurnId) refuse("no active turn to steer");
    setImmediate(() => turn.steer(params));
    return { turnId: turn.id };
  },
  "turn/interrupt": ({ threadId, turnId }) => {
    const turn = running.get(threadId);
    if (turn?.id !== turnId) refuse("no active turn to interrupt");
    setImmediate(() => turn.stop());
    return {};
  },
};

const given = (method) => {
  const path = join(home, "parity-answers.json");
  return existsSync(path) ? JSON.parse(readFileSync(path, "utf8"))[method] : undefined;
};

createInterface({ input: process.stdin }).on("line", (line) => {
  const message = JSON.parse(line);
  if (message.method === undefined) {
    log({ answer: message.result ?? message.error });
    awaited.get(message.id)?.(message.result ?? {});
    awaited.delete(message.id);
    return;
  }
  log({ method: message.method, params: message.params ?? null });
  if (message.id === undefined) return;
  const method = METHODS[message.method];
  try {
    const answer = given(message.method);
    if (answer !== undefined) {
      if (answer.error) refuse(answer.error.message, answer.error.code);
      send({ id: message.id, result: answer });
      return;
    }
    if (!method) refuse(`Method not found: ${message.method}`, -32601);
    const failed = (error) => send({ id: message.id, error: { code: error.code ?? -32603, message: error.message } });
    const result = method(message.params ?? {});
    // One that waits answers when it is done.
    if (result instanceof Promise) result.then((done) => send({ id: message.id, result: done }), failed);
    else send({ id: message.id, result });
  } catch (error) {
    send({ id: message.id, error: { code: error.code ?? -32603, message: error.message } });
  }
});
process.stdin.on("end", () => process.exit(0));
