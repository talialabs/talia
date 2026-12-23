// A child's run ends: its parent's task gets the result, and the parent is
// woken or not. The orchestrator does this by itself, so the cases are watched.
import { cases, child, delegate, finish, message, parent, running } from "./threads.mjs";

const later = { advance: 1000 };
/** The child's agent ends its turn, having said this. */
const says = (name, text = `Did ${name}`) => ({ emit: ["assistantMessage", child(name), text] });
const ends = (name) => [{ emit: ["turnCompleted", child(name)] }];
const worker = (name, status) => ({
  emit: ["nativeChild", child(name), { child: "thread:native-child", status, nativeTaskId: "native:1" }],
});
const parentEnds = finish(parent, "Waiting for the task");
/** The parent works on something else, so a wake waits in the queue. */
const parentBusy = [...parentEnds, { dispatch: message(2) }, { work: true }, { emit: ["turnRunning", parent] }];

export default cases([
  // The parent's turn still runs: its end will send the wake.
  { name: "complete-parent-running", prepare: [...running, ...delegate("a"), says("a"), later], watch: ends("a") },
  {
    name: "complete-always",
    prepare: [...running, ...delegate("a", { completionWake: "always" }), says("a"), later],
    watch: ends("a"),
  },
  {
    name: "complete-parent-ended",
    prepare: [...running, ...delegate("a"), ...parentEnds, says("a"), later],
    watch: ends("a"),
  },
  {
    // A background compaction is being made of the child's session, which so stays.
    name: "complete-with-a-copy",
    prepare: [...running, ...delegate("a"), says("a"), later, { holdCompaction: child("a") }],
    watch: ends("a"),
  },
  { name: "complete-silent", prepare: [...running, ...delegate("a"), ...parentEnds, later], watch: ends("a") },
  {
    name: "complete-failed",
    prepare: [...running, ...delegate("a"), ...parentEnds, says("a"), later],
    watch: [{ emit: ["turnFailed", child("a"), { message: "It broke" }] }],
  },
  {
    // The wake for the first has started, so the second waits for its end.
    name: "complete-second",
    prepare: [...running, ...delegate("a"), ...delegate("b"), ...parentEnds, says("a"), ...ends("a"), says("b"), later],
    watch: ends("b"),
  },
  {
    name: "complete-behind-run",
    prepare: [...running, ...delegate("a"), ...parentBusy, says("a"), later],
    watch: ends("a"),
  },
  {
    // The wake for the first is still queued and names both from now on.
    name: "complete-joins-wake",
    prepare: [
      ...running,
      ...delegate("a"),
      ...delegate("b", { title: "Second" }),
      ...parentBusy,
      says("a"),
      ...ends("a"),
      { work: true },
      says("b"),
      later,
    ],
    watch: ends("b"),
  },
  {
    // The child waits for its own subagent.
    name: "complete-working-child",
    prepare: [...running, ...delegate("a"), ...parentEnds, worker("a", "running"), says("a"), later],
    watch: ends("a"),
  },
  {
    name: "complete-child-worker-ends",
    prepare: [...running, ...delegate("a"), ...parentEnds, worker("a", "running"), says("a"), ...ends("a"), { work: true }, later],
    watch: [worker("a", "completed")],
  },
  {
    name: "complete-archived-parent",
    prepare: [
      ...running,
      ...delegate("a"),
      ...parentEnds,
      { sql: `UPDATE orchestration_v2_projection_threads SET
          payload_json = json_set(payload_json, '$.archivedAt', '1970-01-01T00:00:00.000Z'), archived_at = '1970-01-01T00:00:00.000Z'
          WHERE thread_id = '${parent}'` },
      says("a"),
      later,
    ],
    watch: ends("a"),
  },
]);
