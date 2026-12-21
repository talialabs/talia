// The cases of the README. A case file is plain data and imports nothing of
// upstream's.
const threadId = "thread:example";
const model = { instanceId: "claudeAgent", model: "claude-opus-5-5" };

const project = { project: "project:example" };
const create = {
  dispatch: {
    type: "thread.create",
    commandId: "command:create",
    threadId,
    projectId: "project:example",
    title: "Example",
    modelSelection: model,
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    createdBy: "user",
    creationSource: "web",
  },
};
const message = (n) => ({
  type: "message.dispatch",
  commandId: `command:message:${n}`,
  threadId,
  messageId: `message:${n}`,
  text: `Message ${n}`,
  attachments: [],
  dispatchMode: { type: "start_immediately" },
  createdBy: "user",
  creationSource: "web",
});

export default [
  { name: "first-message", prepare: [project, create, { advance: 1000 }], command: message(1) },
  {
    name: "second-message",
    prepare: [
      project,
      create,
      { dispatch: message(1) },
      { work: true },
      { emit: ["turnRunning", threadId] },
      { emit: ["assistantMessage", threadId, "Done"] },
      { emit: ["turnCompleted", threadId] },
      { work: true },
      { advance: 1000 },
    ],
    command: message(2),
  },
  {
    name: "interrupt",
    prepare: [project, create, { dispatch: message(1) }, { work: true }, { emit: ["turnRunning", threadId] }],
    command: {
      type: "run.interrupt",
      commandId: "command:interrupt",
      threadId,
      runId: `run:thread:${encodeURIComponent(threadId)}:ordinal:1`,
    },
  },
  {
    name: "archived-twice",
    prepare: [project, create, { dispatch: { type: "thread.archive", commandId: "command:archive", threadId } }],
    command: { type: "thread.archive", commandId: "command:again", threadId },
  },
];
