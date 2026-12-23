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
  // The stopped run is the last one, and its worktree is still missing: the
  // continuation waits behind it.
  {
    name: "resume-after-stopped-setup",
    prepare: [
      ...thread,
      send(1, { dispatchMode: { type: "defer_start", workspaceStrategy: worktree } }),
      other("run.interrupt", { runId: run(1) }),
      { advance: 1000 },
    ],
    command: message(2, { text: "Continue", manualContinuationOfRunId: run(1) }),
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
  // Answering a question does not release what a Stop holds.
  {
    name: "answer-held-queue",
    prepare: [
      ...thread,
      ...running(1),
      { emit: ["userInputRequest", threadId, { id: "request:question" }] },
      { emit: ["turnItem", threadId, { id: "turn-item:question", type: "user_input_request",
        status: "waiting", requestId: "request:question",
        questions: [{ id: "color", header: "Color", question: "Which color?", options: [] }] }] },
      { sql: `UPDATE orchestration_v2_projection_runtime_requests
        SET payload_json = json_set(payload_json, '$.responseCapability', json('{"type":"message"}'))` },
      send(2, queue),
      other("run.interrupt", { runId: run(1), holdQueue: true }),
      { emit: ["turnInterrupted", threadId] },
      { work: true },
      { advance: 1000 },
    ],
    command: {
      type: "runtime-request.respond",
      commandId: "command:respond",
      threadId,
      requestId: "request:question",
      answers: { color: "red" },
      createdBy: "user",
      creationSource: "web",
    },
  },
  {
    name: "queue-unsupported",
    providers: { claudeAgent: { capabilities: { turns: { supportsQueuedMessages: false } } } },
    prepare: [...thread, ...running(1)],
    command: message(2, queue),
  },
];

const steerTo = (n) => ({ dispatchMode: { type: "steer_active", targetRunId: run(n) } });
const restartOf = (n) => ({ dispatchMode: { type: "restart_active", targetRunId: run(n) } });
const agent = { createdBy: "agent", creationSource: "mcp", senderThreadId: "thread:other" };
const turns = (over) => ({ claudeAgent: { capabilities: { turns: over } } });
const restarts = { supportsActiveSteering: false, supportsSteeringByInterruptRestart: true };
const stop = (over) => other("run.interrupt", { runId: run(1), ...over });
const outbox = ["orchestration_v2_effect_outbox"];
const secret = {
  emit: ["turnItem", threadId, { id: "turn-item:secret", type: "secret_request", status: "waiting",
    label: "Token", reason: "To sign in", secretStatus: "pending" }],
};
const question = { emit: ["userInputRequest", threadId, { id: "request:1" }] };

const steered = [
  { name: "steer-auto", prepare: [...thread, ...running(1)], command: message(2, auto) },
  {
    name: "steer-acknowledged",
    providers: { claudeAgent: { reportsSteerAcceptance: true } },
    prepare: [...thread, ...running(1)],
    command: message(2, auto),
  },
  {
    name: "steer-explicit",
    prepare: [...thread, ...finished(1), ...running(2), send(3, queue)],
    command: message(4, { ...steerTo(2), attachments: [image], context }),
  },
  {
    name: "steer-changed-model",
    prepare: [...thread, ...running(1)],
    command: message(2, { ...auto, modelSelection: sonnet }),
  },
  {
    name: "steer-rejected-model",
    providers: {
      claudeAgent: { selectionTransition: { type: "reject", reason: "Not this model." } },
    },
    prepare: [...thread, ...running(1)],
    command: message(2, { ...auto, modelSelection: sonnet }),
  },
  {
    name: "steer-from-agent",
    prepare: [...thread, ...running(1)],
    command: message(2, { ...auto, ...agent }),
  },
  {
    name: "steer-above-limit",
    // No command lowers the mode while a turn runs.
    prepare: [
      ...thread,
      ...running(1),
      { sql: "UPDATE orchestration_v2_projection_threads SET payload_json = json_set(payload_json, '$.runtimeMode', 'approval-required')" },
    ],
    limit: { runtimeMode: "approval-required", interactionMode: "default" },
    command: message(2, { ...auto, ...agent }),
  },
  {
    name: "steer-scheduled",
    prepare: [...thread, ...running(1)],
    command: message(2, { ...auto, scheduledTaskId: "scheduled-task:1", creationSource: "server" }),
  },
  {
    name: "steer-scheduled-other-model",
    prepare: [...thread, ...running(1)],
    command: message(2, {
      ...auto,
      scheduledTaskId: "scheduled-task:1",
      creationSource: "server",
      modelSelection: sonnet,
    }),
  },
  {
    name: "steer-secret-request",
    prepare: [
      ...thread,
      ...running(1),
      secret,
    ],
    command: message(2, auto),
  },
  {
    name: "restart-secret-request",
    providers: turns(restarts),
    prepare: [...thread, ...running(1), secret],
    command: message(2, { ...restartOf(1), ...agent }),
  },
  {
    name: "steer-question-from-agent",
    prepare: [...thread, ...running(1), question],
    command: message(2, { ...auto, ...agent }),
  },
  { name: "steer-question", prepare: [...thread, ...running(1), question], command: message(2, auto) },
  { name: "steer-goal", prepare: [...thread, ...running(1)], command: message(2, { ...auto, text: "/goal Ship" }) },
  {
    name: "steer-goal-queues",
    prepare: [...thread, ...running(1), send(2, queue), send(3, queue)],
    tables: outbox,
    command: message(4, { ...auto, text: "/goal Ship" }),
  },
  {
    name: "steer-goal-status",
    prepare: [...thread, ...running(1)],
    command: message(2, { ...auto, text: "/goal" }),
  },
  {
    name: "steer-goal-held",
    prepare: [
      ...thread,
      send(1),
      send(2, queue),
      { sql: "UPDATE orchestration_v2_projection_runs SET payload_json = json_set(payload_json, '$.queueHeld', json('true')) WHERE ordinal = 2" },
      { work: true },
      { emit: ["turnRunning", threadId] },
    ],
    command: message(3, { ...auto, ...agent, text: "/goal Ship" }),
  },
  {
    name: "steer-compact",
    prepare: [...thread, ...running(1)],
    command: message(2, { ...steerTo(1), text: "/compact" }),
  },
  {
    name: "restart-compact",
    prepare: [...thread, ...running(1)],
    command: message(2, { ...restartOf(1), text: "/compact" }),
  },
  {
    name: "steer-logout",
    prepare: [...thread, ...running(1)],
    command: message(2, { ...restartOf(1), text: "/logout" }),
  },
  {
    name: "steer-while-stopping",
    prepare: [...thread, ...running(1), stop()],
    command: message(2, steerTo(1)),
  },
  {
    name: "auto-while-stopping",
    prepare: [...thread, ...running(1), stop()],
    command: message(2, auto),
  },
  {
    name: "restart-while-stopping",
    prepare: [...thread, ...running(1), stop()],
    command: message(2, restartOf(1)),
  },
  {
    name: "steer-unknown-run",
    prepare: [...thread, ...running(1)],
    command: message(2, steerTo(7)),
  },
  {
    name: "steer-queued-run",
    prepare: [...thread, ...running(1), send(2, queue)],
    command: message(3, steerTo(2)),
  },
  { name: "steer-starting", prepare: [...thread, send(1)], command: message(2, steerTo(1)) },
  {
    name: "steer-starting-limited",
    prepare: [...thread, other("thread.runtime-mode.set", { runtimeMode: "auto" }), send(1)],
    limit: { runtimeMode: "auto", interactionMode: "default" },
    command: message(2, { ...steerTo(1), ...agent }),
  },
  {
    name: "steer-starting-goal",
    providers: { claudeAgent: { driver: "cursor" } },
    prepare: [...thread, send(1)],
    command: message(2, { ...steerTo(1), text: "/goal Ship" }),
  },
  {
    name: "steer-unsupported",
    providers: turns({ ...restarts, supportsSteeringByInterruptRestart: false }),
    prepare: [...thread, ...running(1)],
    command: message(2, auto),
  },
  {
    name: "steer-starting-unsupported",
    providers: turns({ ...restarts, supportsSteeringByInterruptRestart: false }),
    prepare: [...thread, send(1)],
    command: message(2, steerTo(1)),
  },
  {
    name: "steer-files-refused",
    providers: turns({ activeSteeringAcceptsAttachments: false }),
    prepare: [...thread, ...running(1)],
    command: message(2, { ...auto, attachments: [image] }),
  },
  {
    name: "steer-files-restart",
    providers: turns({
      activeSteeringAcceptsAttachments: false,
      supportsSteeringByInterruptRestart: true,
    }),
    prepare: [...thread, ...running(1)],
    command: message(2, { ...auto, attachments: [image] }),
  },
  {
    name: "restart",
    providers: turns(restarts),
    prepare: [...thread, ...finished(1), ...running(2), { advance: 5 }],
    command: message(3, restartOf(2)),
  },
  {
    name: "restart-changed-model",
    providers: turns(restarts),
    prepare: [...thread, ...running(1), { advance: 5 }],
    command: message(2, { ...steerTo(1), modelSelection: sonnet }),
  },
  {
    name: "restart-session",
    providers: {
      claudeAgent: {
        capabilities: { turns: restarts },
        selectionTransition: { type: "restart_session" },
      },
    },
    prepare: [...thread, ...running(1), { advance: 5 }],
    command: message(2, { ...steerTo(1), modelSelection: sonnet }),
  },
  // An agent that cannot restart its turn stops it and takes the message next.
  {
    name: "restart-as-next-turn",
    prepare: [...thread, ...running(1), send(2, queue)],
    command: message(3, restartOf(1)),
  },
  {
    name: "steer-other-provider",
    providers: twoProviders,
    prepare: [...thread, ...running(1)],
    command: message(2, { ...steerTo(1), modelSelection: codex }),
  },
];

/** The agent did not take a message, so it comes back as a turn of its own. */
const followUp = (n, source, over = {}) =>
  message(n, {
    commandId: `command:steer-follow-up:${n}`,
    steerFollowUpOfRunId: run(source),
    ...queue,
    ...over,
  });
const declined = [
  {
    name: "declined",
    prepare: [...thread, ...running(1), send(2, auto), { advance: 5 }],
    command: followUp(2, 1, { steerFollowUpAfterRunOrdinal: 1, modelSelection: opus }),
  },
  {
    name: "declined-behind-queue",
    prepare: [
      ...thread,
      ...running(1),
      send(2, queue),
      send(3, auto),
      send(4, queue),
      send(5, { ...queue, modelSelection: sonnet }),
    ],
    command: followUp(3, 1, { steerFollowUpAfterRunOrdinal: 2 }),
  },
  {
    name: "declined-in-order",
    prepare: [
      ...thread,
      ...running(1),
      send(2, auto),
      send(3, auto),
      send(4, queue),
      { dispatch: followUp(2, 1, { steerFollowUpAfterRunOrdinal: 1 }) },
    ],
    command: followUp(3, 1, { steerFollowUpAfterRunOrdinal: 1 }),
  },
  {
    name: "declined-after-end",
    prepare: [
      ...thread,
      ...running(1),
      send(2, auto),
      { emit: ["turnCompleted", threadId] },
      { work: true },
      { advance: 1000 },
    ],
    command: followUp(2, 1, { steerFollowUpAfterRunOrdinal: 1 }),
  },
  {
    name: "declined-after-stop",
    prepare: [...thread, ...running(1), send(2, auto), stop()],
    command: followUp(2, 1, { steerFollowUpAfterRunOrdinal: 1 }),
  },
  {
    name: "declined-moved-on",
    prepare: [...thread, ...running(1), send(2, auto)],
    command: followUp(3, 1),
  },
  {
    name: "declined-held-queue",
    prepare: [
      ...thread,
      ...running(1),
      send(2, auto),
      send(3, queue),
      other("queued-run.cancel", { runId: run(2) }),
      send(4, queue),
    ],
    command: followUp(2, 1, { steerFollowUpAfterRunOrdinal: 1 }),
  },
];

// Claude goes on by itself after a turn, and its session holds what it says.
const wake = (n, over = {}) =>
  message(n, {
    commandId: `provider-continuation:message:${n}`,
    text: "Build completed",
    notification: {
      source: { kind: "monitor" },
      outcome: "completed",
      summary: "Monitor finished",
    },
    createdBy: "agent",
    creationSource: "provider",
    ...queue,
    ...over,
  });
const wakes = [
  { name: "wake", prepare: [...thread, ...finished(1)], command: wake(2) },
  { name: "wake-while-running", prepare: [...thread, ...running(1)], command: wake(2) },
  {
    name: "wake-behind-queue",
    prepare: [...thread, ...running(1), send(2, { ...queue, modelSelection: sonnet })],
    command: wake(3),
  },
  {
    name: "wake-held-queue",
    prepare: [...thread, ...running(1), send(2, auto), send(3, queue), other("queued-run.cancel", { runId: run(2) })],
    command: wake(4),
  },
  {
    name: "wake-snoozed",
    prepare: [
      ...thread,
      ...finished(1),
      other("thread.snooze", { snoozedUntil: "1970-01-02T00:00:00.000Z" }),
    ],
    command: wake(2),
  },
  {
    name: "wake-changed-model",
    prepare: [...thread, ...finished(1), other("thread.model-selection.set", { modelSelection: sonnet })],
    command: wake(2),
  },
  { name: "wake-starts", prepare: [...thread, ...finished(1)], command: wake(2, { dispatchMode: { type: "start_immediately" } }) },
  { name: "wake-of-user", prepare: [...thread, ...finished(1)], command: wake(2, { createdBy: "user" }) },
];

/** What the server sends to go on with a run that its restart cut off. */
const goOn = (n, source, over = {}) =>
  message(n, {
    text: "Continue where you left off.",
    notification: {
      source: { kind: "system" },
      outcome: "updated",
      summary: "T3 Code restarted and resumed this turn",
      detail: "Continue where you left off.",
    },
    modelSelection: opus,
    createdBy: "agent",
    creationSource: "server",
    restartContinuationOfRunId: run(source),
    ...over,
  });
const cut = [{ advance: 1000 }, { restart: true }, { advance: 1000 }];
const lost = (name) => ({ kind: "subagent", label: name, id: `turn-item:${name}` });
const continued = [
  { name: "continue", prepare: [...thread, ...running(1), ...cut], command: goOn(2, 1) },
  {
    name: "continue-behind-queue",
    prepare: [...thread, ...running(1), send(2, { dispatchMode: { type: "queue_after_active" } }), ...cut],
    command: goOn(3, 1),
  },
  // The run that goes on is a delegated task's too.
  {
    name: "continue-task",
    prepare: [...thread, ...running(1), { run: [threadId, run(1), { delegatedTaskId: "node:task" }] }, ...cut],
    command: goOn(2, 1),
  },
  // The turn was over, but not the work it had left in the background.
  {
    name: "continue-lost-work",
    prepare: [...thread, ...finished(1), { run: [threadId, run(1), { restartCancelledBackgroundWork: [lost("a")] }] }],
    command: goOn(2, 1),
  },
  {
    name: "continue-lost-server",
    prepare: [
      ...thread,
      ...finished(1),
      { run: [threadId, run(1), { restartCancelledBackgroundWork: [{ kind: "shell", label: "pnpm dev", id: "turn-item:dev" }] }] },
    ],
    command: goOn(2, 1),
  },
  { name: "continue-ended", prepare: [...thread, ...finished(1)], command: goOn(2, 1) },
  {
    // The agent was not there yet when it was to go on.
    name: "continue-failed-start",
    prepare: [
      ...thread,
      ...running(1),
      ...cut,
      { dispatch: goOn(2, 1) },
      { run: [threadId, run(2), { status: "failed", completedAt: "1970-01-01T00:00:03.000Z" }] },
      { advance: 1000 },
    ],
    command: goOn(3, 2),
  },
  { name: "continue-twice", prepare: [...thread, ...running(1), ...cut, { dispatch: goOn(2, 1) }], command: goOn(3, 1) },
  { name: "continue-newer", prepare: [...thread, ...running(1), ...cut, ...finished(2)], command: goOn(3, 1) },
  {
    name: "continue-other-agent",
    providers: twoProviders,
    prepare: [...thread, ...running(1), ...cut, other("thread.model-selection.set", { modelSelection: codex })],
    command: goOn(2, 1),
  },
  {
    name: "continue-stopped",
    prepare: [...thread, ...running(1), other("run.interrupt", { runId: run(1) }), ...cut],
    command: goOn(2, 1),
  },
  { name: "continue-settled", prepare: [...thread, ...running(1), ...cut, other("thread.settle")], command: goOn(2, 1) },
  { name: "continue-unknown", prepare: [...thread, ...running(1), ...cut], command: goOn(2, 7) },
];

// The caller of `t3_thread_launch` with `notifyOnCompletion` is told that the
// launched thread ended.
const launched = (n, over = {}) =>
  message(n, {
    commandId: `server:launch-notice:${n}`,
    text: "The thread you launched ended: completed.",
    notification: {
      source: { kind: "system", launchedThreadId: "thread:launched" },
      outcome: "completed",
      summary: "Launched thread completed",
    },
    createdBy: "agent",
    creationSource: "server",
    ...queue,
    ...over,
  });
const launches = [
  { name: "launch-notice", prepare: [...thread, ...finished(1)], command: launched(2) },
  // Only a steer receipt proves the model read it, so without one it queues.
  { name: "launch-notice-unproven", prepare: [...thread, ...running(1)], command: launched(2) },
  {
    name: "launch-notice-running",
    providers: { claudeAgent: { reportsSteerAcceptance: true } },
    prepare: [...thread, ...running(1)],
    command: launched(2),
  },
  {
    name: "launch-notice-behind-queue",
    prepare: [...thread, ...running(1), send(2, queue)],
    command: launched(3),
  },
  {
    name: "launch-notice-after-stop",
    providers: { claudeAgent: { reportsSteerAcceptance: true } },
    prepare: [...thread, ...running(1), { dispatch: launched(2) }, stop()],
    command: launched(2, {
      commandId: "command:steer-follow-up:2",
      steerFollowUpOfRunId: run(1),
      steerFollowUpAfterRunOrdinal: 1,
    }),
  },
];

// `dispatchLinkRequestRecord`: the user answered the card of a link.
const linked = (n, over = {}) =>
  message(n, {
    commandId: `link-request:${n}:linked`,
    text: "The user linked box with auto access.",
    notification: { source: { kind: "background_task" }, outcome: "completed", summary: "Linked box", sourceRunId: run(1) },
    createdBy: "agent",
    creationSource: "server",
    ...queue,
    ...over,
  });
const links = [
  { name: "link-notice", prepare: [...thread, ...finished(1)], command: linked(2) },
  {
    name: "link-notice-running",
    providers: { claudeAgent: { reportsSteerAcceptance: true } },
    prepare: [...thread, ...running(1)],
    command: linked(2),
  },
  { name: "link-notice-behind-queue", prepare: [...thread, ...running(1), send(2, queue)], command: linked(3) },
];

// What the server says of work the agent left behind: a command that ended, or
// news of a watched pull request. A turn that pursues a goal hears it.
const notice = (n, source, over = {}) =>
  message(n, {
    commandId: `provider-continuation:message:${n}`,
    text: "Background command completed (exit 0): make all",
    notification: { source, outcome: "completed", summary: 'Command "make all" completed', detail: "make all" },
    createdBy: "agent",
    creationSource: "server",
    ...queue,
    ...over,
  });
const command = { kind: "background_command" };
const stamp = {
  host: "github.com",
  repository: "acme/app",
  number: 7,
  watchStartedAt: "1970-01-01T00:00:01.000Z",
  headSha: "abc123",
};
const watched = { kind: "monitor", pullRequest: stamp };
const goal = (status) => ({
  sql: `UPDATE orchestration_v2_projection_provider_threads SET payload_json = json_set(payload_json, '$.goal', json('{"objective":"Ship","status":"${status}"}'))`,
});
const pursuing = [...thread, ...running(1), goal("active")];
const notices = [
  { name: "notice-command", prepare: [...thread, ...finished(1)], command: notice(2, command) },
  { name: "notice-command-running", prepare: [...thread, ...running(1)], command: notice(2, command) },
  { name: "notice-command-goal", prepare: pursuing, command: notice(2, command) },
  { name: "notice-command-goal-paused", prepare: [...thread, ...running(1), goal("paused")], command: notice(2, command) },
  { name: "notice-command-goal-slash", prepare: pursuing, command: notice(2, command, { text: "/ship it" }) },
  { name: "notice-watch", prepare: [...thread, ...finished(1)], command: notice(2, watched) },
  { name: "notice-watch-running", prepare: [...thread, ...running(1)], command: notice(2, watched) },
  { name: "notice-watch-goal", prepare: pursuing, command: notice(2, watched) },
  { name: "notice-monitor-goal", prepare: pursuing, command: notice(2, { kind: "monitor" }) },
  { name: "notice-task-goal", prepare: pursuing, command: notice(2, { kind: "background_task" }) },
  {
    name: "notice-delegated-running",
    prepare: [...thread, ...running(1)],
    command: notice(2, { kind: "delegated_task", taskIds: ["node:task"] }),
  },
];

// A turn that declares a result, and the command that keeps what was handed in.
const schema = {
  type: "object",
  properties: { answer: { type: "string" } },
  required: ["answer"],
  additionalProperties: false,
};
const asked = { outputSchema: schema };
const submit = (n, over = {}) => ({
  type: "run.output.submit",
  commandId: "command:submit",
  threadId,
  runId: run(n),
  value: { answer: "yes" },
  ...over,
});
const interrupted = (n, over) => [
  ...running(n, over),
  other("run.interrupt", { runId: run(n) }),
  { emit: ["turnInterrupted", threadId] },
  { work: true },
  { advance: 1000 },
];
const outputs = [
  { name: "output-asked", prepare: thread, command: message(1, asked) },
  { name: "output-asked-busy", prepare: [...thread, ...running(1)], command: message(2, { ...auto, ...asked }) },
  {
    name: "output-asked-steer",
    prepare: [...thread, ...running(1)],
    command: message(2, { dispatchMode: { type: "steer_active", targetRunId: run(1) }, ...asked }),
  },
  { name: "output-asked-command", prepare: thread, command: message(1, { text: "/compact", ...asked }) },
  {
    name: "output-asked-bad-schema",
    prepare: thread,
    command: message(1, { outputSchema: { if: {}, then: {} } }),
  },
  {
    name: "output-resumed",
    prepare: [...thread, ...interrupted(1, asked)],
    command: message(2, { text: "Continue", manualContinuationOfRunId: run(1) }),
  },
  // The run that goes on after a restart still owes the result.
  { name: "output-restart-continued", prepare: [...thread, ...running(1, asked), ...cut], command: goOn(2, 1) },
  { name: "output-submit", prepare: [...thread, ...running(1, asked)], command: submit(1) },
  { name: "output-submit-owed", prepare: [...thread, ...finished(1, asked)], command: submit(1) },
  { name: "output-submit-not-asked", prepare: [...thread, ...running(1)], command: submit(1) },
  {
    name: "output-submit-queued",
    prepare: [...thread, ...running(1), send(2, { ...queue, ...asked })],
    command: submit(2),
  },
  {
    name: "output-submit-stopped",
    prepare: [...thread, ...running(1, asked), other("run.interrupt", { runId: run(1) })],
    command: submit(1),
  },
  {
    name: "output-submit-interrupted",
    prepare: [...thread, ...interrupted(1, asked)],
    command: submit(1),
  },
];

// The `/compact` the server sends by itself (`IdleCompactionService.ts`). The
// decision looks again whether the thread is still idle and the cache warm.
const usage = (usedTokens, expires) => ({
  sql: `UPDATE orchestration_v2_projection_provider_turns SET payload_json = json_set(payload_json,
    '$.tokenUsage', json('{"usedTokens":${usedTokens},"promptCacheExpiresAt":"${expires}","updatedAt":"1970-01-01T00:00:01.000Z"}'))`,
});
const warm = usage(250_000, "1970-01-01T01:00:00.000Z");
const idleCompaction = () =>
  send(9, {
    commandId: `server:idle-compact:${threadId}:${run(1)}`,
    messageId: `idle-compact:${threadId}:${run(1)}`,
    text: "/compact",
    createdBy: "agent",
    creationSource: "server",
    idleCompaction: "beforeCacheExpires",
  }).dispatch;
const owed = {
  delegatedCompletion: {
    disposition: "open",
    nextGeneration: 2,
    delivery: { generation: 1, messageId: "message:result", taskIds: ["node:task"] },
  },
};
const idle = [
  ["idle-compact", [warm]],
  ["idle-compact-cold", [usage(250_000, "1970-01-01T00:00:00.500Z")]],
  ["idle-compact-small", [usage(150_000, "1970-01-01T01:00:00.000Z")]],
  ["idle-compact-busy", [warm, ...running(2)]],
  ["idle-compact-settled", [warm, other("thread.settle")]],
  ["idle-compact-snoozed", [warm, other("thread.snooze", { snoozedUntil: "1970-01-01T02:00:00.000Z" })]],
  ["idle-compact-archived", [warm, other("thread.archive")]],
  ["idle-compact-result-owed", [warm, { run: [threadId, run(1), owed] }]],
].map(([name, steps]) => ({
  name,
  prepare: [...thread, ...finished(1), ...steps],
  command: idleCompaction(),
}));

export default [
  ...start,
  ...idle,
  ...queued,
  ...steered,
  ...declined,
  ...wakes,
  ...continued,
  ...launches,
  ...links,
  ...notices,
  ...outputs,
];

/** `queued.mjs` starts from the same threads. */
export {
  agent, auto, codex, context, create, finished, followUp, image, message, other, outbox, project, queue,
  restarts, run, running, send, sonnet, stop, thread, threadId, turns, twoProviders,
};
