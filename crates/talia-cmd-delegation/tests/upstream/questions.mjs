// A child asks a question, which its parent's agent can answer: what the reactor to
// questions of delegated tasks makes of one event.
import { cases, child, delegate, finish, message, parent, run, running } from "./threads.mjs";

const later = { advance: 1000 };
const always = { completionWake: "always" };
const waits = { completionWake: "settled_only" };
const asks = (name = "a", extra = {}) => ({ emit: ["userInputRequest", child(name), { id: `request:${name}`, ...extra }] });
const asked = [{ hear: "runtime-request.updated" }];
const parentEnds = finish(parent, "Waiting for the task");
/** The user's next message is on its way to the agent, so a wake waits in the queue. */
const parentStarts = [...parentEnds, { dispatch: message(2) }];
/** The question was answered: nobody waits any more. */
const answered = { sql: `UPDATE orchestration_v2_projection_runtime_requests SET
  payload_json = json_set(payload_json, '$.status', 'resolved'), status = 'resolved'` };
const closes = {
  events: [
    {
      type: "runtime-request.updated",
      threadId: child("a"),
      payload: {
        id: "request:a",
        nodeId: "node:gone",
        providerTurnId: null,
        nativeRequestRef: null,
        kind: "user_input",
        status: "resolved",
        responseCapability: { type: "live", providerSessionId: "provider-session:gone" },
        createdAt: "1970-01-01T00:00:00.000Z",
        resolvedAt: "1970-01-01T00:00:02.000Z",
      },
    },
  ],
};
const queuedWake = [...running, ...delegate("a"), ...parentStarts, asks(), ...asked, later];

export default cases([
  { name: "question-parent-ended", prepare: [...running, ...delegate("a", { title: "Count the files" }), ...parentEnds, asks(), later], watch: asked },
  // The call that waits for the task returns the question.
  { name: "question-parent-waits", prepare: [...running, ...delegate("a", waits), asks(), later], watch: asked },
  { name: "question-always", prepare: [...running, ...delegate("a", always), asks(), later], watch: asked },
  {
    name: "question-parent-works",
    prepare: [...running, ...delegate("a"), ...parentStarts, { work: true }, { emit: ["turnRunning", parent] }, asks(), later],
    watch: asked,
  },
  { name: "question-parent-starts", prepare: [...running, ...delegate("a"), ...parentStarts, asks(), later], watch: asked },
  // The child goes on working and takes the answer as a message.
  { name: "question-message", prepare: [...running, ...delegate("a"), asks("a", { responseMode: "message" }), later], watch: asked },
  { name: "question-twice", log: true, prepare: [...running, ...delegate("a"), ...parentEnds, asks(), ...asked, later], watch: asked },
  {
    name: "question-archived",
    prepare: [
      ...running,
      ...delegate("a"),
      ...parentEnds,
      { sql: `UPDATE orchestration_v2_projection_threads SET
          payload_json = json_set(payload_json, '$.archivedAt', '1970-01-01T00:00:00.000Z'), archived_at = '1970-01-01T00:00:00.000Z'
          WHERE thread_id = '${parent}'` },
      asks(),
      later,
    ],
    watch: asked,
  },
  // The parent's turn ends while a child it did not wait for asks.
  {
    name: "question-parent-ends",
    prepare: [...running, ...delegate("a", waits), ...delegate("b", waits), asks("a"), asks("b"), ...parentEnds, later],
    watch: [{ hear: "run.updated" }],
  },
  // The question is closed before the parent could read of it.
  { name: "question-closed", prepare: [...queuedWake, closes, later], watch: asked },
  {
    name: "question-task-ends",
    prepare: [...queuedWake, ...finish(child("a")), later],
    watch: [{ hear: "subagent.updated" }],
  },
  // Nobody withdrew the wake: it does not start.
  {
    name: "question-stale-in-queue",
    prepare: [
      ...queuedWake,
      { run: [parent, run(parent, 2), { status: "interrupted", completedAt: "1970-01-01T00:00:01.000Z" }], unheard: true },
      { run: [parent, run(parent, 3), { queueHeld: true }], unheard: true },
      answered,
      later,
    ],
    watch: [{ dispatch: { type: "queue.resume", commandId: "command:resume", threadId: parent } }],
  },
]);
