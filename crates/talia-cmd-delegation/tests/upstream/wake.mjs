// The commands on a task's wake: whether it comes, that the parent has the
// result, that the agent received it.
import { cases, child, delegate, finish, message, parent, run, running, task } from "./threads.mjs";

const later = { advance: 1000 };
const says = (name) => ({ emit: ["assistantMessage", child(name), `Did ${name}`] });
/** The child has done its task, and its capture is stored. */
const done = (name) => [says(name), { emit: ["turnCompleted", child(name)] }, { work: true }];
const parentEnds = finish(parent, "Waiting for the task");
const parentBusy = [...parentEnds, { dispatch: message(2) }, { work: true }, { emit: ["turnRunning", parent] }];

const policy = (completionWake, name = "a") => ({
  type: "delegated_task.wake-policy",
  commandId: `command:policy:${name}:${completionWake}`,
  parentThreadId: parent,
  taskId: task(name),
  completionWake,
});
const resolve = (what, name = "a", extra = {}) => ({
  type: `delegated_task.completion-delivery.${what}`,
  commandId: `command:${what}:${name}`,
  parentThreadId: parent,
  taskId: task(name),
  ...extra,
});
/** The task that message 5 made. */
const followup = "node:delegated-task:command%3Amessage%3A5";
const observed = { observedByRunId: run(parent, 1) };
const always = { completionWake: "always" };
/** The wake that a case has made has an id of its own. */
const wake = (ordinal, uuid) => ({
  type: "notification.delivery.accept",
  commandId: "command:accept",
  threadId: parent,
  messageId: `message:thread:${encodeURIComponent(parent)}:ordinal:${ordinal}:${uuid}`,
});

export default cases([
  { name: "wake-always", prepare: [...running, ...delegate("a"), later], command: policy("always") },
  // The result came while the parent worked, so nobody else would send the wake.
  { name: "wake-always-late", prepare: [...running, ...delegate("a"), ...done("a"), later], command: policy("always") },
  {
    name: "wake-always-after",
    prepare: [...running, ...delegate("a"), ...done("a"), ...parentEnds, later],
    command: policy("always"),
  },
  { name: "wake-settled-only", prepare: [...running, ...delegate("a", always), later], command: policy("settled_only") },
  { name: "wake-same", prepare: [...running, ...delegate("a", always)], command: policy("always") },
  { name: "wake-unknown-task", prepare: running, command: policy("always", "z") },

  { name: "acknowledge-pending", prepare: [...running, ...delegate("a"), ...done("a"), later], command: resolve("acknowledge", "a", observed) },
  {
    name: "acknowledge-twice",
    prepare: [...running, ...delegate("a"), ...done("a"), { dispatch: resolve("acknowledge", "a", observed) }, later],
    command: { ...resolve("acknowledge", "a", observed), commandId: "command:acknowledge:again" },
  },
  {
    name: "acknowledge-disposed",
    prepare: [...running, ...delegate("a"), ...done("a"), { dispatch: resolve("dispose") }, later],
    command: resolve("acknowledge", "a", observed),
  },
  { name: "acknowledge-unobserved", prepare: [...running, ...delegate("a"), ...done("a"), later], command: resolve("acknowledge", "a", { observedByRunId: null }) },
  {
    // The agent waited for the answer to a follow-up, and its wait ended without
    // it after its turn had.
    name: "acknowledge-unobserved-late",
    prepare: [
      ...running,
      ...delegate("a"),
      ...done("a"),
      { dispatch: message(5, { threadId: child("a"), createdBy: "agent", creationSource: "mcp", senderThreadId: parent }) },
      { work: true },
      { emit: ["turnRunning", child("a")] },
      { dispatch: { ...policy("settled_only"), taskId: followup } },
      ...done("a"),
      ...parentEnds,
      later,
    ],
    command: { ...resolve("acknowledge", "a", { observedByRunId: null }), taskId: followup },
  },
  {
    name: "acknowledge-queued-wake",
    prepare: [...running, ...delegate("a"), ...parentBusy, ...done("a"), later],
    command: resolve("acknowledge", "a", observed),
  },
  {
    name: "acknowledge-one-of-two",
    prepare: [...running, ...delegate("a"), ...delegate("b"), ...parentBusy, ...done("a"), ...done("b"), later],
    command: resolve("acknowledge", "a", observed),
  },
  {
    name: "acknowledge-started-wake",
    prepare: [...running, ...delegate("a"), ...parentEnds, ...done("a"), later],
    command: resolve("acknowledge", "a", observed),
  },
  { name: "dispose-running", prepare: [...running, ...delegate("a"), later], command: resolve("dispose") },
  { name: "dispose-pending", prepare: [...running, ...delegate("a"), ...done("a"), later], command: resolve("dispose") },
  { name: "dispose-unknown-task", prepare: running, command: resolve("dispose", "z") },

  {
    name: "accept-wake",
    prepare: [...running, ...delegate("a"), ...parentEnds, ...done("a"), later],
    command: wake(3, "eb0c8710-ce93-4a66-a7a4-438c4bb1eece"),
  },
  {
    // The second task ended meanwhile, so it needs a wake of its own.
    name: "accept-wake-next",
    prepare: [...running, ...delegate("a"), ...delegate("b"), ...parentEnds, ...done("a"), ...done("b"), later],
    command: wake(3, "8478dfa5-4dc9-4a11-8643-f5bef8200b7d"),
  },
  { name: "accept-other-message", prepare: [...running, later], command: { ...wake(1, ""), messageId: "message:1" } },
]);
