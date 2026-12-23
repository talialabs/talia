// `thread.stop`, the web app's Stop: it names no run.
import {
  approval,
  backgroundTasks,
  create,
  finished,
  item,
  message,
  project,
  question,
  running,
  sessionGone,
  starting,
  stop,
  threadId,
} from "./threads.mjs";

const command = {
  id: "item:command",
  type: "command_execution",
  status: "running",
  input: "sleep 100",
};

const queued = [
  ...running,
  { dispatch: message(2, { dispatchMode: { type: "queue_after_active" } }) },
];

/** A second message queued while the first run is in each state before a running turn. */
const later = { dispatch: message(2, { dispatchMode: { type: "queue_after_active" } }) };
const preparing = [
  project,
  create,
  {
    dispatch: message(1, {
      dispatchMode: { type: "defer_start", workspaceStrategy: { type: "worktree", baseRef: "main" } },
    }),
  },
];

const child = "thread:native-child";
const worker = (status) => ({ emit: ["nativeChild", threadId, { child, status }] });

/**
 * A task of the app's own that has reported, which Stop still has to reach. One
 * that has not is also disposed of, which is the delegation crate's part.
 */
const delegated = [
  ...running,
  worker("completed"),
  {
    sql: `UPDATE orchestration_v2_projection_subagents
      SET payload_json = json_set(payload_json, '$.origin', 'app_owned',
        '$.completionDelivery', json('{"state":"delivered","observedByRunId":null}'))`,
  },
];

const cannotInterrupt = {
  claudeAgent: { capabilities: { turns: { supportsInterrupt: false } } },
};

export default [
  { name: "stop-running", prepare: [...running, { advance: 1000 }], command: stop() },
  {
    name: "stop-reason",
    prepare: [...running, { advance: 1000 }],
    command: stop({ reason: "Changed my mind" }),
  },
  { name: "stop-starting", prepare: starting, command: stop() },
  { name: "stop-before-turn", prepare: [...starting, { work: true }], command: stop() },
  { name: "stop-approval", prepare: [...running, ...approval()], command: stop() },
  { name: "stop-question", prepare: [...running, ...question()], command: stop() },
  { name: "stop-queued", prepare: queued, command: stop() },
  { name: "stop-queued-preparing", prepare: [...preparing, later], command: stop() },
  { name: "stop-queued-starting", prepare: [...starting, later], command: stop() },
  { name: "stop-queued-before-turn", prepare: [...starting, later, { work: true }], command: stop() },
  { name: "stop-empty-thread", prepare: [project, create], command: stop() },
  { name: "stop-finished", prepare: [...finished, { advance: 1000 }], command: stop() },
  {
    name: "stop-twice",
    prepare: [...running, { dispatch: stop({ commandId: "command:first" }) }],
    command: stop(),
  },
  { name: "stop-dead-session", prepare: [...running, sessionGone], command: stop() },
  {
    name: "stop-background",
    prepare: [...finished, backgroundTasks],
    command: stop(),
  },
  {
    name: "stop-background-command",
    prepare: [...running, item(command), { emit: ["turnCompleted", threadId] }, { work: true }],
    command: stop(),
  },
  {
    name: "stop-unsupported",
    providers: cannotInterrupt,
    prepare: running,
    command: stop(),
  },
  {
    name: "stop-unsupported-queued",
    providers: cannotInterrupt,
    prepare: queued,
    command: stop(),
  },
  {
    name: "stop-stale-worker",
    prepare: [...running, worker("running"), { emit: ["turnCompleted", threadId] }, { work: true }],
    command: stop(),
  },
  { name: "stop-delegated", prepare: delegated, command: stop({ reason: "Changed my mind" }) },
  { name: "stop-delegated-kept", prepare: delegated, command: stop({ stopDelegatedTasks: false }) },
];
