// Cases for tools/upstream-decide: the two ends of a run that waits for its
// folder.
const threadId = "thread:example";
const runId = `run:thread:${encodeURIComponent(threadId)}:ordinal:1`;
const project = { project: "project:example" };

const create = (worktreePath) => ({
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
      workspaceStrategy: { type: "root" },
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

const waiting = [project, create(null), { advance: 1000 }];

export default [
  { name: "release", prepare: waiting, command: release("command:release") },
  { name: "release-in-worktree", prepare: [project, create("/elsewhere")], command: release("command:release") },
  { name: "release-twice", prepare: [...waiting, { dispatch: release("command:release") }], command: release("command:again") },
  { name: "fail", prepare: waiting, command: fail("command:fail") },
  { name: "fail-after-release", prepare: [...waiting, { dispatch: release("command:release") }], command: fail("command:fail") },
];
