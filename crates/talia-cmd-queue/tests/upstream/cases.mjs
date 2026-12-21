// What the queue is compared on. `regenerate.sh` runs these through upstream's
// orchestrator (tools/upstream-decide) into `expected/`.
const threadId = "thread:queue";
const model = (name, options) => ({
  instanceId: "claudeAgent",
  model: name,
  ...(options === undefined ? {} : { options }),
});
const opus = model("claude-opus-5-5");
const sonnet = model("claude-sonnet-5-5", [{ id: "effort", value: "high" }]);
const codex = { instanceId: "codex", model: "gpt-5.5" };
const agents = (over = {}, more = {}) => ({ claudeAgent: over, ...more });

const thread = [
  { project: "project:queue" },
  {
    dispatch: {
      type: "thread.create",
      commandId: "command:create",
      threadId,
      projectId: "project:queue",
      title: "Queue",
      modelSelection: opus,
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: null,
      createdBy: "user",
      creationSource: "web",
    },
  },
  { advance: 1000 },
];
const send = (n, over = {}) => ({
  dispatch: {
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
  },
});
const queue = (n, over) => send(n, { dispatchMode: { type: "queue_after_active" }, ...over });
const other = (type, over = {}) => ({
  dispatch: { type, commandId: `command:${type}`, threadId, ...over },
});
const run = (n) => `run:thread:${encodeURIComponent(threadId)}:ordinal:${n}`;
const says = (name, ...args) => ({ emit: [name, threadId, ...args] });
const work = { work: true };
const wait = { advance: 1000 };
const running = (n, over) => [send(n, over), work, says("turnRunning")];
const finished = (n, over) => [...running(n, over), says("turnCompleted"), work, wait];
const agent = { createdBy: "agent", creationSource: "mcp", senderThreadId: "thread:other" };
const image = {
  type: "image",
  id: "attachment-1",
  name: "screen.png",
  mimeType: "image/png",
  sizeBytes: 1234,
};
/** The first run is active, `queued` waits behind it, and then the run completes. */
const completes = (name, queued, over = {}) => ({
  name,
  prepare: [...thread, ...running(1), ...queued, wait, says("turnCompleted"), wait],
  watch: [work],
  tables: ["orchestration_v2_effect_outbox"],
  ...over,
});
/** The same, and the turn ends with `end`, which needs no capture. */
const ends = (name, queued, end, over = {}) => ({
  name,
  prepare: [...thread, ...running(1), ...queued, wait],
  watch: [end],
  tables: ["orchestration_v2_effect_outbox"],
  ...over,
});
const failed = (input) => says("turnFailed", { message: "It broke.", ...input });
const stopped = [
  ...thread,
  ...running(1),
  queue(2),
  queue(3),
  other("run.interrupt", { runId: run(1), holdQueue: true }),
  says("turnInterrupted"),
  work,
  wait,
];

export default [
  completes("completed", [queue(2)]),
  completes("completed-two", [queue(2), queue(3, { attachments: [image] })]),
  completes("completed-alone", []),
  completes("changed-model", [queue(2, { modelSelection: sonnet })]),
  completes("changed-model-restarts", [queue(2, { modelSelection: sonnet })], {
    providers: agents({ selectionTransition: { type: "restart_session" } }),
  }),
  completes("changed-model-refused", [queue(2, { modelSelection: sonnet })], {
    providers: agents({ selectionTransition: { type: "reject", reason: "No." } }),
  }),
  completes("model-changed-meanwhile", [
    queue(2),
    other("thread.model-selection.set", { modelSelection: sonnet }),
  ]),
  completes("fresh-context", [queue(2, { freshContext: true })]),
  completes("fresh-then-later", [queue(2, { freshContext: true }), queue(3)]),
  completes("from-agent", [queue(2, agent)]),
  completes("scheduled", [
    queue(2, { scheduledTaskId: "scheduled-task:1", creationSource: "server" }),
  ]),
  {
    // Claude has no paused goals, and the thread moved to it while the command waited.
    name: "goal-unsupported",
    providers: agents({}, { codex: {} }),
    prepare: [
      ...thread,
      ...running(1, { modelSelection: codex }),
      queue(2, { text: "/goal pause" }),
      other("run.interrupt", { runId: run(1), holdQueue: true }),
      says("turnInterrupted"),
      work,
      other("thread.model-selection.set", { modelSelection: opus }),
      wait,
    ],
    watch: [other("queue.resume")],
    tables: ["orchestration_v2_effect_outbox"],
  },
  completes("other-provider", [queue(2, { modelSelection: codex })], {
    providers: agents({}, { codex: {} }),
  }),
  {
    name: "second-of-fresh",
    prepare: [
      ...thread,
      ...running(1),
      queue(2, { freshContext: true }),
      queue(3),
      says("turnCompleted"),
      work,
      wait,
      says("turnRunning"),
      says("turnCompleted"),
      wait,
    ],
    watch: [work],
    tables: ["orchestration_v2_effect_outbox"],
  },
  ends("failed", [queue(2), queue(3)], failed({ class: "provider_error" })),
  ends("failed-validation", [queue(2)], failed({ class: "validation_error" })),
  ends("failed-other-provider", [queue(2, { modelSelection: codex })], failed({ class: "provider_error" }), {
    providers: agents({}, { codex: {} }),
  }),
  ends("usage-limit", [queue(2)], failed({ class: "usage_limit", resetInMs: 3_600_000 })),
  ends("interrupted", [queue(2), other("run.interrupt", { runId: run(1) })], says("turnInterrupted")),
  {
    name: "resumed",
    prepare: stopped,
    watch: [other("queue.resume")],
    tables: ["orchestration_v2_effect_outbox"],
  },
  {
    name: "chosen",
    prepare: stopped,
    watch: [other("queued-run.start", { runId: run(3) })],
    tables: ["orchestration_v2_effect_outbox"],
  },
  {
    // Run 3 went first, so run 2 gets an ordinal after it.
    name: "overtaken",
    prepare: [
      ...stopped,
      other("queued-run.start", { runId: run(3) }),
      work,
      says("turnRunning"),
      says("turnCompleted"),
      wait,
    ],
    watch: [work],
    tables: ["orchestration_v2_effect_outbox"],
  },
  {
    // The agent's message no longer waits for a person once a later run completed.
    name: "hold-released",
    prepare: [
      ...thread,
      ...running(1),
      queue(2, agent),
      other("run.interrupt", { runId: run(1), holdQueue: true }),
      says("turnInterrupted"),
      work,
      wait,
      send(3, { ...agent, dispatchMode: { type: "start_immediately" } }),
      work,
      says("turnRunning"),
      says("turnCompleted"),
      wait,
    ],
    watch: [work],
    tables: ["orchestration_v2_effect_outbox"],
  },
];
