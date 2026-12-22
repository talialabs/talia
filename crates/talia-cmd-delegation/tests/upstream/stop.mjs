// Stop on the parent: what becomes of the results it waits for.
import { cases, child, delegate, finish, message, parent, request, root, run, running } from "./threads.mjs";

const later = { advance: 1000 };
const done = (name) => [
  { emit: ["assistantMessage", child(name), `Did ${name}`] },
  { emit: ["turnCompleted", child(name)] },
  { work: true },
];
const always = { completionWake: "always" };
const parentEnds = finish(parent, "Waiting for the task");
const works = [{ work: true }, { emit: ["turnRunning", parent] }];
/** The parent has ended and answers something else. */
const parentBusy = [...parentEnds, { dispatch: message(2) }, ...works];
/** The parent has ended, and the wake for `a` is being answered. */
const woken = (rest = []) => [...running, ...delegate("a", always), ...rest, ...parentEnds, ...done("a"), ...works];

const stop = { type: "thread.stop", commandId: "command:stop", threadId: parent };
const interrupt = (ordinal, extra = {}) => ({
  type: "run.interrupt",
  commandId: "command:interrupt",
  threadId: parent,
  runId: run(parent, ordinal),
  ...extra,
});

/** What `threadId`'s first turn hands on. */
const nested = (threadId, name) => ({
  ...request(name),
  parentThreadId: threadId,
  parentRunId: run(threadId, 1),
  parentNodeId: root(run(threadId, 1)),
});
const nest = (threadId, name) => [
  { dispatch: nested(threadId, name) },
  { work: true },
  { emit: ["turnRunning", child(name)] },
];
/** The effects of Stop run: for the parent's turn, though it is over, and for the tasks. */
const work = [{ work: 2 }];

export default cases([
  { name: "parent-stop", prepare: [...running, ...delegate("a"), later], command: stop },
  { name: "parent-stop-two", prepare: [...running, ...delegate("a"), ...delegate("b"), ...done("a"), later], command: stop },
  { name: "parent-stop-queued-wake", prepare: [...running, ...delegate("a"), ...parentBusy, ...done("a"), later], command: stop },
  // The turn that runs has read the result.
  { name: "parent-stop-told", prepare: [...running, ...delegate("a", always), ...parentBusy, ...done("a"), later], command: stop },
  { name: "parent-stop-woken", prepare: [...woken(delegate("b", always)), later], command: stop },
  { name: "parent-interrupt", prepare: [...running, ...delegate("a"), later], command: interrupt(1) },
  { name: "parent-interrupt-hold", prepare: [...running, ...delegate("a"), later], command: interrupt(1, { holdQueue: true }) },
  { name: "parent-interrupt-alone", prepare: [...running, later], command: interrupt(1) },
  // The turn that is stopped did not delegate, and the wake for the one that did waits.
  { name: "parent-interrupt-other", prepare: [...running, ...delegate("a"), ...parentBusy, ...done("a"), later], command: interrupt(2) },
  { name: "parent-interrupt-wake", prepare: [...woken(), later], command: interrupt(2) },
  { name: "parent-interrupt-wake-of-two", prepare: [...woken(delegate("b", always)), later], command: interrupt(2) },
  { name: "parent-interrupt-wake-hold", prepare: [...woken(delegate("b", always)), later], command: interrupt(2, { holdQueue: true }) },

  { name: "stop-children", prepare: [...running, ...delegate("a"), ...delegate("b"), ...done("b"), ...parentEnds, { dispatch: stop }, later], watch: work },
  {
    // The child is done with its own turn and waits for a task of its own.
    name: "stop-grandchild",
    prepare: [...running, ...delegate("a"), ...nest(child("a"), "b"), ...done("a"), ...parentEnds, { dispatch: stop }, later],
    watch: work,
  },
  {
    // The child has started what a follow-up asked for, and more waits behind it.
    name: "stop-followups",
    prepare: [
      ...running,
      ...delegate("a"),
      ...done("a"),
      { dispatch: message(5, { threadId: child("a") }) },
      { work: true },
      { emit: ["turnRunning", child("a")] },
      { dispatch: message(6, { threadId: child("a"), dispatchMode: { type: "queue_after_active" } }) },
      ...parentEnds, { dispatch: stop },
      later,
    ],
    watch: work,
  },
]);
