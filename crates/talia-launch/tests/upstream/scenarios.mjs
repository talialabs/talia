// What the launch tests play against upstream. Plain data, read by launch.mjs.

const model = { instanceId: "claudeAgent", model: "claude-sonnet-5-5" };

const launch = (commandId, extra = {}) => ({
  commandId,
  projectId: "project:p",
  title: "Say hello",
  modelSelection: model,
  runtimeMode: "full-access",
  interactionMode: "default",
  workspaceStrategy: { type: "root" },
  ...extra,
});

const message = (extra = {}) => ({
  initialMessage: { messageId: "message:m1", text: "Hello there", attachments: [], ...extra },
});

const create = (threadId, commandId, extra = {}) => ({
  type: "thread.create",
  commandId,
  threadId,
  projectId: "project:p",
  title: "Draft",
  modelSelection: model,
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  createdBy: "user",
  creationSource: "web",
  ...extra,
});

const project = { project: "project:p" };

export default [
  {
    name: "text",
    steps: [
      project,
      { launch: launch("command:1", { threadId: "thread:web", ...message() }) },
      // The same launch again, as a client does after it lost the socket.
      { launch: launch("command:1", { threadId: "thread:web", ...message() }) },
    ],
  },
  {
    name: "allocated-ids",
    steps: [
      project,
      { launch: launch("command:1", { initialMessage: { text: "Hi", attachments: [] } }) },
      { launch: launch("command:1", { initialMessage: { text: "Hi", attachments: [] } }) },
    ],
  },
  {
    name: "git-branch",
    steps: [
      { project: "project:p", workspace: "git" },
      { launch: launch("command:1", { threadId: "thread:web", ...message() }) },
      {
        launch: launch("command:2", {
          threadId: "thread:other",
          workspaceStrategy: { type: "root", branch: "feature/x" },
          generateTitle: true,
          creationSource: "mobile",
          ...message({ messageId: "message:m2" }),
        }),
      },
    ],
  },
  {
    name: "no-message",
    steps: [
      project,
      { launch: launch("command:1", { threadId: "thread:web" }) },
      { launch: launch("command:1", { threadId: "thread:web" }) },
    ],
  },
  {
    name: "missing-folder",
    steps: [
      { project: "project:p", workspace: "missing" },
      { launch: launch("command:1", { threadId: "thread:web", ...message() }) },
    ],
  },
  {
    name: "reused",
    steps: [
      project,
      { setup: create("thread:draft", "command:create") },
      {
        launch: launch("command:1", {
          threadId: "thread:draft",
          reuseExistingThread: true,
          ...message(),
        }),
      },
      {
        launch: launch("command:1", {
          threadId: "thread:draft",
          reuseExistingThread: true,
          ...message(),
        }),
      },
      // It is no longer empty.
      {
        launch: launch("command:2", {
          threadId: "thread:draft",
          reuseExistingThread: true,
          ...message({ messageId: "message:m2" }),
        }),
      },
    ],
  },
  {
    name: "reuse-errors",
    steps: [
      project,
      { project: "project:q" },
      { setup: create("thread:elsewhere", "command:create", { projectId: "project:q" }) },
      { launch: launch("command:1", { reuseExistingThread: true, ...message() }) },
      {
        launch: launch("command:2", {
          threadId: "thread:nowhere",
          reuseExistingThread: true,
          ...message(),
        }),
      },
      {
        launch: launch("command:3", {
          threadId: "thread:elsewhere",
          reuseExistingThread: true,
          ...message(),
        }),
      },
      // A thread id that is taken, without asking to reuse it.
      { launch: launch("command:4", { threadId: "thread:elsewhere", ...message() }) },
      // A command id that already made another thread.
      { launch: launch("command:5", { threadId: "thread:five", ...message() }) },
      {
        launch: launch("command:5", {
          threadId: "thread:six",
          ...message({ messageId: "message:m6" }),
        }),
      },
    ],
  },
  {
    name: "disabled-provider",
    settings: { providerInstances: { claudeAgent: { driver: "claudeAgent", enabled: false } } },
    steps: [project, { launch: launch("command:1", { threadId: "thread:web", ...message() }) }],
  },
  {
    name: "missing-project",
    steps: [{ launch: launch("command:1", { threadId: "thread:web", ...message() }) }],
  },
];
