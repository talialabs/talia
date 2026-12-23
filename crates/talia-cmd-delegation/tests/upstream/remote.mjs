// `delegated_task.remote.*`: a task whose thread is in a linked environment.
import { cases, finish, message, model, parent, request, root, run, running } from "./threads.mjs";

const later = { advance: 1000 };
const taskOf = (name) => `node:delegated-task:${encodeURIComponent(`command:remote:${name}`)}`;
const there = (name, extra = {}) => ({
  environmentId: "environment-there",
  threadId: `thread:there:${name}`,
  label: "Laptop",
  title: `There ${name}`,
  runId: `run:there:${name}`,
  ...extra,
});
const ask = (name = "a", extra = {}) => ({
  type: "delegated_task.remote.request",
  commandId: `command:remote:${name}`,
  parentThreadId: parent,
  parentRunId: run(parent, 1),
  parentNodeId: root(run(parent, 1)),
  task: `Do ${name}`,
  driver: "remote",
  modelSelection: model,
  remoteChild: there(name),
  completionWake: "always",
  ...extra,
});
let count = 0;
const complete = (name = "a", extra = {}) => ({
  type: "delegated_task.remote.complete",
  commandId: `command:remote-complete:${name}:${++count}`,
  parentThreadId: parent,
  taskId: taskOf(name),
  status: "completed",
  result: `Did ${name}`,
  ...extra,
});
const ranOut = { stoppedThere: "ran-out", remoteResultRunId: "run:there:a", executedModel: "claude-haiku-5" };
const start = (name = "a") => ({
  type: "delegated_task.remote.start",
  commandId: `command:remote-start:${name}`,
  parentThreadId: parent,
  taskId: taskOf(name),
});
const stop = (name = "a", id = "1") => ({
  type: "delegated_task.remote.stop",
  commandId: `command:remote-stop:${name}:${id}`,
  parentThreadId: parent,
  taskId: taskOf(name),
});
const does = (...commands) => commands.map((dispatch) => ({ dispatch }));
const parentEnds = finish(parent, "Waiting for the task");
const parentBusy = [...parentEnds, { dispatch: message(2) }, { work: true }, { emit: ["turnRunning", parent] }];
const settled = { completionWake: "settled_only" };
const followUp = (name, extra = {}) =>
  ask(name, { remoteChild: there("a", { runId: `run:there:${name}` }), ...extra });
const question = (name, id) =>
  message(9, {
    commandId: `server:remote-question:${encodeURIComponent(taskOf(name))}:${id}`,
    messageId: `message:remote-question:${encodeURIComponent(taskOf(name))}:${id}`,
    text: "A question",
    notification: {
      source: { kind: "delegated_task", taskIds: [taskOf(name)] },
      outcome: "updated",
      summary: "Delegated task has a question",
    },
    dispatchMode: { type: "queue_after_active" },
    createdBy: "agent",
    creationSource: "server",
  });
const pressStop = { type: "thread.stop", commandId: "command:stop", threadId: parent };
/** The task has its answer there; `b` asked for more and was given the same one. */
const shares = (extra = {}) =>
  does(followUp("b", extra), complete("b", { stoppedThere: "ran-out", remoteResultRunId: "run:there:a" }));
const works = [{ work: true }, { emit: ["turnRunning", parent] }];
const queues = { claudeAgent: { capabilities: { turns: { supportsActiveSteering: false } } } };
const ofRun = (ordinal) => ({ parentRunId: run(parent, ordinal), parentNodeId: root(run(parent, ordinal)) });
const interruptWake = { type: "run.interrupt", commandId: "command:interrupt", threadId: parent, runId: run(parent, 2) };
const deleteWake = { type: "queued-run.cancel", commandId: "command:cancel", threadId: parent, runId: run(parent, 3) };

export default cases([
  { name: "remote-request", prepare: [...running, later], command: ask() },
  {
    name: "remote-request-title",
    prepare: [...running, later],
    command: ask("a", {
      ...settled,
      title: "Look there",
      queued: true,
      modelSelection: { ...model, options: [{ id: "effort", value: "high" }] },
    }),
  },
  { name: "remote-request-second", prepare: [...running, ...does(ask("a"), request("b")), later], command: ask("c") },
  { name: "remote-request-ended", prepare: [...running, ...parentEnds, later], command: ask() },
  {
    name: "remote-request-stopping",
    prepare: [
      ...running,
      ...does({ type: "run.interrupt", commandId: "command:interrupt", threadId: parent, runId: run(parent, 1) }),
    ],
    command: ask(),
  },
  // A follow-up to a finished task binds to the last run, though it has ended.
  {
    name: "remote-follow-up",
    prepare: [...running, ...does(ask("a"), complete("a", ranOut)), ...parentEnds, { work: true }, later],
    command: followUp("b", { queued: true, parentRunId: run(parent, 2), parentNodeId: root(run(parent, 2)) }),
  },
  {
    name: "remote-follow-up-older-run",
    prepare: [...running, ...does(ask("a"), complete("a", ranOut)), ...parentBusy, later],
    command: followUp("b"),
  },
  { name: "remote-start", prepare: [...running, ...does(ask("a", { queued: true })), later], command: start() },
  { name: "remote-start-running", prepare: [...running, ...does(ask()), later], command: start() },
  { name: "remote-start-unknown", prepare: running, command: start() },

  { name: "remote-complete", prepare: [...running, ...does(ask()), later], command: complete("a", ranOut) },
  { name: "remote-complete-settled-only", prepare: [...running, ...does(ask("a", settled)), later], command: complete("a", ranOut) },
  { name: "remote-complete-parent-ended", prepare: [...running, ...does(ask("a", settled)), ...parentEnds, later], command: complete("a", ranOut) },
  { name: "remote-complete-failed", prepare: [...running, ...does(ask()), ...parentEnds, later], command: complete("a", { status: "failed", result: "Gone", stoppedThere: "stopped" }) },
  { name: "remote-complete-cancelled", prepare: [...running, ...does(ask()), ...parentEnds, later], command: complete("a", { status: "cancelled", result: "Cancelled." }) },
  { name: "remote-complete-interrupted", prepare: [...running, ...does(ask()), later], command: complete("a", { status: "interrupted" }) },
  {
    name: "remote-complete-joins-wake",
    prepare: [...running, ...does(ask("a"), ask("b")), ...parentBusy, ...does(complete("a", ranOut)), { work: true }, later],
    command: complete("b", { stoppedThere: "ran-out", remoteResultRunId: "run:there:b" }),
  },
  // Two messages that became one run have one answer, which is told once.
  {
    name: "remote-complete-shared",
    prepare: [
      ...running,
      ...does(ask("a"), complete("a", ranOut), followUp("b"), followUp("c")),
      ...does(complete("b", { stoppedThere: "ran-out", remoteResultRunId: "run:there:c" })),
      later,
    ],
    command: complete("c", { stoppedThere: "ran-out", remoteResultRunId: "run:there:c" }),
  },
  {
    // The parent's agent takes no message while it works, so the questions wait.
    name: "remote-complete-question",
    providers: { claudeAgent: { capabilities: { turns: { supportsActiveSteering: false } } } },
    prepare: [...running, ...does(ask("a"), ask("b"), question("a", "request:1"), question("b", "request:2")), later],
    command: complete("a", ranOut),
  },
  { name: "remote-complete-unknown", prepare: running, command: complete() },
  { name: "remote-complete-local", prepare: [...running, ...does(request("b"))], command: { ...complete(), taskId: "node:delegated-task:command%3Adelegate%3Ab" } },

  // The result stands; what is reported after it is about the stop there.
  { name: "remote-again", prepare: [...running, ...does(ask(), complete("a", ranOut)), later], command: complete("a", ranOut) },
  { name: "remote-again-cancel", prepare: [...running, ...does(ask(), complete("a", ranOut)), later], command: complete("a", { status: "cancelled" }) },
  { name: "remote-cancelled-stopped", prepare: [...running, ...does(ask(), complete("a", { status: "cancelled" })), later], command: complete("a", { status: "cancelled", stoppedThere: "stopped" }) },
  { name: "remote-cancelled-ran-out", prepare: [...running, ...does(ask(), complete("a", { status: "cancelled" })), later], command: complete("a", ranOut) },
  { name: "remote-stop", prepare: [...running, ...does(ask(), complete("a", ranOut)), later], command: stop() },
  { name: "remote-stop-again", prepare: [...running, ...does(ask(), complete("a", ranOut), stop()), later], command: stop("a", "2") },
  { name: "remote-stop-running", prepare: [...running, ...does(ask()), later], command: stop() },
  { name: "remote-stopped", prepare: [...running, ...does(ask(), complete("a", ranOut), stop()), later], command: complete("a", { stoppedThere: "stopped", stopCount: 1 }) },
  { name: "remote-stopped-late", prepare: [...running, ...does(ask(), complete("a", ranOut), stop(), stop("a", "2")), later], command: complete("a", { stoppedThere: "stopped", stopCount: 1 }) },

  // How such a task is, while nobody there answers.
  ...[
    ["running", ask("a")],
    ["queued", ask("a", { queued: true })],
    ["options", ask("a", { modelSelection: { ...model, options: [{ id: "effort", value: "high" }] }, remoteChild: there("a", { title: undefined, runId: undefined }) })],
    ["done", ask("a"), complete("a", ranOut)],
    ["done-settled-only", ask("a", settled), complete("a", ranOut)],
    ["failed", ask("a"), complete("a", { status: "failed", result: "It broke", stoppedThere: "stopped" })],
    ["cancelled", ask("a"), complete("a", { status: "cancelled", result: "Cancelled.", stoppedThere: "stopped" })],
    ["shared", ask("a"), complete("a", ranOut), followUp("b"), followUp("c"),
      complete("b", { stoppedThere: "ran-out", remoteResultRunId: "run:there:c" }),
      complete("c", { stoppedThere: "ran-out", remoteResultRunId: "run:there:c" })],
  ].map(([name, ...commands]) => ({
    name: `tool-status-remote-${name}`,
    prepare: [...running, ...does(...commands), later],
    tool: { name: "task_status", arguments: { taskId: taskOf(name === "shared" ? "c" : "a") } },
  })),

  // The wake that told of a shared answer is stopped or deleted.
  {
    name: "remote-shared-wake-interrupted",
    prepare: [...running, ...does(ask("a"), complete("a", ranOut)), ...shares(), ...parentEnds, ...works, later],
    command: interruptWake,
  },
  {
    // The parent's agent takes no message while it works, so the wake waits.
    name: "remote-shared-wake-deleted",
    providers: queues,
    prepare: [
      ...running,
      ...does(ask("a"), followUp("b")),
      ...parentBusy,
      ...does(complete("a", ranOut), complete("b", { stoppedThere: "ran-out", remoteResultRunId: "run:there:a" })),
      { work: true },
      later,
    ],
    command: deleteWake,
  },
  {
    // The other task is of a later turn, which needs a wake of its own.
    name: "remote-shared-wake-deleted-other-run",
    providers: queues,
    prepare: [...running, ...does(ask("a")), ...parentBusy, ...does(complete("a", ranOut)), { work: true }, ...shares(ofRun(2)), later],
    command: deleteWake,
  },

  // Stop on the parent.
  {
    name: "stop-remote",
    prepare: [...running, ...does(ask("a"), ask("b"), complete("b", ranOut)), ...parentEnds, { dispatch: pressStop }, later],
    watch: [{ work: 2 }],
  },
]);
