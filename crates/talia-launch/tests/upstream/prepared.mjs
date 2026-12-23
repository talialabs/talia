// Cases for tools/upstream-decide: the two ends of a run that waits for its
// folder, and waiting again after one of them.
const threadId = "thread:example";
const runId = `run:thread:${encodeURIComponent(threadId)}:ordinal:1`;
const project = { project: "project:example" };

const create = (worktreePath, workspaceStrategy = { type: "root" }) => ({
  dispatch: {
    type: "thread.create",
    commandId: "command:create",
    threadId,
    projectId: "project:example",
    title: "Example",
    modelSelection: { instanceId: "claudeAgent", model: "claude-sonnet-5-5" },
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath,
    createdBy: "user",
    creationSource: "web",
    initialMessage: {
      messageId: "message:1",
      text: "Hello",
      attachments: [],
      workspaceStrategy,
    },
  },
});

const release = (id) => ({ type: "prepared-run.release", commandId: id, threadId, runId });
const fail = (id) => ({
  type: "prepared-run.fail",
  commandId: id,
  threadId,
  runId,
  failure: {
    class: "validation_error",
    message: "Workspace preparation failed during resolve project: Project no longer exists.",
    code: null,
    retryable: false,
  },
});

const retry = (id) => ({ type: "prepared-run.retry", commandId: id, threadId, runId });
const stop = { type: "run.interrupt", commandId: "command:stop", threadId, runId };
const send = (id) => ({
  type: "message.dispatch",
  commandId: `command:${id}`,
  createdBy: "user",
  creationSource: "web",
  threadId,
  messageId: `message:${id}`,
  text: "And this",
  attachments: [],
  deliveryIntent: "auto",
  dispatchMode: { type: "start_immediately" },
});

const waiting = [project, create(null), { advance: 1000 }];
const failed = [...waiting, { dispatch: fail("command:fail") }, { advance: 1000 }];
const inWorktree = [project, create(null, { type: "worktree", baseRef: "main" }), { advance: 1000 }];

export default [
  { name: "release", prepare: waiting, command: release("command:release") },
  { name: "release-in-worktree", prepare: [project, create("/elsewhere")], command: release("command:release") },
  { name: "release-twice", prepare: [...waiting, { dispatch: release("command:release") }], command: release("command:again") },
  { name: "fail", prepare: waiting, command: fail("command:fail") },
  { name: "fail-after-release", prepare: [...waiting, { dispatch: release("command:release") }], command: fail("command:fail") },
  { name: "retry", prepare: failed, command: retry("command:retry") },
  { name: "retry-held", prepare: [...inWorktree, { dispatch: send("queued") }, { dispatch: { ...stop, holdQueue: true } }, { advance: 1000 }], command: retry("command:retry") },
  { name: "retry-stopped", prepare: [...inWorktree, { dispatch: stop }, { advance: 1000 }], command: retry("command:retry") },
  { name: "retry-stopped-in-root", prepare: [...waiting, { dispatch: stop }], command: retry("command:retry") },
  { name: "retry-waiting", prepare: waiting, command: retry("command:retry") },
  { name: "retry-another-active", prepare: [...failed, { dispatch: send("next") }], command: retry("command:retry") },
];
