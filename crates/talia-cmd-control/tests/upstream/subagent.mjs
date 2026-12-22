// `subagent.stop`, the Stop on one subagent: its parent thread is named.
import { create, project, run, running, threadId } from "./threads.mjs";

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
];
