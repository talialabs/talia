// `checkpoint.rollback` and `checkpoint.rollback.fail`, decided by upstream's
// orchestrator through `tools/upstream-decide`. `record.sh` beside this runs it.
import {
  TABLES,
  TREE,
  base,
  checkpoint,
  checkpointId,
  create,
  into,
  isolated,
  keep,
  rollback,
  running,
  scopeId,
  set,
  status,
  text,
  threadId,
  turn,
} from "./threads.mjs";

/** What upstream says about a thread's folder with these other threads around. */
const beside = (name, steps, path = TREE) => ({
  name: `folder-${name}`,
  prepare: [...(steps[0]?.project ? [] : base), ...steps, ...into(path)],
  command: rollback(),
});
const other = "thread:other";
const peer = (...steps) => [create(other), ...steps, ...into(TREE, other)];
const lineage = (id, value) => [
  set("threads", `thread_id = '${id}'`, { lineage: `json('${JSON.stringify(value)}')` }),
];
const side = lineage(other, {
  parentThreadId: threadId,
  relationshipToParent: "fork",
  rootThreadId: threadId,
  sideChat: true,
});
const command = {
  id: "item:command",
  type: "command_execution",
  status: "completed",
  input: "touch file",
};

/** The first turn of a thread with a subagent of the provider, then the end of the turn. */
const native = (end, ...after) => [
  { project: "project:p" },
  create(threadId),
  ...running(1),
  { emit: ["nativeChild", threadId, { child: "thread:child", status: "running" }] },
  ...(end === "running"
    ? []
    : [{ emit: ["nativeChild", threadId, { child: "thread:child", status: end }] }]),
  ...after,
  ...turn(1).slice(4),
  ...turn(2),
];
const fromTask = (id = "thread:child", node = "node:native:thread:child") =>
  set("threads", `thread_id = '${id}'`, {
    forkedFrom: `json('{"type":"node","nodeId":"${node}"}')`,
  });
const child = (name, prepare, ...more) => ({
  name: `child-${name}`,
  prepare: [...prepare, fromTask(), ...more, ...into(TREE, "thread:child"), ...into(TREE)],
  command: rollback(),
});
/** A subagent the server started as a thread of its own, with one run. */
const owned = (end, status) => [
  ...native("completed"),
  create(other),
  ...turn(1, other, end),
  ...lineage(other, {
    parentThreadId: threadId,
    relationshipToParent: "subagent",
    rootThreadId: threadId,
  }),
  fromTask(other),
  {
    sql: `UPDATE ${TABLES}_subagents SET status = '${status}', payload_json =
      json_set(payload_json, '$.origin', 'app_owned', '$.status', '${status}',
        '$.childThreadId', '${other}')`,
  },
  ...into(TREE, other),
];
const tasks = (where) =>
  set("provider_threads", where, {
    pendingBackgroundTasks: `json('[{"taskId":"task:1","kind":"background_task","description":"Watching"}]')`,
  });

const API = "/worktrees/task/api";
const apiScope = `checkpoint-scope:thread:${encodeURIComponent(threadId)}:name:repository%3A%2Fapi`;
/**
 * The thread in the project folder of a task folder, which has a repository
 * `api` beside it, with these checkpoints of it: `[ordinal, status, of a run?]`.
 */
const inTask = (projectIsWorktree, recorded = []) => [
  ...base,
  ...into(text("/worktrees/task/shop")),
  {
    sql: `INSERT INTO task_folders (root, real_root, project_id, project_root, anchor, project_path,
        project_is_worktree, repositories_json, created_at)
      VALUES ('/worktrees/task', '/worktrees/task', 'project:p', '/shop', '/shop', '/worktrees/task/shop',
        ${projectIsWorktree ? 1 : 0}, '[{"name":"api","repositoryPath":"/api","worktreePath":"${API}"}]',
        '1970-01-01T00:00:00.000Z')`,
  },
  {
    sql: `INSERT INTO ${TABLES}_checkpoint_scopes
      SELECT '${apiScope}', thread_id, run_id, node_id, scope_id, provider_thread_id, 'manual', 1, 0, created_at,
        json_set(payload_json, '$.id', '${apiScope}', '$.parentScopeId', scope_id, '$.kind', 'manual',
          '$.cwd', '${API}', '$.label', 'api', '$.repositoryPath', '/api')
      FROM ${TABLES}_checkpoint_scopes WHERE scope_id = '${scopeId}'`,
  },
  ...recorded.map(([n, value, ofRun]) => {
    const id = `checkpoint:api:${n}`;
    const run = ofRun ? "json_extract(payload_json, '$.runId')" : "NULL";
    return {
      sql: `INSERT INTO ${TABLES}_checkpoints
        SELECT '${id}', thread_id, '${apiScope}', ${run}, node_id, NULL, ordinal_within_scope, NULL, '${value}', captured_at,
          json_set(payload_json, '$.id', '${id}', '$.scopeId', '${apiScope}', '$.status', '${value}',
            '$.runId', ${run}, '$.appRunOrdinal', NULL)
        FROM ${TABLES}_checkpoints WHERE checkpoint_id = '${checkpointId(n)}'`,
    };
  }),
];
const task = (name, prepare, extra = {}) => ({
  name: `task-folder-${name}`,
  tables: ["task_folders"],
  prepare,
  command: rollback(extra),
});

export default [
  { name: "restores-files", prepare: isolated, command: rollback() },
  { name: "restores-files-said", prepare: isolated, command: rollback({ restoreFiles: true }) },
  { name: "keeps-files", prepare: base, command: rollback(keep) },
  { name: "to-the-start", prepare: isolated, command: rollback({ checkpointId: checkpointId(0) }) },
  { name: "to-the-last", prepare: isolated, command: rollback({ checkpointId: checkpointId(2) }) },
  {
    name: "after-a-failed-one",
    prepare: [
      ...isolated,
      set("threads", "1 = 1", {
        rollbackRequestId: text("command:before"),
        rollbackFailure: `json('{"requestId":"command:before","message":"No."}')`,
      }),
    ],
    command: rollback(),
  },
  { name: "without-a-worktree", prepare: base, command: rollback() },
  {
    name: "deleted",
    prepare: [...isolated, { dispatch: { type: "thread.delete", commandId: "command:delete", threadId } }],
    command: rollback(),
  },
  {
    name: "archived",
    prepare: [...isolated, { dispatch: { type: "thread.archive", commandId: "command:archive", threadId } }],
    command: rollback(),
  },
  {
    name: "no-provider-thread",
    prepare: [{ project: "project:p" }, create(threadId)],
    command: rollback(),
  },
  {
    name: "no-session",
    prepare: [...isolated, set("provider_threads", "1 = 1", { providerSessionId: "null" })],
    command: rollback(),
  },
  {
    name: "no-such-instance",
    prepare: [...isolated, set("threads", "1 = 1", { "modelSelection.instanceId": text("gone") })],
    command: rollback(),
  },
  {
    name: "not-supported",
    providers: { claudeAgent: { capabilities: { threads: { canRollbackThread: false } } } },
    prepare: isolated,
    command: rollback(),
  },
  { name: "no-checkpoint", prepare: isolated, command: rollback({ checkpointId: "checkpoint:none" }) },
  { name: "other-scope", prepare: isolated, command: rollback({ scopeId: "checkpoint-scope:none" }) },
  {
    name: "scope-gone",
    prepare: [...isolated, { sql: `DELETE FROM ${TABLES}_checkpoint_scopes` }],
    command: rollback(),
  },
  {
    name: "scope-of-a-repository",
    prepare: [...isolated, set("checkpoint_scopes", "1 = 1", { repositoryPath: text("lib") })],
    command: rollback(),
  },
  ...["stale", "missing", "error"].flatMap((value) =>
    [{}, keep].map((extra) => ({
      name: `checkpoint-${value}${extra === keep ? "-kept-files" : ""}`,
      prepare: [...isolated, status(1, value)],
      command: rollback(extra),
    })),
  ),
  ...[{}, keep].map((extra) => ({
    // As after a run without a checkpoint: the baseline belongs to no run.
    name: `baseline-between-runs${extra === keep ? "-kept-files" : ""}`,
    prepare: [...isolated, checkpoint(1, { appRunOrdinal: "null", runId: "null" }, "app_run_ordinal = NULL, run_id = NULL,")],
    command: rollback(extra),
  })),
  task("ready", inTask(true, [[1, "ready"], [2, "ready", true]])),
  task("missing", [...inTask(true, [[1, "ready"], [2, "ready", true]]), status(1, "missing")]),
  task("linked", [...inTask(false, [[1, "ready"], [2, "ready", true]]), status(1, "missing")]),
  task("linked-error", [...inTask(false, [[1, "ready"], [2, "ready", true]]), status(1, "error")]),
  task("linked-own-run", [...inTask(false, [[1, "ready", true]]), status(1, "missing")]),
  task("linked-later-run-only", [...inTask(false, [[2, "ready", true]]), status(1, "missing")]),
  task("linked-later-baseline", [...inTask(false, [[2, "ready"]]), status(1, "missing")]),
  task("linked-failed-between", [
    ...inTask(false, [[1, "error", true], [2, "ready"]]),
    status(0, "missing"),
  ], { checkpointId: checkpointId(0) }),
  task("linked-nothing-recorded", [...inTask(false), status(1, "missing")]),
  task("linked-kept-files", [...inTask(false), status(1, "missing")], keep),
  task("thread-in-the-repository", [
    ...inTask(true, [[1, "ready"]]),
    create(other),
    ...into(text(`${API}/inner`), other),
  ]),
  task("thread-beside-the-repository", [
    ...inTask(true, [[1, "ready"]]),
    create(other),
    ...into(text("/worktrees/task/web"), other),
  ]),
  {
    name: "run-rolled-back",
    prepare: [
      ...isolated,
      {
        sql: `UPDATE ${TABLES}_runs SET status = 'rolled_back',
          payload_json = json_set(payload_json, '$.status', 'rolled_back') WHERE ordinal = 1`,
      },
    ],
    command: rollback(),
  },
  {
    name: "run-without-a-turn",
    prepare: [
      ...isolated,
      set("runs", "ordinal = 1", { activeAttemptId: "null" }),
    ],
    command: rollback(),
  },
  {
    name: "run-of-another-provider-thread",
    prepare: [
      ...isolated,
      set("provider_turns", "ordinal = 1", { providerThreadId: text("provider-thread:before") }),
    ],
    command: rollback(),
  },
  { name: "while-running", prepare: [...base, ...running(3), ...into(TREE)], command: rollback() },

  { ...beside("scope-elsewhere", []), prepare: [...base, ...into(TREE, threadId, text("/worktrees/tree/sub"))] },
  { ...beside("dots", []), prepare: [...base, ...into(TREE, threadId, text("/worktrees/x/../tree/"))] },
  beside("same", peer()),
  beside("same-with-a-run", peer(...turn(1, other))),
  beside("same-deleted", [
    ...peer(),
    { dispatch: { type: "thread.delete", commandId: "command:delete", threadId: other } },
  ]),
  beside("same-archived", [
    ...peer(),
    { dispatch: { type: "thread.archive", commandId: "command:archive", threadId: other } },
  ]),
  beside("inside", [create(other), ...into(text("/worktrees/tree/inner"), other)]),
  beside("around", [create(other), ...into(text("/worktrees"), other)]),
  beside("next-to", [create(other), ...into(text("/worktrees/tree2"), other)]),
  beside("dotted-name", [create(other), ...into(text("/worktrees/tree/..x"), other)]),
  beside("scope-of-another", [
    create(other),
    ...turn(1, other),
    ...into(text("/worktrees/far"), other, TREE),
  ]),
  beside("session-of-another", [
    create(other),
    ...turn(1, other),
    ...into(text("/worktrees/far"), other),
    {
      sql: `UPDATE ${TABLES}_provider_sessions SET payload_json = json_set(payload_json, '$.cwd', '/worktrees/tree/x')
        WHERE provider_session_id IN (SELECT provider_session_id
          FROM ${TABLES}_provider_session_bindings WHERE thread_id = '${other}')`,
    },
  ]),
  beside("of-the-project", [create(other)], "(SELECT workspace_root FROM projection_projects) || '/tree'"),
  beside("without-other-threads-of-the-project", [], "(SELECT workspace_root FROM projection_projects) || '/tree'"),
  beside("project-unknown", [
    create(other),
    set("threads", `thread_id = '${other}'`, { projectId: text("project:none") }),
    { sql: `UPDATE ${TABLES}_threads SET project_id = 'project:none' WHERE thread_id = '${other}'` },
  ]),
  beside("side-chat", peer(...turn(1, other), ...side)),
  beside("side-chat-that-worked", peer(
    ...running(1, other),
    { emit: ["turnItem", other, command] },
    ...turn(1, other).slice(4),
    ...side,
  )),
  beside("side-chat-running", peer(...running(1, other), ...side)),

  child("completed", native("completed")),
  child("failed", native("failed")),
  child("interrupted", native("interrupted")),
  child("running", native("running")),
  child("from-nowhere", native("completed"), set("threads", "thread_id = 'thread:child'", { forkedFrom: "null" })),
  child(
    "with-an-open-command",
    native("completed", { emit: ["turnItem", threadId, { ...command, status: "running" }] }),
    {
      sql: `UPDATE ${TABLES}_turn_items SET thread_id = 'thread:child', status = 'running',
        payload_json = json_set(payload_json, '$.threadId', 'thread:child', '$.status', 'running')
        WHERE type = 'command_execution'`,
    },
  ),
  child("parent-with-background-work", native("completed"), tasks(`thread_id = '${threadId}'`)),
  child(
    "parent-with-work-of-another-instance",
    native("completed"),
    tasks(`thread_id = '${threadId}'`),
    set("subagents", "1 = 1", { providerInstanceId: text("codex") }),
  ),
  child("unknown-to-the-parent", native("completed"), { sql: `DELETE FROM ${TABLES}_subagents` }),
  child("named-by-another-task", native("completed"), fromTask("thread:child", "node:none")),
  child("of-another-thread", native("completed"), create(other), ...lineage("thread:child", {
    parentThreadId: other,
    relationshipToParent: "subagent",
    rootThreadId: other,
  })),
  child("of-the-server", native("completed"), set("subagents", "1 = 1", { origin: text("app_owned") })),
  beside("task-completed", owned("turnCompleted", "completed")),
  beside("task-completed-with-background-work", [
    ...owned("turnCompleted", "completed"),
    tasks(`thread_id = '${other}'`),
  ]),
  beside("task-failed", owned("turnFailed", "failed")),
  // The end of its last run counts, not only what the parent recorded.
  beside("task-failed-after-it-completed", owned("turnFailed", "completed")),
  beside("task-interrupted", owned("turnInterrupted", "interrupted")),
  beside("task-interrupted-with-background-work", [
    ...owned("turnInterrupted", "interrupted"),
    tasks(`thread_id = '${threadId}'`),
  ]),

  {
    name: "fail",
    prepare: [...isolated, { dispatch: rollback() }],
    command: {
      type: "checkpoint.rollback.fail",
      commandId: "command:rollback:rollback-failed",
      threadId,
      requestId: "command:rollback",
      message: "It could not.",
    },
  },
  {
    name: "fail-of-an-older-one",
    prepare: [...isolated, { dispatch: rollback() }],
    command: {
      type: "checkpoint.rollback.fail",
      commandId: "command:before:rollback-failed",
      threadId,
      requestId: "command:before",
      message: "It could not.",
    },
  },
  {
    name: "fail-deleted",
    prepare: [
      ...isolated,
      { dispatch: rollback() },
      { dispatch: { type: "thread.delete", commandId: "command:delete", threadId } },
    ],
    command: {
      type: "checkpoint.rollback.fail",
      commandId: "command:rollback:rollback-failed",
      threadId,
      requestId: "command:rollback",
      message: "It could not.",
    },
  },
];
