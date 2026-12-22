// The threads both case files start from, and ways to change what is stored.
export const threadId = "thread:t";
const enc = encodeURIComponent(threadId);
export const model = { instanceId: "claudeAgent", model: "claude-opus-5-5" };

export const create = (id, extra = {}) => ({
  dispatch: {
    type: "thread.create",
    commandId: `command:create:${id}`,
    threadId: id,
    projectId: "project:p",
    title: "Title",
    modelSelection: model,
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    createdBy: "user",
    creationSource: "web",
    ...extra,
  },
});
export const send = (n, id = threadId) => ({
  dispatch: {
    type: "message.dispatch",
    commandId: `command:message:${id}:${n}`,
    threadId: id,
    messageId: `message:${id}:${n}`,
    text: `Message ${n}`,
    attachments: [],
    dispatchMode: { type: "start_immediately" },
    createdBy: "user",
    creationSource: "web",
  },
});
/** A turn from its message to its checkpoint. */
export const turn = (n, id = threadId, end = "turnCompleted") => [
  { advance: 1000 },
  send(n, id),
  { work: true },
  { emit: ["turnRunning", id] },
  { emit: [end, id, ...(end === "turnFailed" ? [{ message: "It broke" }] : [])] },
  { work: true },
];
export const running = (n, id = threadId) => turn(n, id).slice(0, 4);

export const TABLES = "orchestration_v2_projection";
export const set = (table, where, values) => ({
  sql: `UPDATE ${TABLES}_${table} SET payload_json = json_set(payload_json, ${Object.entries(values)
    .map(([path, value]) => `'$.${path}', ${value}`)
    .join(", ")}) WHERE ${where}`,
});
export const text = (value) => `'${value}'`;
/** Puts a thread and its checkpoints into a folder; `cwd` for another folder of the checkpoints. */
export const into = (path, id = threadId, cwd = path) => [
  set("threads", `thread_id = '${id}'`, { worktreePath: path }),
  set("checkpoint_scopes", `thread_id = '${id}'`, { cwd }),
];
export const TREE = text("/worktrees/tree");
export const base = [{ project: "project:p" }, create(threadId), ...turn(1), ...turn(2)];
export const isolated = [...base, ...into(TREE)];

export const scopeId = `checkpoint-scope:thread:${enc}:name:root`;
export const checkpointId = (n) => `checkpoint:scope:${encodeURIComponent(scopeId)}:name:${n}`;
export const rollback = (extra = {}) => ({
  type: "checkpoint.rollback",
  commandId: "command:rollback",
  threadId,
  scopeId,
  checkpointId: checkpointId(1),
  ...extra,
});
export const keep = { restoreFiles: false };
export const checkpoint = (n, values, columns = "") => ({
  sql: `UPDATE ${TABLES}_checkpoints SET ${columns} payload_json = json_set(payload_json, ${Object.entries(
    values,
  )
    .map(([path, value]) => `'$.${path}', ${value}`)
    .join(", ")}) WHERE checkpoint_id = '${checkpointId(n)}'`,
});
export const status = (n, value) => checkpoint(n, { status: text(value) }, `status = '${value}',`);

