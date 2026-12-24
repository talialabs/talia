#!/usr/bin/env node
// A scripted `muse`: enough of `muse --version` and `muse serve` (the Muse
// Session Protocol, JSON-RPC 2.0, one message to a line) that a server built for
// the real one runs turns against it. What a turn does is chosen by words in the
// message:
//
//   PARITY RUN       reasoning, a command with its output, a final answer
//   PARITY ITEMS     an edit, a web search, a tool of an extension, a list of tasks
//   PARITY HOLD      a comment, a command that goes on, then nothing until Stop
//   PARITY STEER     waits for a second message and answers with it
//   PARITY ASK       asks whether a command may run, and says what the answer was
//   PARITY QUESTION  asks the user to pick, and says what was picked
//   PARITY FAIL      the model fails, after one try again
//   PARITY LIMIT     the quota is used up
//   PARITY CRASH     the process ends in the middle of an answer
//   PARITY RECALL    says what the user said before in this session
//   PARITY USAGE     reports what is left of the account's limits
//   a schema to fill answers with a title, as a text written for the server
//   anything else    one final answer
//
// `PARITY WAIT` in any of them holds the turn back until the scenario creates
// `$PARITY_SANDBOX/muse.go`. Sessions are files under HOME. Every start and
// request is written to `$PARITY_SANDBOX/muse.log`.
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";

const VERSION = "muse 1.4.4-R2";
const args = process.argv.slice(2);
const sandbox = process.env.PARITY_SANDBOX ?? homedir();
const LOG = join(sandbox, "muse.log");
const log = (entry) => appendFileSync(LOG, `${JSON.stringify({ pid: process.pid, ...entry })}\n`);

if (args[0] === "--version") {
  console.log(VERSION);
  process.exit(0);
}
if (args[0] !== "serve") {
  console.error(`the scripted muse has no command ${args.join(" ")}`);
  process.exit(2);
}
log({ start: args.slice(1), readOnly: args.includes("--no-session-log") });

const MODELS = {
  providerId: "meta",
  models: [
    {
      modelId: "muse-parity-1",
      displayLabel: "muse-parity-1",
      providerId: "meta",
      isDefault: true,
      variants: ["low", "medium", "high"],
      defaultReasoningEffort: "medium",
      reasoningEffortVariants: [{ tier: "high", description: "Thinks the longest" }],
    },
    { modelId: "muse-parity-2", displayLabel: "Muse Parity Mini", providerId: "meta", isDefault: false },
  ],
};

const sessions = join(homedir(), ".muse-parity");
const sessionFile = (id) => join(sessions, `${id.replaceAll(/[^A-Za-z0-9-]/g, "_")}.json`);
let session;
const save = () => {
  mkdirSync(sessions, { recursive: true });
  writeFileSync(sessionFile(session.sessionId), JSON.stringify(session));
};

const write = (frame) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...frame })}\n`);
const notify = (method, params) => write({ method, params: { sessionId: session.sessionId, ...params } });

let turn; // { id, cancelled, steer, answer }
let items = 0;
let asks = 0;

/** An item as it starts; `done` completes it. */
function item(kind, fields) {
  const record = {
    itemId: `item-${session.turns}-${++items}`,
    kind,
    revision: 1,
    status: "inProgress",
    turnId: turn.id,
    ...fields,
  };
  notify("item/started", { item: record });
  return {
    id: record.itemId,
    delta: (delta, field) => notify("item/delta", { itemId: record.itemId, delta, ...(field ? { field } : {}) }),
    done(more = {}) {
      const ended = { ...record, revision: 2, status: "completed", ...more };
      session.items.push(ended);
      save();
      notify("item/completed", { item: ended });
    },
  };
}

function answer(text) {
  const message = item("agentMessage", { text: "" });
  const half = Math.ceil(text.length / 2);
  message.delta(text.slice(0, half));
  message.delta(text.slice(half));
  message.done({ text });
}

// The servers send streamed text every 50 ms. The pause lets that always happen between
// the output and the end of the command, and not only on a slow machine.
async function command(text, output) {
  const call = item("toolCall", { tool: "shell", args: JSON.stringify({ command: text }) });
  call.delta(output, "output");
  await delay(120);
  call.done({ visibleOutput: output, exitCode: 0 });
}

const USAGE = {
  inputTokens: 1200,
  outputTokens: 80,
  cachedTokens: 300,
  reasoningTokens: 20,
  cacheReadTokens: 300,
};

function end(terminal, more = {}) {
  const ended = turn;
  turn = undefined;
  save();
  notify("turn/completed", { turnId: ended.id, terminal, ...more });
}

function finish() {
  notify("session/contextUsage", { usedTokens: 1500, windowTokens: 200_000 });
  notify("session/tokenUsage", { turnId: turn.id, promptTokens: 1500, usage: USAGE });
  end("completed", { usage: USAGE });
}

async function until(found) {
  const mine = turn;
  for (;;) {
    const value = found();
    if (value !== undefined) return value;
    if (turn !== mine) return undefined;
    await delay(10);
  }
}

async function run(prompt) {
  const mine = turn;
  notify("turn/started", { turnId: turn.id });
  item("userMessage", { text: prompt }).done({ text: prompt });
  if (prompt.includes("Return only a JSON object matching this schema")) {
    // Before the words below: the question quotes the thread.
    answer(JSON.stringify({ title: "A title by Muse" }));
    finish();
    return;
  }
  if (prompt.includes("PARITY WAIT")) {
    await until(() => (existsSync(join(sandbox, "muse.go")) ? true : undefined));
    if (turn !== mine) return;
  }
  if (prompt.includes("PARITY RUN")) {
    const thought = item("reasoning", { summary: [""] });
    thought.delta("Looking at the folder first.", "summary.0");
    thought.done({ summary: ["Looking at the folder first."] });
    await command("printf parity", "parity");
    if (turn !== mine) return;
    answer("The command printed parity.");
  } else if (prompt.includes("PARITY ITEMS")) {
    item("toolCall", {
      tool: "edit_file",
      args: JSON.stringify({ file_path: "notes.txt", old_string: "one", new_string: "two" }),
    }).done({ visibleOutput: "Edited." });
    item("toolCall", { tool: "web_search", args: JSON.stringify({ query: "parity" }) }).done({
      visibleOutput: JSON.stringify({
        results: [{ url: "https://example.com/parity", title: "Parity", snippet: "Both the same." }],
      }),
    });
    item("toolCall", { tool: "lookup", args: JSON.stringify({ key: "a" }) }).done({ visibleOutput: "b" });
    notify("session/todoListChanged", {
      items: [
        { text: "Look", status: "completed" },
        { text: "Change", status: "inProgress" },
        { text: "Say", status: "pending" },
      ],
    });
    answer("Three tools ran.");
  } else if (prompt.includes("PARITY HOLD")) {
    answer("Holding until interrupted.");
    item("toolCall", { tool: "shell", args: JSON.stringify({ command: "sleep 600" }) });
    return;
  } else if (prompt.includes("PARITY STEER")) {
    answer("Waiting for a second word.");
    const words = await until(() => mine.steer);
    if (words === undefined) return;
    answer(`You added: ${words}`);
  } else if (prompt.includes("PARITY ASK")) {
    const call = item("toolCall", { tool: "shell", args: JSON.stringify({ command: "touch asked.txt" }) });
    const approvalId = `approval-${session.turns}-${++asks}`;
    const approval = {
      approvalId,
      turnId: turn.id,
      itemId: call.id,
      toolName: "shell",
      currentRequirementId: { approvalId, sourceIndex: 0 },
      availableChoices: [
        { choiceId: "allow-once", label: "Allow once", decision: "approved", scope: "once" },
        { choiceId: "allow-session", label: "Allow for session", decision: "approvedForSession", scope: "session" },
        { choiceId: "stop", label: "Stop", decision: "abort", scope: "once" },
      ],
      subject: { kind: "command", command: "touch asked.txt" },
    };
    notify("approval/requested", approval);
    const choice = await until(() => mine.answer);
    if (choice === undefined) return;
    const chosen = approval.availableChoices.find((it) => it.choiceId === choice);
    notify("approval/resolved", { approvalId, decision: chosen.decision });
    const allowed = chosen.decision.startsWith("approved");
    call.done(allowed ? { visibleOutput: "", exitCode: 0 } : { status: "cancelled" });
    answer(allowed ? "The command was allowed." : "The command was not run.");
  } else if (prompt.includes("PARITY QUESTION")) {
    const userInputId = `question-${session.turns}-${++asks}`;
    notify("userInput/requested", {
      userInputId,
      turnId: turn.id,
      questions: [
        {
          id: "color",
          header: "Color",
          question: "Which color?",
          options: [{ label: "Blue", description: "Like the sky" }, { label: "Green" }],
          selection: { mode: "single" },
        },
      ],
    });
    const given = await until(() => mine.answer);
    if (given === undefined) return;
    notify("userInput/settled", { userInputId });
    answer(`You picked ${given[0]?.selectedLabel ?? given[0]?.freeText}.`);
  } else if (prompt.includes("PARITY FAIL")) {
    notify("turn/modelRetryScheduled", {
      turnId: turn.id,
      attempt: 1,
      nextAttempt: 2,
      maxAttempts: 2,
      httpStatus: 529,
      retryDelayMs: 10,
      sourceRange: { first: { id: `retry-${session.turns}` } },
    });
    // A server may join what it gets at once: the row is seen before the end.
    await delay(200);
    end("failed", { error: { message: "The model is overloaded." } });
    return;
  } else if (prompt.includes("PARITY LIMIT")) {
    end("failed", {
      error: { message: "429: quota exhausted, resets at 2099-01-02T03:04:05Z" },
    });
    return;
  } else if (prompt.includes("PARITY CRASH")) {
    const message = item("agentMessage", { text: "" });
    message.delta("Half an");
    await delay(200);
    process.stderr.write("the scripted muse crashed\n", () => process.exit(3));
    return;
  } else if (prompt.includes("PARITY USAGE")) {
    const at = Date.parse("2026-01-01T00:00:00Z");
    // The account's: no session is named.
    write({
      method: "usage/changed",
      params: {
        observedAtMs: at,
        tier: "parity-plan",
        window: { usedPercent: 42.5, windowDurationMins: 300, resetsAtMs: at + 3_600_000 },
        weekly: { usedPercent: 101, resetsAtMs: at + 86_400_000 },
      },
    });
    answer("The limits were told.");
  } else if (prompt.includes("PARITY RECALL")) {
    const said = session.items.filter((it) => it.kind === "userMessage").map((it) => it.text);
    answer(`Before this you said: ${said.slice(0, -1).join(" / ")}`);
  } else {
    answer(`Reply to: ${prompt}`);
  }
  finish();
}

class Refused extends Error {
  constructor(code, message, kind) {
    super(message);
    this.data = { code, message, data: { kind } };
  }
}

const HANDLERS = {
  initialize: () => ({
    schema: { version: 1, fingerprint: "parity" },
    grantedCapabilities: ["sessionMcp"],
    museHome: join(homedir(), ".muse"),
  }),
  "model/list": () => MODELS,
  "session/start": (params) => {
    session = {
      sessionId: params.sessionId ?? params.commandId,
      modelId: params.modelId ?? "muse-parity-1",
      turns: 0,
      items: [],
    };
    save();
    return { session: { sessionId: session.sessionId, modelId: session.modelId }, history: { items: [] } };
  },
  "session/resume": (params) => {
    if (!existsSync(sessionFile(params.sessionId))) throw new Refused(-32004, "session not found", "sessionNotFound");
    session = JSON.parse(readFileSync(sessionFile(params.sessionId), "utf8"));
    return { session: { sessionId: session.sessionId, modelId: session.modelId }, history: { items: [] } };
  },
  "session/read": () => ({
    session: { sessionId: session.sessionId, modelId: session.modelId },
    history: { items: session.items },
  }),
  "session/setApprovalMode": () => ({}),
  "session/setModel": (params) => {
    session.modelId = params.model.modelId;
    save();
    return {};
  },
  "session/compact": (params) => {
    turn = { id: params.commandId };
    setImmediate(() => {
      item("compaction", {}).done({ outcome: "compacted", text: "The conversation was summarized." });
      turn = undefined;
    });
    return { status: "accepted" };
  },
  "turn/start": (params) => {
    session.turns += 1;
    items = 0;
    turn = { id: params.commandId };
    // A text written for the server has no words to show beside its input.
    const prompt = params.displayText ?? params.input.find((part) => part.type === "text").text;
    setImmediate(() => run(prompt));
    return { turnId: params.commandId };
  },
  "turn/steer": (params) => {
    if (turn) turn.steer = params.input.find((part) => part.type === "text")?.text;
    return { turnId: params.expectedTurnId };
  },
  "turn/interrupt": (params) => {
    if (turn?.id === params.turnId) setImmediate(() => turn && end("cancelled"));
    return {};
  },
  "approval/decide": (params) => {
    if (turn) turn.answer = params.choiceId;
    return {};
  },
  "userInput/answer": (params) => {
    if (turn) turn.answer = params.answers;
    return {};
  },
};

const lines = createInterface({ input: process.stdin });
lines.on("line", (line) => {
  const frame = JSON.parse(line);
  if (frame.id === undefined || !frame.method) return;
  log({ method: frame.method, params: frame.params });
  const handler = HANDLERS[frame.method];
  try {
    if (!handler) throw new Refused(-32601, `no method ${frame.method}`, "methodNotFound");
    write({ id: frame.id, result: handler(frame.params ?? {}) });
  } catch (error) {
    write({ id: frame.id, error: error.data ?? { code: -32603, message: String(error), data: { kind: "internal" } } });
  }
});
lines.on("close", () => process.exit(0));
