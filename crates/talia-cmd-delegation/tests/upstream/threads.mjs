// The threads the cases of this crate start from: a parent whose turn runs, and
// tasks it delegated. Plain data, as `tools/upstream-decide` takes it.
import * as NodeCrypto from "node:crypto";

const digest = (value) =>
  NodeCrypto.createHash("sha256").update(value).digest("base64url").slice(0, 22);
export const parent = "thread:parent";
export const model = { instanceId: "claudeAgent", model: "claude-opus-5-5" };
export const other = { instanceId: "codex", model: "gpt-5.5-codex" };
export const providers = { claudeAgent: {}, codex: {} };

export const project = { project: "project:delegation" };
export const create = {
  dispatch: {
    type: "thread.create",
    commandId: "command:create",
    threadId: parent,
    projectId: "project:delegation",
    title: "Parent",
    modelSelection: model,
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    createdBy: "user",
    creationSource: "web",
  },
};

export const message = (n, extra = {}) => ({
  type: "message.dispatch",
  commandId: `command:message:${n}`,
  threadId: parent,
  messageId: `message:${n}`,
  text: `Message ${n}`,
  attachments: [],
  dispatchMode: { type: "start_immediately" },
  createdBy: "user",
  creationSource: "web",
  ...extra,
});

export const run = (threadId, ordinal) =>
  `run:thread:${encodeURIComponent(threadId)}:ordinal:${ordinal}`;
export const root = (runId) => `node:run:${digest(runId)}`;

/** The task a request makes, and its child thread. */
export const task = (name = "a") => `node:delegated-task:${encodeURIComponent(request(name).commandId)}`;
export const child = (name = "a") =>
  `thread:delegated-task:${encodeURIComponent(request(name).commandId)}`;

export function request(name = "a", extra = {}) {
  return {
    type: "delegated_task.request",
    commandId: `command:delegate:${name}`,
    createdBy: "agent",
    creationSource: "mcp",
    parentThreadId: parent,
    parentRunId: run(parent, 1),
    parentNodeId: root(run(parent, 1)),
    task: `Do ${name}`,
    modelSelection: model,
    runtimeMode: "full-access",
    interactionMode: "default",
    ...extra,
  };
}

/** The parent works in a worktree of its own, which upstream would have to find. */
export const worktree = {
  sql: `UPDATE orchestration_v2_projection_threads SET
    payload_json = json_set(payload_json, '$.branch', 'feat/x', '$.worktreePath', '/work/tree')
    WHERE thread_id = '${parent}'`,
};

/** A message sent, its turn still waiting to be started. */
export const starting = [project, create, { dispatch: message(1) }];
/** A turn the agent has reported as running. */
export const running = [...starting, { work: true }, { emit: ["turnRunning", parent] }];

/** The turn of a thread ends with what the agent said last. */
export const finish = (threadId, text = "Done") => [
  { emit: ["assistantMessage", threadId, text] },
  { emit: ["turnCompleted", threadId] },
  { work: true },
];
export const finished = [...running, ...finish(parent)];

/** A task delegated, its child's turn running. */
export const delegate = (name = "a", extra = {}) => [
  { dispatch: request(name, extra) },
  { work: true },
  { emit: ["turnRunning", child(name)] },
];

/** What every case of this crate has: the tests load the tables. */
export const cases = (list) =>
  list.map((entry) => ({
    providers,
    tables: "all",
    threads: false,
    reads: false,
    ...entry,
  }));
