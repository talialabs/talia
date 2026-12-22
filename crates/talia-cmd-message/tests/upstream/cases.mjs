// What `message.dispatch` is compared on. `regenerate.sh` runs these through
// upstream's orchestrator (tools/upstream-decide) into `expected/`.
const threadId = "thread:message";
const model = (name, options) => ({
  instanceId: "claudeAgent",
  model: name,
  ...(options === undefined ? {} : { options }),
});
const opus = model("claude-opus-5-5");
const sonnet = model("claude-sonnet-5-5", [{ id: "effort", value: "high" }]);
const codex = { instanceId: "codex", model: "gpt-5.5" };
const twoProviders = { claudeAgent: {}, codex: {} };

const project = { project: "project:message" };
const create = (over = {}) => ({
  dispatch: {
    type: "thread.create",
    commandId: "command:create",
    threadId,
    projectId: "project:message",
    title: "New thread",
    modelSelection: opus,
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    createdBy: "user",
    creationSource: "web",
    ...over,
  },
});
const thread = [project, create(), { advance: 1000 }];

const message = (n, over = {}) => ({
  type: "message.dispatch",
  commandId: `command:message:${n}`,
  threadId,
  messageId: `message:${n}`,
  text: `Message ${n}`,
  attachments: [],
  dispatchMode: { type: "start_immediately" },
  createdBy: "user",
  creationSource: "web",
  ...over,
});
const send = (n, over) => ({ dispatch: message(n, over) });
const quote =
  "[Assistant quote](t3-citation://v1/env-1/thread%3A1/message%3Aanswer?text=Use+the+%3Cqueue%3E.&start=0&end=15&prefix=&suffix=+Then&comment=Why%3F)";
const other = (type, over = {}) => ({
  dispatch: { type, commandId: `command:${type}`, threadId, ...over },
});
const run = (n) => `run:thread:${encodeURIComponent(threadId)}:ordinal:${n}`;
const running = (n, over) => [send(n, over), { work: true }, { emit: ["turnRunning", threadId] }];
const finished = (n, over) => [
  ...running(n, over),
  { emit: ["assistantMessage", threadId, "Done"] },
  { emit: ["turnCompleted", threadId] },
  { work: true },
  { advance: 1000 },
];
const auto = { deliveryIntent: "auto" };
const queue = { dispatchMode: { type: "queue_after_active" } };
const image = {
  type: "image",
  id: "attachment-1",
  name: "screen.png",
  mimeType: "image/png",
  sizeBytes: 1234,
};
const context = {
  version: 1,
  records: [{ version: 1, contextId: "ctx_1", label: "main.rs", kind: "mention", path: "src/main.rs" }],
};

const firstMessage = { messageId: "message:1", text: "Message 1", attachments: [], titleSeed: "Message 1" };
const worktree = { type: "worktree", baseRef: "main" };

const start = [
  { name: "first", prepare: thread, command: message(1) },
  { name: "first-web", prepare: thread, command: message(1, { ...auto, titleSeed: "Message 1" }) },
  {
    name: "first-named-thread",
    prepare: [project, create({ title: "Chosen" })],
    command: message(1, { titleSeed: "Message 1" }),
  },
  // `thread.create` hands its first message to the same code.
  {
    name: "create-with-message",
    prepare: [project],
    command: create({ initialMessage: firstMessage }).dispatch,
  },
  {
    name: "create-in-worktree",
    prepare: [project],
    command: create({ initialMessage: { ...firstMessage, workspaceStrategy: worktree } }).dispatch,
  },
  { name: "second", prepare: [...thread, ...finished(1)], command: message(2, auto) },
  {
    name: "second-capture-pending",
    prepare: [...thread, ...running(1), { emit: ["turnCompleted", threadId] }, { advance: 5 }],
    tables: ["orchestration_v2_effect_outbox"],
    command: message(2, auto),
  },
  {
    name: "attachments",
    prepare: thread,
    command: message(1, { attachments: [image], context }),
  },
  {
    name: "changed-model",
    prepare: [...thread, ...finished(1)],
    command: message(2, { modelSelection: sonnet }),
  },
  {
    name: "changed-model-before",
    prepare: [
      ...thread,
      ...finished(1),
      other("thread.model-selection.set", { modelSelection: sonnet }),
    ],
    command: message(2, auto),
  },
  {
    name: "changed-mode",
    prepare: [
      ...thread,
      ...finished(1),
      other("thread.runtime-mode.set", { runtimeMode: "approval-required" }),
      other("thread.interaction-mode.set", { interactionMode: "plan" }),
    ],
    command: message(2, auto),
  },
  {
    name: "first-other-provider",
    providers: twoProviders,
    prepare: thread,
    command: message(1, { modelSelection: codex }),
  },
  { name: "archived", prepare: [...thread, other("thread.archive")], command: message(1) },
  { name: "deleted", prepare: [...thread, other("thread.delete")], command: message(1) },
  { name: "missing-thread", prepare: [project], command: message(1) },
  {
    name: "snoozed",
    prepare: [
      ...thread,
      ...finished(1),
      other("thread.snooze", { snoozedUntil: "1970-01-02T00:00:00.000Z" }),
      { advance: 10 },
    ],
    command: message(2, auto),
  },
  {
    name: "settled",
    prepare: [...thread, ...finished(1), other("thread.settle"), { advance: 10 }],
    command: message(2, auto),
  },
  {
    name: "unsettled-by-hand",
    prepare: [
      ...thread,
      ...finished(1),
      other("thread.settle"),
      { advance: 10 },
      other("thread.unsettle", { reason: "user" }),
      { advance: 10 },
    ],
    command: message(2, auto),
  },
  {
    name: "after-compact",
    // Nothing to compact yet, so the server ends the run itself.
    prepare: [...thread, send(1, { text: "/compact" }), { work: true }, { advance: 1000 }],
    command: message(2, { ...auto, titleSeed: "Message 2" }),
  },
  { name: "compact-first", prepare: thread, command: message(1, { text: "/compact" }) },
  {
    name: "fresh-context",
    prepare: [...thread, ...finished(1)],
    command: message(2, { freshContext: true }),
  },
  {
    name: "after-fresh-context",
    prepare: [...thread, ...finished(1), ...finished(2, { freshContext: true })],
    command: message(3, auto),
  },
  {
    name: "defer-start",
    prepare: thread,
    command: message(1, { dispatchMode: { type: "defer_start", workspaceStrategy: { type: "root" } } }),
  },
  {
    name: "resume-interrupted",
    prepare: [
      ...thread,
      ...running(1),
      other("run.interrupt", { runId: run(1) }),
      { emit: ["turnInterrupted", threadId] },
      { work: true },
      { advance: 1000 },
    ],
    command: message(2, { text: "Continue", manualContinuationOfRunId: run(1) }),
  },
  {
    name: "resume-completed",
    prepare: [...thread, ...finished(1)],
    command: message(2, { text: "Continue", manualContinuationOfRunId: run(1) }),
  },
  {
    name: "scheduled",
    prepare: [...thread, ...finished(1)],
    command: message(2, { ...auto, scheduledTaskId: "scheduled-task:1", creationSource: "server" }),
  },
  {
    name: "from-agent",
    prepare: thread,
    command: message(1, {
      ...auto,
      createdBy: "agent",
      creationSource: "mcp",
      senderThreadId: "thread:other",
    }),
  },
  { name: "goal", prepare: thread, command: message(1, { text: "/goal ship it" }) },
  { name: "goal-pause", prepare: thread, command: message(1, { text: "/goal pause" }) },
  { name: "too-long",
    reads: false, prepare: thread, command: message(1, { text: "a".repeat(120_001) }) },
  // Quotes count as they are written out for the agent.
  { name: "too-long-with-quote",
    reads: false, prepare: thread, command: message(1, { text: "a".repeat(119_700) + quote }) },
  { name: "long-with-quote", prepare: thread, command: message(1, { text: "a".repeat(20_000) + quote }) },
  {
    name: "unknown-provider",
    prepare: thread,
    command: message(1, { modelSelection: { instanceId: "gone", model: "x" } }),
  },
  {
    name: "steer-after-completion",
    prepare: [...thread, ...finished(1)],
    command: message(2, { dispatchMode: { type: "steer_active", targetRunId: run(1) } }),
  },
];

const queued = [
  { name: "queue", prepare: [...thread, ...running(1)], command: message(2, queue) },
  {
    name: "queue-explicit",
    prepare: [...thread, ...running(1), send(2, queue)],
    command: message(3, { ...queue, explicitQueue: true }),
  },
  { name: "queue-while-starting", prepare: [...thread, send(1)], command: message(2, auto) },
  {
    name: "queue-while-preparing",
    prepare: [
      ...thread,
      send(1, { dispatchMode: { type: "defer_start", workspaceStrategy: { type: "root" } } }),
    ],
    command: message(2, auto),
  },
  {
    name: "queue-changed-model",
    prepare: [...thread, ...running(1)],
    command: message(2, { ...queue, modelSelection: sonnet }),
  },
  {
    name: "queue-behind-changed-model",
    prepare: [...thread, ...running(1), send(2, { ...queue, modelSelection: sonnet })],
    command: message(3, queue),
  },
  {
    name: "queue-other-provider",
    providers: twoProviders,
    prepare: [...thread, ...running(1)],
    command: message(2, { ...queue, modelSelection: codex }),
  },
  {
    name: "queue-fresh-context",
    prepare: [...thread, ...running(1)],
    command: message(2, { ...queue, freshContext: true }),
  },
  {
    name: "queue-slash-command",
    prepare: [...thread, ...running(1)],
    command: message(2, { ...auto, text: "/context" }),
  },
  {
    name: "queue-held-released",
    prepare: [
      ...thread,
      ...running(1),
      send(2, queue),
      other("run.interrupt", { runId: run(1), holdQueue: true }),
    ],
    command: message(3, auto),
  },
  {
    name: "queue-held-agent",
    prepare: [
      ...thread,
      ...running(1),
      send(2, queue),
      other("run.interrupt", { runId: run(1), holdQueue: true }),
    ],
    command: message(3, {
      ...auto,
      createdBy: "agent",
      creationSource: "mcp",
      senderThreadId: "thread:other",
    }),
  },
  {
    name: "queue-agent-order",
    prepare: [
      ...thread,
      ...running(1),
      send(2, { ...queue, createdBy: "agent", creationSource: "mcp", senderThreadId: "thread:other" }),
    ],
    command: message(3, {
      ...auto,
      createdBy: "agent",
      creationSource: "mcp",
      senderThreadId: "thread:other",
    }),
  },
  {
    name: "queue-after-failed-setup",
    prepare: [
      ...thread,
      send(1, { dispatchMode: { type: "defer_start", workspaceStrategy: worktree } }),
      other("run.interrupt", { runId: run(1) }),
      { advance: 1000 },
    ],
    command: message(2, auto),
  },
  {
    name: "queue-held-idle",
    prepare: [
      ...thread,
      ...running(1),
      send(2, queue),
      other("run.interrupt", { runId: run(1), holdQueue: true }),
      { emit: ["turnInterrupted", threadId] },
      { work: true },
      { advance: 1000 },
    ],
    command: message(3, auto),
  },
  {
    name: "queue-unsupported",
    providers: { claudeAgent: { capabilities: { turns: { supportsQueuedMessages: false } } } },
    prepare: [...thread, ...running(1)],
    command: message(2, queue),
  },
];

export default [...start, ...queued];
