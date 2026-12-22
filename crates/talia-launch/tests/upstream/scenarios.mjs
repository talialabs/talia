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

// Files as the upload route leaves them: `<id>.<extension>`.
const shot = "pending-11111111-1111-4111-8111-111111111111";
const notes = "pending-22222222-2222-4222-8222-222222222222-txt";
const drawing = "pending-33333333-3333-4333-8333-333333333333-svg";
const paper = "pending-44444444-4444-4444-8444-444444444444-pdf";
const upload = (file, text) => ({ upload: { file, text } });
const uploadShot = upload(`${shot}.png`, "PNGDATA");
const uploadNotes = upload(`${notes}.txt`, "notes");

const image = (extra = {}) => ({
  type: "image",
  id: shot,
  name: "shot.png",
  mimeType: "image/png",
  sizeBytes: 7,
  ...extra,
});
const file = (id, name, mimeType, sizeBytes) => ({ type: "file", id, name, mimeType, sizeBytes });
const textFile = file(notes, "notes.txt", "text/plain", 5);

const context = {
  version: 1,
  records: [
    {
      version: 1,
      contextId: "context-1",
      label: "shot",
      kind: "image",
      attachmentId: shot,
      name: "shot.png",
      mimeType: "image/png",
      sizeBytes: 7,
    },
  ],
};

const attaching = (commandId, attachments, extra = {}) =>
  launch(commandId, { threadId: "thread:web", ...message({ attachments }), ...extra });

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
  {
    name: "attachments",
    steps: [
      project,
      uploadShot,
      uploadNotes,
      { launch: launch("command:1", { threadId: "thread:web", ...message({ attachments: [image(), textFile], context }) }) },
      // The retry claims new copies and drops them again.
      { launch: launch("command:1", { threadId: "thread:web", ...message({ attachments: [image(), textFile], context }) }) },
    ],
  },
  {
    name: "attachment-svg-and-text",
    steps: [
      project,
      upload(`${drawing}.svg`, "<svg/>"),
      upload(`${paper}.pdf`, "%PDF"),
      upload(`${paper}.pdf.txt`, "words"),
      {
        launch: attaching("command:1", [
          file(drawing, "drawing", "IMAGE/SVG+XML", 6),
          file(paper, "paper.pdf", "application/pdf", 4),
        ]),
      },
    ],
  },
  {
    name: "attachment-errors",
    steps: [
      project,
      uploadShot,
      uploadNotes,
      { launch: launch("command:1", message({ attachments: [image()] })) },
      { launch: attaching("command:2", [image({ sizeBytes: 8 })]) },
      { launch: attaching("command:3", [image(), image()]) },
      { launch: attaching("command:4", [image(), file("pending-99999999-9999-4999-8999-999999999999", "gone.txt", "text/plain", 1)]) },
      { launch: attaching("command:5", [file(shot, "shot.txt", "text/plain", 7)]) },
      { launch: attaching("command:6", [image({ id: "pending-nonsense" })]) },
      { launch: attaching("command:7", Array.from({ length: 101 }, () => textFile)) },
    ],
  },
  {
    name: "attachment-refused",
    settings: { providerInstances: { claudeAgent: { driver: "claudeAgent", enabled: false } } },
    steps: [project, uploadShot, { launch: attaching("command:1", [image()]) }],
  },
  {
    name: "attachment-taken",
    steps: [
      project,
      uploadShot,
      { setup: create("thread:web", "command:setup") },
      { launch: attaching("command:1", [image()]) },
      // A thread with a message cannot be taken over; upstream keeps the copy.
      { launch: attaching("command:2", [image()], { reuseExistingThread: true }) },
      { launch: attaching("command:3", [image()], { reuseExistingThread: true }) },
    ],
  },
];
