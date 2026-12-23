// `subagent.stop`, the Stop on one subagent: its parent thread is named.
import { create, interrupt, project, run, running, stop as stopThread, threadId } from "./threads.mjs";

const child = "thread:native-child";
const subagentId = `node:native:${child}`;
const worker = (status, extra = {}) => ({ emit: ["nativeChild", threadId, { child, status, ...extra }] });
const native = { nativeTaskId: "task-1" };
const started = [...running, worker("running", native)];

/** The same task as the app would have delegated it, its thread and all. */
const own = (status, extra = "") => [
  ...running,
  worker(status, native),
  { sql: `UPDATE orchestration_v2_projection_subagents SET payload_json = json_set(payload_json, '$.origin', 'app_owned'${extra})` },
];
/** The child's thread says that it was made for this task. */
const forked = {
  sql: `UPDATE orchestration_v2_projection_threads
    SET payload_json = json_set(payload_json, '$.forkedFrom', json('{"type":"node","threadId":"${threadId}","nodeId":"${subagentId}"}'))
    WHERE thread_id = '${child}'`,
};

const stop = (extra = {}) => ({
  type: "subagent.stop",
  commandId: "command:subagent-stop",
  threadId,
  runId: run(1),
  subagentId,
  ...extra,
});

/** A follow-up whose child thread does nothing, and never had a run for it. */
const orphan = own("running");
const held = () => interrupt({ holdQueue: true });
/** The turn that asked is over, so Stop of the thread has nothing to interrupt. */
const afterwards = [...orphan, { emit: ["turnCompleted", threadId] }, { work: true }];
/** The child's thread has moved under another one. */
const moved = [
  ...orphan,
  {
    sql: `UPDATE orchestration_v2_projection_threads SET payload_json = json_set(payload_json, '$.lineage.parentThreadId', 'thread:elsewhere')
      WHERE thread_id = '${child}'`,
  },
];

export default [
  { name: "subagent-stop", prepare: started, command: stop() },
  { name: "subagent-stop-ended", prepare: [...running, worker("completed", native)], command: stop() },
  { name: "subagent-stop-unknown", prepare: started, command: stop({ subagentId: "node:none" }) },
  { name: "subagent-stop-other-run", prepare: started, command: stop({ runId: run(2) }) },
  { name: "subagent-stop-without-task-id", prepare: [...running, worker("running")], command: stop() },
  { name: "subagent-stop-no-thread", prepare: [project, create], command: stop() },
  { name: "subagent-stop-own-orphan", prepare: own("running"), command: stop() },
  { name: "subagent-stop-own-ended", prepare: own("completed"), command: stop() },
  { name: "subagent-stop-own-working", prepare: [...own("running"), forked], command: stop() },
  // Stop of the thread ends a follow-up that nothing would end any more.
  { name: "orphan-interrupt-held", prepare: orphan, command: held() },
  { name: "orphan-interrupt", prepare: orphan, command: interrupt() },
  { name: "orphan-interrupt-working", prepare: [...orphan, forked], command: held() },
  { name: "orphan-interrupt-moved", prepare: moved, command: held() },
  { name: "orphan-stop", prepare: orphan, command: stopThread() },
  { name: "orphan-stop-kept", prepare: orphan, command: stopThread({ stopDelegatedTasks: false }) },
  { name: "orphan-stop-after-the-turn", prepare: afterwards, command: stopThread() },
];
