// The server stops while a child runs, or before the parent has heard of its end,
// and starts again: what the parent still gets.
import { cases, child, delegate, finish, message, parent, providers, run, running, task } from "./threads.mjs";

const later = { advance: 1000 };
const always = { completionWake: "always" };
const at = "1970-01-01T00:00:00.500Z";
/** The settings of a server that carries nothing on by itself after a restart. */
const stays = { settings: { continueThreadsAfterServerUpdate: false } };
const works = { emit: ["turnRunning", parent] };
const parentEnds = finish(parent, "Waiting for the task");
const waiting = (...names) => [...running, ...names.flatMap((name) => delegate(name, always)), ...parentEnds];
const done = (name) => [
  { emit: ["assistantMessage", child(name), `Did ${name}`] },
  { emit: ["turnCompleted", child(name)] },
  { work: true },
];
/** The child has said what it did, and its run is over, but nobody reacted. */
const missed = (name, status = "completed") => [
  { emit: ["assistantMessage", child(name), `Did ${name}`] },
  { run: [child(name), run(child(name), 1), { status, completedAt: at }], unheard: true },
];
const restart = [later, { restart: true }];
const recover = [{ recover: true }];

const wakeMessage = "message:notification:delegated-completion:made-up";
/** The result of `a` is stored and its wake was made, but not sent. */
const unsent = [
  {
    task: [parent, task("a"), { status: "completed", result: "Did a", completedAt: at, completionDelivery: { state: "claimed", observedByRunId: null } }],
    unheard: true,
  },
  {
    run: [
      parent,
      run(parent, 1),
      {
        delegatedCompletion: {
          disposition: "open",
          nextGeneration: 2,
          delivery: { generation: 1, messageId: wakeMessage, taskIds: [task("a")] },
        },
      },
    ],
    unheard: true,
  },
];
/** The wake for `a` is being answered. */
const woken = (...others) => [...waiting("a", ...others), ...done("a"), works];
const answered = (status = "completed") => ({
  run: [parent, run(parent, 2), { status, completedAt: at }],
  unheard: true,
});
const followUp = {
  dispatch: message(5, { threadId: child("a"), text: "And then?" }),
};

export default cases([
  // The child ran. Its run was cut off and is not carried on.
  { ...stays, name: "recover-child-cut", prepare: [...waiting("a"), ...restart], watch: recover },
  { ...stays, name: "recover-children-cut", prepare: [...waiting("a", "b", "c"), ...restart], watch: recover },
  // It will be carried on, so there is no result yet.
  { name: "recover-child-continues", prepare: [...waiting("a"), ...restart], watch: recover },
  // It was not carried on after all.
  {
    name: "recover-child-not-continued",
    prepare: [...waiting("a"), ...restart, ...recover],
    watch: [{ recover: [child("a"), { sourceRunId: run(child("a"), 1) }] }],
  },

  // The child had ended, and the parent was not told.
  { name: "recover-child-ended", prepare: [...waiting("a"), ...missed("a"), ...restart], watch: recover },
  { name: "recover-child-failed", prepare: [...waiting("a"), ...missed("a", "failed"), ...restart], watch: recover },
  { name: "recover-children-ended", prepare: [...waiting("a", "b"), ...missed("a"), ...missed("b"), ...restart], watch: recover },
  // Without a restart: the capture of the child's changes tells the parent again.
  {
    name: "recover-child-captured",
    prepare: [...waiting("a"), ...missed("a"), later],
    watch: [{ recover: [child("a"), { completedRunId: run(child("a"), 1) }] }],
  },
  // The parent has its result already.
  {
    name: "recover-child-told",
    prepare: [...waiting("a"), ...done("a"), later],
    watch: [{ recover: [child("a"), { completedRunId: run(child("a"), 1) }] }],
  },

  // The parent worked on something else.
  {
    ...stays,
    name: "recover-parent-busy",
    prepare: [...waiting("a"), { dispatch: message(2) }, { work: true }, works, ...missed("a"), ...restart],
    watch: recover,
  },
  // The parent's own run was cut off while it waited for nothing yet.
  { ...stays, name: "recover-parent-cut", prepare: [...running, ...delegate("a", always), ...missed("a"), ...restart], watch: recover },
  { name: "recover-parent-continues", prepare: [...running, ...delegate("a", always), ...missed("a"), ...restart], watch: recover },

  // The wake was made and not sent.
  { name: "recover-wake-unsent", prepare: [...waiting("a"), ...missed("a"), ...unsent, ...restart], watch: recover },
  // It was sent, and its turn had not started.
  { ...stays, name: "recover-wake-sent", prepare: [...waiting("a"), ...done("a").slice(0, 2), ...restart], watch: recover },
  // It waits in the queue behind a run that has ended, and the server stopped before
  // it began. The start holds the queue, and only a later turn that completes frees it.
  {
    name: "recover-wake-queued",
    prepare: [...waiting("a"), { dispatch: message(2) }, ...done("a"), works, answered(), ...restart],
    watch: recover,
  },
  // The turn that answers it was cut off.
  { ...stays, name: "recover-wake-cut", prepare: [...woken(), ...restart], watch: recover },
  { ...stays, name: "recover-wake-cut-next", prepare: [...woken("b"), ...done("b"), ...restart], watch: recover },
  { name: "recover-wake-continues", prepare: [...woken("b"), ...done("b"), ...restart], watch: recover },
  // It had ended, and the tasks were not settled.
  { name: "recover-wake-answered", prepare: [...woken("b"), ...done("b"), answered(), ...restart], watch: recover },
  { name: "recover-wake-cancelled", prepare: [...woken(), answered("cancelled"), ...restart], watch: recover },
  {
    name: "recover-wake-captured",
    prepare: [...woken("b"), ...done("b"), answered(), later],
    watch: [{ recover: [parent, { completedRunId: run(parent, 2) }] }],
  },

  // A follow-up to a child that had given its result.
  {
    ...stays,
    name: "recover-followup-cut",
    prepare: [
      ...woken(),
      { emit: ["turnCompleted", parent] },
      { work: true },
      followUp,
      { work: true },
      { emit: ["turnRunning", child("a")] },
      ...restart,
    ],
    watch: recover,
  },
]);
