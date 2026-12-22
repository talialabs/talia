// A message to a child that has given its result: a new task of the parent.
import { cases, child, delegate, finish, message, parent, running } from "./threads.mjs";

const later = { advance: 1000 };
const always = { completionWake: "always" };
const answers = (threadId, text) => [
  { emit: ["assistantMessage", threadId, text] },
  { emit: ["turnCompleted", threadId] },
  { work: true },
];
const works = (threadId) => [{ work: true }, { emit: ["turnRunning", threadId] }];
const reported = [...running, ...delegate("a"), ...answers(child("a"), "Did a")];
const parentEnds = finish(parent, "Waiting for the task");

/** From the parent's agent, as `t3_thread_send` sends it. */
const say = (n, extra = {}) =>
  message(n, {
    threadId: child("a"),
    text: "And now this",
    createdBy: "agent",
    creationSource: "mcp",
    senderThreadId: parent,
    ...extra,
  });
const typed = (n, extra = {}) => message(n, { threadId: child("a"), text: "And now this", ...extra });
const queued = { dispatchMode: { type: "queue_after_active" } };
const stopParent = { dispatch: { type: "thread.stop", commandId: "command:stop", threadId: parent } };

export default cases([
  { name: "followup", prepare: [...reported, later], command: say(5) },
  { name: "followup-user", prepare: [...reported, later], command: typed(5) },
  { name: "followup-parent-ended", prepare: [...reported, ...parentEnds, later], command: say(5) },
  { name: "followup-own", prepare: [...reported, later], command: say(5, { senderThreadId: child("a") }) },
  { name: "followup-server", prepare: [...reported, later], command: say(5, { creationSource: "server" }) },
  { name: "followup-compact", prepare: [...reported, later], command: typed(5, { text: "/compact" }) },
  // The task has not reported yet, so the message belongs to it.
  { name: "followup-early", prepare: [...running, ...delegate("a"), later], command: say(5, queued) },
  // The child works on another follow-up.
  { name: "followup-queued", prepare: [...reported, { dispatch: say(5) }, ...works(child("a")), later], command: say(6, queued) },
  { name: "followup-steer", prepare: [...reported, { dispatch: say(5) }, ...works(child("a")), later], command: say(6) },
  { name: "followup-second", prepare: [...reported, { dispatch: say(5) }, ...works(child("a")), ...answers(child("a"), "Did this"), later], command: say(6) },
  // Stop dropped what was owed; the answer to this is owed again.
  {
    name: "followup-after-stop",
    prepare: [...running, ...delegate("b"), ...delegate("a"), ...answers(child("a"), "Did a"), stopParent, later],
    command: say(5),
  },
  // The parent hears of the answer.
  {
    name: "followup-answered",
    prepare: [...running, ...delegate("a", always), ...answers(child("a"), "Did a"), { dispatch: say(5) }, ...works(child("a")), later],
    // Without the capture, which is not this crate's.
    watch: answers(child("a"), "Did this").slice(0, 2),
  },
]);
