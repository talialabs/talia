// The turn that answers a wake ends, or never starts, or drops the wake unread:
// what becomes of the tasks it named.
import { cases, child, delegate, finish, message, parent, providers, root, run, running } from "./threads.mjs";

const later = { advance: 1000 };
const always = { completionWake: "always" };
/** The child has done its task, and its capture is stored. */
const done = (name) => [
  { emit: ["assistantMessage", child(name), `Did ${name}`] },
  { emit: ["turnCompleted", child(name)] },
  { work: true },
];
const parentEnds = finish(parent, "Waiting for the task");
const works = { emit: ["turnRunning", parent] };
/** The parent has ended, and these tasks work on. */
const waiting = (...names) => [...running, ...names.flatMap((name) => delegate(name, always)), ...parentEnds];
/** The wake for `a` is being answered. */
const woken = (...others) => [...waiting("a", ...others), ...done("a"), works];
const ends = [{ emit: ["turnCompleted", parent] }, { work: true }];
const fails = (input) => [{ emit: ["turnFailed", parent, input] }, { work: true }];
/** The agent took the prompt and lost it before its model saw it. */
const drops = [{ emit: ["turnInterrupted", parent, { promptDropped: true }] }, { work: true }];
/** The wake for `a`, dropped once, is on its way again: its turn has not started. */
const again = [...woken(), ...drops, { advance: 5000 }];
/** That turn ends without having started. */
const never = (status) => ({
  run: [parent, run(parent, 3), { status, completedAt: "1970-01-01T00:00:05.000Z" }],
});
const limit = {
  type: "turn-item.updated",
  threadId: parent,
  runId: run(parent, 3),
  payload: {
    id: "turn-item:limit",
    threadId: parent,
    runId: run(parent, 3),
    nodeId: root(run(parent, 3)),
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 0,
    status: "failed",
    title: "Provider error",
    startedAt: "1970-01-01T00:00:05.000Z",
    completedAt: "1970-01-01T00:00:05.000Z",
    updatedAt: "1970-01-01T00:00:05.000Z",
    type: "error",
    failure: { class: "usage_limit", message: "Limit reached", code: null, retryable: false },
  },
};

/** An agent that takes a message by starting its turn again. */
const restarts = {
  providers: {
    ...providers,
    claudeAgent: { capabilities: { turns: { supportsActiveSteering: false, supportsSteeringByInterruptRestart: true } } },
  },
};
const restart = message(2, { dispatchMode: { type: "restart_active", targetRunId: run(parent, 2) } });

// The parent works on something else and takes messages into its turn.
const reports = { providers: { ...providers, claudeAgent: { reportsSteerAcceptance: true } } };
const busy = (...names) => [
  ...waiting(...names),
  { dispatch: message(2) },
  { work: true },
  works,
];
const steer = (status) => ({ emit: ["steerUpdated", parent, { status }] });
const interrupt = {
  dispatch: { type: "run.interrupt", commandId: "command:interrupt", threadId: parent, runId: run(parent, 2) },
};

export default cases([
  { name: "settle-delivered", prepare: [...woken(), later], watch: ends },
  // The second has ended meanwhile: it gets the next wake.
  { name: "settle-next", prepare: [...woken("b"), ...done("b"), later], watch: ends },
  { name: "settle-next-of-two", prepare: [...woken("b", "c"), ...done("b"), ...done("c"), later], watch: ends },
  // The agent has read the result, so asking again would repeat it.
  { name: "settle-failed", prepare: [...woken(), later], watch: fails({ message: "It broke" }) },
  { name: "settle-failed-next", prepare: [...woken("b"), ...done("b"), later], watch: fails({ message: "It broke" }) },

  // The agent never got the prompt: the same wake again, five seconds later.
  { name: "settle-dropped", prepare: [...woken(), later], watch: drops },
  { name: "settle-dropped-again", prepare: [...woken(), later], watch: [...drops, { advance: 5000 }] },
  {
    name: "settle-dropped-twice",
    prepare: [...woken(), ...drops, { advance: 5000 }, { work: true }, works, later],
    watch: drops,
  },
  {
    // After that the parent does not get it any more.
    name: "settle-dropped-thrice",
    prepare: [...woken(), ...drops, { advance: 5000 }, { work: true }, works, ...drops, { advance: 30_000 }, { work: true }, works, later],
    watch: drops,
  },
  // The one that ended meanwhile goes with it, and waits as long.
  { name: "settle-dropped-next", prepare: [...woken("b"), ...done("b"), later], watch: drops },
  { name: "settle-refused", prepare: [...again, { refuse: [parent, "no agent"] }], watch: [{ work: true }] },
  // Such a start fails however often it is tried.
  { name: "settle-refused-limit", prepare: [...again, { events: [limit] }], watch: [never("failed")] },
  // Nobody asked to stop it, so the parent still waits for the result.
  { name: "settle-cancelled", prepare: again, watch: [never("cancelled")] },
  // Stop ends the wait for it.
  {
    name: "settle-dropped-stopped",
    prepare: [...woken("b"), ...done("b"), later, interrupt],
    watch: drops,
  },

  // The turn starts again with a message of the user. It has read the wake.
  { ...restarts, name: "restart-woken", prepare: [...woken(), later], command: restart },
  { ...restarts, name: "restart-woken-next", prepare: [...woken("b"), ...done("b"), later], command: restart },
  { ...restarts, name: "restart-other", prepare: [...busy("a"), later], command: { ...restart, commandId: "command:message:3", messageId: "message:3" } },

  // The wake joined a running turn and the agent dropped it unread.
  { ...reports, name: "unread-accepted", prepare: [...busy("a"), ...done("a"), later], watch: [steer("cancelled"), ...ends] },
  { ...reports, name: "unread-pending", prepare: [...busy("a"), ...done("a"), later], watch: ends },
  { ...reports, name: "unread-read", prepare: [...busy("a"), ...done("a"), later, steer("completed")], watch: ends },
  { ...reports, name: "unread-of-two", prepare: [...busy("a", "b"), ...done("a"), ...done("b"), later], watch: [steer("cancelled"), ...ends] },
  { ...reports, name: "unread-stopped", prepare: [...busy("a"), ...done("a"), later, interrupt], watch: drops },
]);
