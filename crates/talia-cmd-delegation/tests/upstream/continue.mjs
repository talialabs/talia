// The server goes on with the turn that its stop cut off: a parent's, and that of a
// child, whose parent hears of the end once.
import { cases, child, delegate, finish, message, parent, run, running } from "./threads.mjs";

const second = { advance: 1000 };
const always = { completionWake: "always" };
const works = (threadId) => ({ emit: ["turnRunning", threadId] });
const waiting = (...names) => [...running, ...names.flatMap((name) => delegate(name, always)), ...finish(parent, "Waiting for the task")];
const restart = [second, { restart: true }, second];
/** The server starts, goes on with a turn, and is stopped again. */
const again = (threadId) => [...restart, { work: 1 }, { work: true }, works(threadId)];
/** The first due effect: `provider-runtime.continue`. */
const goOn = [{ work: 1 }];
const lost = [
  { taskId: "bg:agent", kind: "subagent", description: "Look around" },
  { taskId: "bg:shell", kind: "command", description: "pnpm dev" },
];

export default cases([
  { name: "continue-parent", prepare: [...running, ...restart], watch: goOn },
  { name: "continue-child", prepare: [...waiting("a"), ...restart, { recover: true }], watch: goOn },
  // The turn was over and waited for work of its own agent.
  {
    name: "continue-background",
    prepare: [...running, { emit: ["backgroundTasks", parent, lost] }, ...finish(parent), ...restart],
    watch: goOn,
  },
  { name: "continue-turn-and-background", prepare: [...running, { emit: ["backgroundTasks", parent, lost] }, ...restart], watch: goOn },
  { name: "continue-again", prepare: [...running, ...again(parent), ...restart], watch: goOn },
  // Every start of the server ends in its stop: at last the turn stays cut off.
  { name: "continue-loop", prepare: [...running, ...again(parent), ...again(parent), ...again(parent), ...restart], watch: goOn },
  // Then the parent of a child gets what there is.
  {
    name: "continue-child-loop",
    prepare: [...waiting("a"), ...again(child("a")), ...again(child("a")), ...again(child("a")), ...restart, { recover: true }],
    watch: goOn,
  },
  // The user has sent something else since.
  { name: "continue-overtaken", prepare: [...running, ...restart, { dispatch: message(2) }], watch: goOn },
  {
    name: "continue-stopped-child",
    prepare: [
      ...waiting("a"),
      { dispatch: { type: "run.interrupt", commandId: "command:interrupt", threadId: child("a"), runId: run(child("a"), 1) } },
      ...restart,
      { recover: true },
    ],
    watch: goOn,
  },
  // The second child of three goes on, the others had ended.
  {
    name: "continue-one-of-three",
    prepare: [
      ...waiting("a", "b", "c"),
      ...finish(child("a"), "Did a"),
      works(parent),
      ...finish(child("c"), "Did c"),
      ...restart,
      { recover: true },
    ],
    watch: goOn,
  },
]);
