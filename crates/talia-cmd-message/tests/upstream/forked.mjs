// The first message of a forked thread or a side chat, those after it, and the
// first message after a merge back.
import {
  agent, auto, codex, finished, message, other, restarts, run, running, sonnet, thread, threadId,
} from "./cases.mjs";
import { accounts, busyTurn, home, imported, sharing } from "./switched.mjs";

const forkId = "thread:fork";
const point = (n) => ({ type: "run", runId: run(n) });
const forkOf = (over = {}) => ({
  dispatch: {
    type: "thread.fork",
    commandId: `command:fork:${over.targetThreadId ?? forkId}`,
    sourceThreadId: threadId,
    targetThreadId: forkId,
    sourcePoint: { type: "latest_stable" },
    createdBy: "user",
    creationSource: "web",
    ...over,
  },
});
const sideChat = (over = {}) => forkOf({ sideChat: true, title: "Side chat", ...over });
const mergeBack = (over = {}) => ({
  dispatch: {
    type: "thread.merge_back",
    commandId: `command:merge:${over.sourceThreadId ?? forkId}`,
    sourceThreadId: forkId,
    targetThreadId: threadId,
    sourcePoint: { type: "latest_stable" },
    createdBy: "user",
    creationSource: "web",
    ...over,
  },
});
/** The same steps in another thread. */
const inThread = (id, steps) =>
  JSON.parse(
    JSON.stringify(steps)
      .replaceAll(threadId, id)
      .replaceAll(encodeURIComponent(threadId), encodeURIComponent(id)),
  );
const inFork = (steps) => inThread(forkId, steps);
/** The n-th message, sent to the fork. Its numbers go on from the source's. */
const toFork = (n, over) => inFork(message(n, { ...auto, ...over }));
const onHome = { modelSelection: home };
const failed = (n, over) => [
  ...running(n, over),
  { emit: ["turnFailed", threadId, { message: "It broke", class: "unknown" }] },
  { work: true },
  { advance: 1000 },
];
const cannot = (threads) => ({ claudeAgent: { capabilities: { threads } } });
const later = { advance: 1000 };
const two = [...thread, ...finished(1), ...finished(2)];

const forks = [
  { name: "fork-head", prepare: [...two, forkOf(), later], command: toFork(3) },
  { name: "fork-turn", prepare: [...two, forkOf({ sourcePoint: point(1) }), later], command: toFork(3) },
  {
    name: "fork-turn-model",
    prepare: [...two, forkOf({ sourcePoint: point(1) }), later],
    command: toFork(3, { modelSelection: sonnet }),
  },
  {
    name: "fork-turn-cannot",
    providers: cannot({ canForkFromTurn: false }),
    prepare: [...thread, ...busyTurn(1), ...finished(2), forkOf({ sourcePoint: point(1) }), later],
    command: toFork(3),
  },
  {
    name: "fork-head-cannot",
    providers: cannot({ canForkThread: false }),
    prepare: [...two, forkOf(), later],
    command: toFork(3),
  },
  {
    name: "fork-account",
    providers: accounts(),
    prepare: [...thread, ...busyTurn(1), ...finished(2), forkOf({ sourcePoint: point(1) }), later],
    command: toFork(3, onHome),
  },
  {
    name: "fork-shared-home",
    providers: sharing(),
    prepare: [...two, forkOf(), later],
    command: toFork(3, onHome),
  },
  {
    name: "fork-other-agent",
    providers: { claudeAgent: {}, codex: {} },
    prepare: [...two, forkOf(), later],
    command: toFork(3, { ...agent, modelSelection: codex }),
  },
  { name: "fork-failed", prepare: [...thread, ...finished(1), ...failed(2), forkOf({ sourcePoint: point(2) }), later], command: toFork(3) },
  {
    name: "fork-busy-source",
    prepare: [...thread, ...finished(1), forkOf(), ...running(2)],
    command: toFork(3),
  },
  {
    name: "fork-busy-source-cannot",
    providers: cannot({ canForkWhileSourceRunning: false }),
    prepare: [...thread, ...finished(1), forkOf(), ...running(2)],
    command: toFork(3),
  },
  {
    name: "fork-source-cleared",
    providers: accounts(),
    prepare: [...thread, ...finished(1), ...finished(2, { freshContext: true }), ...finished(3), forkOf(), later],
    command: toFork(4, onHome),
  },
  {
    name: "fork-imported",
    providers: accounts(),
    prepare: [...thread, ...imported, ...finished(1), forkOf(), later],
    command: toFork(2, onHome),
  },
  {
    name: "fork-not-told",
    providers: accounts({ capabilities: { context: { canConsumeHandoffSummaries: false } } }),
    prepare: [...two, forkOf(), later],
    command: toFork(3, onHome),
  },
  { name: "fork-fresh", prepare: [...two, forkOf(), later], command: toFork(3, { freshContext: true }) },
  {
    name: "fork-fresh-scheduled",
    prepare: [...two, forkOf(), later],
    command: toFork(3, { freshContext: true, scheduledTaskId: "schedule:1" }),
  },
  { name: "fork-second", prepare: [...two, forkOf(), ...inFork(finished(3))], command: toFork(4) },
  {
    name: "fork-second-portable",
    providers: accounts(),
    prepare: [...two, forkOf(), ...inFork(finished(3, onHome))],
    command: toFork(4),
  },
  {
    name: "fork-second-account",
    providers: accounts(),
    prepare: [...two, forkOf({ sourcePoint: point(1) }), ...inFork(finished(3))],
    command: toFork(4, onHome),
  },
  {
    name: "fork-second-queued",
    prepare: [...two, forkOf(), ...inFork(running(3))],
    command: toFork(4, { dispatchMode: { type: "queue_after_active" } }),
  },
  {
    // The run that would have forked the session never started.
    name: "fork-again",
    prepare: [
      ...two,
      forkOf(),
      ...inFork([{ dispatch: message(3, auto) }]),
      ...inFork([other("run.interrupt", { runId: run(1) })]),
      later,
    ],
    command: toFork(4),
  },
  {
    name: "fork-again-account",
    providers: accounts(),
    prepare: [
      ...two,
      forkOf(),
      ...inFork([{ dispatch: message(3, auto) }]),
      ...inFork([other("run.interrupt", { runId: run(1) })]),
      later,
    ],
    command: toFork(4, onHome),
  },
  {
    name: "fork-of-fork",
    prepare: [
      ...two,
      forkOf({ sourcePoint: point(1) }),
      ...inFork(finished(3)),
      forkOf({ sourceThreadId: forkId, targetThreadId: "thread:fork:2" }),
      later,
    ],
    command: inThread("thread:fork:2", message(4, auto)),
  },
  {
    name: "fork-of-fork-account",
    providers: accounts(),
    prepare: [
      ...two,
      forkOf({ sourcePoint: point(1) }),
      ...inFork(finished(3)),
      forkOf({ sourceThreadId: forkId, targetThreadId: "thread:fork:2" }),
      later,
    ],
    command: inThread("thread:fork:2", message(4, { ...auto, ...onHome })),
  },
  {
    // The source is gone; its fork can still be told.
    name: "fork-source-deleted",
    providers: accounts(),
    prepare: [...two, forkOf(), later, other("thread.delete")],
    command: toFork(3, onHome),
  },
];

const sides = [
  { name: "side-first", prepare: [...two, sideChat(), later], command: toFork(3) },
  {
    name: "side-parent-went-on",
    prepare: [...thread, ...finished(1), sideChat(), ...busyTurn(2), ...running(3)],
    command: toFork(4),
  },
  {
    name: "side-early",
    prepare: [...thread, ...running(1), { emit: ["assistantMessage", threadId, "Working"] }, sideChat()],
    command: toFork(2),
  },
  {
    name: "side-early-imported",
    prepare: [...thread, ...imported, ...running(1), sideChat()],
    command: toFork(2, { modelSelection: sonnet }),
  },
  {
    name: "side-early-in-fork",
    prepare: [
      ...thread,
      ...busyTurn(1),
      forkOf(),
      ...inFork(running(2)),
      sideChat({ sourceThreadId: forkId, targetThreadId: "thread:side" }),
    ],
    command: inThread("thread:side", message(3, auto)),
  },
  {
    name: "side-long",
    prepare: [
      ...thread,
      ...finished(1),
      sideChat(),
      ...[...Array(24).keys()].flatMap((n) => finished(n + 2, { text: `${n} ${"é".repeat(300)}` })),
    ],
    command: toFork(40),
  },
  {
    name: "side-account",
    providers: accounts(),
    prepare: [...two, sideChat(), later],
    command: toFork(3, onHome),
  },
  { name: "side-second", prepare: [...two, sideChat(), ...inFork(finished(3))], command: toFork(4) },
];

const merges = [
  { name: "merge-back", prepare: [...two, forkOf(), ...inFork(busyTurn(3)), mergeBack(), later], command: message(4, auto) },
  {
    name: "merge-back-twice",
    prepare: [...two, forkOf(), ...inFork(finished(3)), mergeBack(), ...inFork(finished(4)), mergeBack({ commandId: "command:merge:2" }), later],
    command: message(5, { ...auto, modelSelection: sonnet }),
  },
  {
    name: "merge-back-account",
    providers: accounts(),
    prepare: [...two, forkOf(), ...inFork(finished(3)), mergeBack(), later],
    command: message(4, { ...auto, ...onHome }),
  },
  {
    name: "merge-back-shared-home",
    providers: sharing(),
    prepare: [...two, forkOf(), ...inFork(finished(3)), mergeBack(), later],
    command: message(4, { ...auto, ...onHome }),
  },
  {
    name: "merge-back-cleared",
    prepare: [...two, forkOf(), ...inFork(finished(3)), ...inFork(finished(4, { freshContext: true })), mergeBack(), later],
    command: message(5, auto),
  },
  {
    name: "merge-back-fresh",
    prepare: [...two, forkOf(), ...inFork(finished(3)), mergeBack(), later],
    command: message(4, { ...auto, freshContext: true }),
  },
  {
    name: "merge-back-no-delta",
    providers: { claudeAgent: { capabilities: { context: { supportsDeltaHandoff: false } } } },
    prepare: [...two, forkOf(), ...inFork(finished(3)), mergeBack(), later],
    command: message(4, auto),
  },
  {
    name: "merge-back-into-fork",
    // A fork that has not started yet is given both.
    prepare: [
      ...two,
      forkOf(),
      forkOf({ sourceThreadId: threadId, targetThreadId: "thread:fork:2" }),
      ...inFork(finished(3)),
      mergeBack(),
      { sql: `UPDATE orchestration_v2_projection_threads SET thread_id = thread_id` },
      later,
    ],
    command: message(4, { ...auto, dispatchMode: { type: "queue_after_active" } }),
  },
];

export { forkOf, inFork, mergeBack, sideChat, toFork };
export default [...forks, ...sides, ...merges];
