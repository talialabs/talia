// Threads whose finished work folds, for make-http-fixtures.mjs and
// make-fixtures.mjs: a run of more than 150 rows of work, and what keeps parts
// of it in sight.
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

import { converted } from "./converted.mjs";
import { scenarios } from "./scenarios.mjs";

const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const { recorded, builder: plain, words } = scenarios(
  NodePath.join(here, "../../../verifier/expected"),
);

const conversation = recorded("claudeAgent/subagent");
const template = (type) => conversation.findLast((event) => event.type === type).payload;
const attemptTemplate = template("run-attempt.updated");
const nodeTemplate = template("node.updated");
const subagentTemplate = template("subagent.updated");

const REPORT = `The work is finished. ${words("report", 60)}`;

/** The builder of scenarios.mjs with what decides about folds. */
export function builder(name) {
  const thread = plain(name);
  let run;
  let count = 0;
  const number = () => (count += 1);
  const start = thread.run;
  const api = {
    ...thread,
    get current() {
      return run;
    },
    run(text, status) {
      run = start(text, status);
      // What `ends` changes later is not what the run was made with.
      const made = thread.events.findLast((event) => event.payload === run);
      made.payload = structuredClone(run);
      return run;
    },
    /** Changes the current run, or an earlier one. */
    ends(status, which = run) {
      Object.assign(which, {
        status,
        completedAt: ["queued", "running", "waiting"].includes(status) ? null : thread.at(),
      });
      thread.envelope("run.updated", structuredClone(which), which.id);
    },
    attempt(ordinal, status, rootNodeId = run.rootNodeId) {
      const attempt = {
        ...attemptTemplate,
        id: `attempt:${name}:${run.ordinal}:${ordinal}`,
        runId: run.id,
        attemptOrdinal: ordinal,
        rootNodeId,
        providerInstanceId: "codex",
        providerThreadId: `provider-thread:${name}`,
        reason: ordinal === 1 ? "initial" : "steering_restart",
        status,
        startedAt: thread.at(),
        completedAt: thread.at(),
      };
      thread.envelope("run-attempt.created", attempt, run.id);
    },
    node(id, rootNodeId, extra = {}) {
      thread.envelope(
        "node.updated",
        {
          ...nodeTemplate,
          id,
          threadId: thread.threadId,
          runId: run.id,
          parentNodeId: rootNodeId === id ? null : rootNodeId,
          rootNodeId,
          kind: "tool_call",
          providerThreadId: null,
          checkpointScopeId: null,
          startedAt: thread.at(),
          completedAt: thread.at(),
          ...extra,
        },
        run.id,
      );
    },
    work(steps, extra = {}) {
      for (let step = 1; step <= steps; step += 1) thread.command(`do ${step}`, "ok", extra);
    },
    think(text = "Hm.", extra = {}) {
      thread.item("reasoning", { text, streaming: false, ...extra });
    },
    say(text, extra = {}) {
      const { attachments, ...rest } = extra;
      const more = attachments === undefined ? {} : { attachments };
      const message = thread.message("assistant", text, more);
      return thread.item("assistant_message", {
        messageId: message.id,
        text,
        streaming: false,
        ...more,
        ...rest,
      });
    },
    steer(text, extra = {}) {
      const id = `message:${name}:steer-${number()}`;
      thread.message("user", text, { id });
      return thread.item("user_message", {
        createdBy: "user",
        creationSource: "web",
        messageId: id,
        inputIntent: "steer",
        text,
        attachments: [],
        ...extra,
      });
    },
    tool(toolName, extra = {}) {
      return thread.item("dynamic_tool", { toolName, input: {}, output: "ok", ...extra });
    },
    checkpoint() {
      const id = number();
      return thread.item("checkpoint", {
        checkpointId: `checkpoint:${name}:${id}`,
        scopeId: `checkpoint-scope:${name}`,
        files: [{ path: `file-${id}`, kind: "modified", additions: 1, deletions: 0 }],
      });
    },
    subagent(status = "completed", record = {}) {
      const id = `node:${name}:helper-${number()}`;
      const fields = { prompt: `Look into ${id}`, result: `Found out about ${id}` };
      if (status === "running") fields.result = null;
      const ended = status === "running" ? null : thread.at();
      thread.envelope(
        "subagent.updated",
        {
          ...subagentTemplate,
          id,
          threadId: thread.threadId,
          runId: run.id,
          parentNodeId: run.rootNodeId,
          driver: "codex",
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt" },
          childThreadId: null,
          nativeTaskRef: null,
          title: "Helper",
          progress: null,
          status,
          startedAt: thread.at(),
          completedAt: ended,
          updatedAt: thread.at(),
          ...fields,
          ...record,
        },
        run.id,
      );
      return thread.item("subagent", {
        subagentId: id,
        origin: "provider_native",
        driver: "codex",
        providerInstanceId: "codex",
        childThreadId: null,
        title: "Helper",
        status,
        completedAt: ended,
        ...fields,
      });
    },
    question(answered) {
      const id = number();
      const requestId = `runtime-request:${name}:${id}`;
      const nodeId = `node:${name}:request-${id}`;
      const status = answered ? "completed" : "waiting";
      thread.envelope(
        "runtime-request.updated",
        {
          id: requestId,
          nodeId,
          providerTurnId: null,
          nativeRequestRef: null,
          kind: "user_input",
          status: answered ? "resolved" : "pending",
          responseCapability: { type: "not_resumable", reason: "process gone" },
          createdAt: thread.at(),
          resolvedAt: answered ? thread.at() : null,
        },
        run.id,
      );
      const text = { which: "Which one?" };
      return thread.item("user_input_request", {
        nodeId,
        requestId,
        status,
        completedAt: answered ? thread.at() : null,
        questions: [
          {
            id: "which",
            header: "Choice",
            question: text.which,
            options: [{ label: "This", description: "This one", value: "this" }],
          },
        ],
        ...(answered
          ? {
              questionAnswer: {
                requestId,
                questionTextById: text,
                answers: { which: "this" },
                attachmentsByQuestionId: {},
              },
            }
          : {}),
      });
    },
    approval(status) {
      const id = number();
      const requestId = `runtime-request:${name}:${id}`;
      const nodeId = `node:${name}:request-${id}`;
      const open = status === "waiting";
      thread.envelope(
        "runtime-request.updated",
        {
          id: requestId,
          nodeId,
          providerTurnId: null,
          nativeRequestRef: null,
          kind: "command",
          status: open ? "pending" : "resolved",
          responseCapability: { type: "not_resumable", reason: "process gone" },
          createdAt: thread.at(),
          resolvedAt: open ? null : thread.at(),
        },
        run.id,
      );
      return thread.item("approval_request", {
        nodeId,
        requestId,
        requestKind: "command",
        prompt: "rm -r build",
        status,
        completedAt: open ? null : thread.at(),
      });
    },
    failure(extra = {}) {
      return thread.item("error", {
        status: "failed",
        failure: { class: "provider_error", message: "It broke", code: null, retryable: null },
        ...extra,
      });
    },
    stop(type, extra = {}) {
      return thread.item(type, { message: "Stop", ...extra });
    },
  };
  return api;
}

const IMAGE = [
  { type: "image", id: "image-1", name: "chart.png", mimeType: "image/png", sizeBytes: 10 },
];

/** Turns with every kind of row beside their work, some long and some short. */
function mixed() {
  const thread = builder("mixed");
  thread.run("A short one");
  thread.work(4);
  thread.say("Short and done.");
  thread.run("A long one");
  thread.think();
  thread.say("Let me look around.");
  thread.work(80);
  thread.say("I found the first part.");
  thread.subagent();
  thread.checkpoint();
  thread.work(90);
  thread.think();
  thread.say(REPORT);
  thread.checkpoint();
  // Exactly as many as stay, and one more.
  thread.run("The limit");
  thread.work(150);
  thread.say("At the limit.");
  thread.run("Past the limit");
  thread.work(151);
  thread.say("Past it.");
  // Only with what is said between does it pass the limit.
  thread.run("Talkative");
  for (let step = 1; step <= 80; step += 1) {
    thread.work(1);
    thread.say(`Note ${step}`);
  }
  thread.item("system_notice", { message: "A notice" });
  thread.work(3);
  thread.say("That was a lot.");
  thread.run("Failed steps stay");
  thread.work(100);
  thread.work(3, { status: "failed", exitCode: 1 });
  thread.work(70);
  thread.say("Some failed.");
  thread.run("The newest one keeps its helpers");
  thread.work(100);
  thread.subagent();
  thread.work(70);
  thread.say(REPORT);
  return thread;
}

/** What the rules for replies ask: phases, asides, steers, questions, tools. */
function replies() {
  const thread = builder("replies");
  const filler = () => thread.work(60);
  thread.run("Phases");
  filler();
  thread.say("Only a comment", { phase: "commentary" });
  filler();
  thread.say("An answer on the way", { phase: "final_answer" });
  filler();
  thread.say("The end", { phase: "final_answer" });
  thread.run("Sent on the way");
  filler();
  thread.say("Here is an early word.", { delivery: "async" });
  filler();
  thread.say("Another early word.", { delivery: "async" });
  filler();
  thread.say("   ");
  thread.run("A steered one");
  filler();
  thread.say(`So far: ${words("found", 40)}`);
  thread.steer("Also look there");
  thread.work(1);
  thread.say("Looked there too.");
  thread.think();
  thread.say("And it holds.");
  thread.work(170);
  thread.say("All done.");
  thread.run("A question");
  filler();
  thread.say("I need to know something first.");
  thread.tool("AskUserQuestion");
  thread.question(true);
  filler();
  thread.approval("completed");
  filler();
  thread.say("Thanks, that settled it.");
  thread.run("A sign-off");
  thread.command("Preparing workspace", "");
  filler();
  filler();
  thread.say(`## Result\n\n${words("result", 90)}`);
  filler();
  thread.say(`## Final result\n\n${words("result", 90)}`);
  thread.tool("mcp__t3-code__link_pull_request");
  thread.tool("mcp__t3-code__watch_pull_request");
  thread.think();
  thread.say("Done.");
  thread.run("Pictures");
  filler();
  thread.say("See this.", { attachments: IMAGE });
  filler();
  thread.say("", {});
  filler();
  thread.say("", { status: "cancelled" });
  thread.say("Still writing", { streaming: true });
  thread.run("No reply at all");
  thread.work(170);
  thread.checkpoint();
  thread.run("Now");
  thread.say("Yes.");
  return thread;
}

/** Runs that a stop, a failure or an open card keeps open. */
function blocked() {
  const thread = builder("blocked");
  thread.run("Stopped");
  thread.work(160);
  thread.stop("run_interrupt_request");
  thread.stop("run_interrupt_result");
  thread.ends("interrupted");
  thread.run("The stop was taken back");
  thread.work(160);
  thread.stop("run_interrupt_request", { status: "cancelled" });
  thread.say("Went on.");
  thread.run("It broke");
  thread.work(160);
  thread.failure();
  thread.ends("failed");
  thread.run("It broke and went on");
  thread.work(160);
  thread.failure();
  thread.say("Recovered.");
  thread.run("A part broke");
  thread.work(160);
  thread.failure({ parentItemId: "item:blocked:1" });
  thread.say("Only a part.");
  thread.run("It waits", "waiting");
  thread.work(160);
  thread.say("May I?");
  thread.approval("waiting");
  thread.question(false);
  return thread;
}

/** Attempts that a steer or a failover replaced. */
function attempts() {
  const thread = builder("attempts");
  for (const [text, status, last] of [
    ["Replaced once", "completed", "completed"],
    ["Replaced and running", "running", "running"],
  ]) {
    const run = thread.run(text, status);
    const second = `${run.rootNodeId}:second`;
    const third = `${run.rootNodeId}:third`;
    thread.attempt(1, "superseded");
    thread.node(run.rootNodeId, run.rootNodeId, { kind: "root_turn" });
    thread.work(155);
    thread.say("Before the steer.");
    thread.steer("Differently, please", { inputIntent: "promoted_queued_to_steer" });
    thread.stop("run_interrupt_result", { nodeId: run.rootNodeId });
    thread.attempt(2, "superseded", second);
    thread.node(second, second, { kind: "root_turn" });
    const inner = `${second}:tool`;
    thread.node(inner, second);
    thread.work(80, { nodeId: second });
    thread.work(80, { nodeId: inner });
    thread.attempt(3, last, third);
    thread.node(third, third, { kind: "root_turn" });
    thread.work(155, { nodeId: third });
    thread.say("After it.", { nodeId: third });
    if (status === "running") thread.work(20, { nodeId: third });
  }
  return thread;
}

/** Helpers that still work, that are done, and that belong to a workflow. */
function helpers() {
  const thread = builder("helpers");
  const long = (status, record) => {
    thread.work(80);
    thread.subagent(status, record);
    thread.subagent("failed");
    thread.work(80);
    thread.say(REPORT);
  };
  thread.run("All done");
  long("completed");
  thread.run("One still works");
  long("running");
  thread.run("A workflow");
  long("completed", { workflow: { name: "deploy", phases: [], agents: [] } });
  thread.run("The newest");
  long("completed");
  thread.run("Not started", "queued");
  return thread;
}

/** One run after another at work: a long live turn after folded ones. */
function live() {
  const thread = builder("live");
  for (let turn = 1; turn <= 3; turn += 1) {
    thread.run(`Finished ${turn}`);
    thread.work(200);
    thread.say(REPORT);
  }
  thread.run("Still at it", "running");
  for (let step = 1; step <= 30; step += 1) {
    thread.work(20);
    thread.say(`Progress ${step}`);
  }
  return thread;
}

/** Nobody's turn, only agents': the snapshot folds nothing, its pages do. */
function agents() {
  const thread = builder("agents");
  for (let turn = 1; turn <= 4; turn += 1) {
    thread.run(`Task ${turn}`);
    thread.work(170);
    thread.say(REPORT);
  }
  for (const event of thread.events) {
    if (event.type === "turn-item.updated" && event.payload.type === "user_message")
      event.payload.createdBy = "agent";
    if (event.type === "message.updated" && event.payload.role === "user")
      event.payload.createdBy = "agent";
  }
  return thread;
}

/** More than one page of turns and folds, and more than one page in a fold. */
function many() {
  const thread = builder("many");
  for (let turn = 1; turn <= 62; turn += 1) {
    thread.run(`Question ${turn}`);
    const long = turn % 9 === 4 || turn > 57;
    thread.work(turn === 4 ? 420 : long ? 155 : 3);
    if (long) {
      thread.say(`Halfway ${turn}`);
      thread.think();
      thread.checkpoint();
    }
    thread.say(`Answer ${turn}`);
  }
  return thread;
}

/** A thread from another's run on, with work of its own. */
function fork(source, run, name, turns) {
  const thread = builder(name);
  const created = thread.events[0].payload;
  created.forkedFrom = { type: "run", threadId: source.threadId, runId: run.id };
  created.lineage = {
    parentThreadId: source.threadId,
    relationshipToParent: "fork",
    rootThreadId: source.threadId,
  };
  for (let turn = 1; turn <= turns; turn += 1) {
    thread.run(`Fork ${turn}`);
    thread.work(turn % 2 === 0 ? 160 : 5);
    thread.say(REPORT);
  }
  return thread;
}

/** A source, a fork without and forks with turns of their own, and what comes
 * after: the source goes on and is undone up to before the fork's run. */
function family() {
  const source = builder("source");
  const runs = [];
  for (let turn = 1; turn <= 5; turn += 1) {
    runs.push(source.run(`Source ${turn}`));
    source.work(90);
    source.say(`Halfway ${turn}`);
    source.subagent();
    source.work(turn === 3 ? 30 : 90);
    source.say(REPORT);
  }
  const forks = [
    fork(source, runs[3], "fork-bare", 0),
    fork(source, runs[3], "fork-short", 1),
    fork(source, runs[3], "fork-long", 12),
  ];
  const threads = [source, ...forks];
  const events = threads.flatMap((thread) => thread.events);
  const held = source.events.length;
  for (const run of [runs[4], runs[3]]) source.ends("rolled_back", run);
  return { threads, events, later: source.events.slice(held) };
}

/** `mixed`, then a new turn, then the last two turns undone. */
function changing() {
  const thread = builder("changing");
  const runs = [];
  for (let turn = 1; turn <= 4; turn += 1) {
    runs.push(thread.run(`Change ${turn}`));
    thread.work(100);
    thread.say(`Halfway ${turn}`);
    thread.subagent();
    thread.work(100);
    thread.say(REPORT);
  }
  const events = [...thread.events];
  const cut = () => {
    const more = thread.events.slice(cut.from);
    cut.from = thread.events.length;
    return more;
  };
  cut.from = events.length;
  runs.push(thread.run("One more"));
  thread.work(170);
  thread.say(REPORT);
  const added = cut();
  thread.ends("rolled_back", runs[4]);
  thread.ends("rolled_back", runs[3]);
  const undone = cut();
  return { threads: [thread], events, later: added, undone };
}

/** Finished runs of what agents do beside commands, and rows that share an ordinal. */
function manyKinds() {
  const thread = builder("kinds");
  const runs = [];
  const queued = () => {
    const message = thread.events.findLast((event) => event.payload.type === "user_message");
    message.payload.inputIntent = "queued_turn";
  };
  runs.push(thread.run("Edit and search"));
  const steps = (done) =>
    ["Read", "Edit", "Check"].map((text, at) => ({
      id: `step-${at}`,
      text,
      status: at < done ? "completed" : "pending",
    }));
  thread.item("todo_list", { planId: "plan:kinds:1", steps: steps(0) });
  for (let step = 1; step <= 60; step += 1) {
    thread.item("file_search", {
      pattern: `name-${step}`,
      results: [{ fileName: `src/${step}.ts`, line: step, preview: "const name" }],
    });
    thread.item("web_search", {
      patterns: [`how to ${step}`],
      results: [{ title: "A page", url: `https://example.com/${step}`, snippet: "So." }],
    });
    thread.item("file_change", {
      ...{ fileName: `src/${step}.ts`, additions: 2, deletions: 1 },
      diffStr: `@@ -1 +1,2 @@\n-a ${step}\n+b ${step}\n+c\n`,
    });
    if (step === 30) {
      thread.item("todo_list", { planId: "plan:kinds:1", steps: steps(2) });
      thread.item("proposed_plan", {
        ...{ planId: "plan:kinds:2", markdown: "# Plan\n\n- one", streaming: false },
      });
      thread.say("Half of it is done.");
    }
  }
  thread.say(REPORT);
  thread.run("Ends with an open approval");
  thread.work(80);
  thread.approval("waiting");
  thread.work(100);
  thread.say(REPORT);
  thread.run("Ends with an open question");
  thread.work(160);
  thread.question(false);
  thread.say("Tell me.");
  thread.run("Waited for its turn");
  queued();
  thread.think();
  thread.work(160);
  thread.say("On the way.");
  thread.steer("This one waited too", { inputIntent: "promoted_queued_to_steer" });
  thread.work(170);
  thread.say(REPORT);
  // Around the first and the last row of a fold, and in the middle of one.
  thread.run("Rows with one ordinal");
  const reply = thread.say("Let me see.");
  thread.command("first", "ok", { ordinal: reply.ordinal });
  thread.work(80);
  const middle = thread.say("In the middle.");
  thread.command("beside it", "ok", { ordinal: middle.ordinal });
  thread.work(80);
  thread.think("The last thought.");
  const thought = thread.events.at(-1).payload;
  thread.command("last", "ok", { ordinal: thought.ordinal });
  thread.say(REPORT, { ordinal: thought.ordinal });
  thread.run("The newest");
  thread.say("Here.");
  return { thread, runs };
}

/** Rows that belong to no run, before the runs, as an imported thread has them. */
function imported() {
  const thread = builder("imported");
  const nodeId = "node:imported:legacy";
  const loose = [];
  const add = (type, fields) => {
    const ordinal = loose.length + 1;
    const at = thread.at();
    loose.push({
      ...{ id: `item:imported:legacy-${ordinal}`, threadId: thread.threadId, runId: null, nodeId },
      ...{ providerThreadId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null },
      ...{ status: "completed", title: null, startedAt: at, completedAt: at, updatedAt: at },
      ...{ ordinal, type, ...fields },
    });
    thread.envelope("turn-item.updated", loose.at(-1));
  };
  // The first row of the conversation is no message.
  add("command_execution", { input: "before", output: "ok", exitCode: 0 });
  add("proposed_plan", { planId: "plan:imported:1", markdown: "# Old plan", streaming: false });
  for (let step = 1; step <= 170; step += 1) {
    add("command_execution", { input: `old ${step}`, output: "ok", exitCode: 0 });
  }
  add("reasoning", { text: "An old thought.", streaming: false });
  for (let turn = 1; turn <= 3; turn += 1) {
    thread.run(`After the import ${turn}`);
    thread.work(turn === 2 ? 5 : 160);
    thread.say(REPORT);
  }
  for (const { type, payload } of thread.events) {
    if (type === "turn-item.updated" && payload.runId !== null) payload.ordinal += loose.length;
  }
  return thread;
}

function kinds() {
  const { thread, runs } = manyKinds();
  const side = fork(thread, runs[0], "side", 2);
  side.events[0].payload.lineage.sideChat = true;
  const threads = [thread, imported(), side];
  return { threads, events: threads.flatMap((one) => one.events) };
}

const alone = (thread) => ({ threads: [thread], events: thread.events });

/** Every world by name: its threads, its events and those that come later.
 * `convert` fills the database before its events. */
export const folded = {
  mixed: alone(mixed()),
  replies: alone(replies()),
  blocked: alone(blocked()),
  attempts: alone(attempts()),
  helpers: alone(helpers()),
  live: alone(live()),
  agents: alone(agents()),
  many: alone(many()),
  family: family(),
  changing: changing(),
  kinds: kinds(),
  converted: converted({ builder, fork, report: REPORT }),
};
