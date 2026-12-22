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
const home = { instanceId: "claude_home", model: "claude-opus-5-5" };
const accounts = (over = {}) => ({
  claudeAgent: { ...over },
  claude_home: { driver: "claudeAgent", ...over },
});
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
/** What an import leaves in a thread. */
const imported = [
  {
    sql: "UPDATE orchestration_v2_projection_threads SET payload_json = json_set(payload_json, '$.historyOrigin', 'v1_import')",
  },
  {
    events: [
      {
        type: "turn-item.updated",
        threadId,
        payload: {
          id: "turn-item:imported",
          threadId,
          runId: null,
          nodeId: null,
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: 1,
          status: "completed",
          title: null,
          startedAt: null,
          completedAt: null,
          updatedAt: "1970-01-01T00:00:00.000Z",
          type: "user_message",
          createdBy: "user",
          creationSource: "web",
          messageId: "message:imported",
          inputIntent: "turn_start",
          text: "Old question",
          attachments: [],
        },
      },
    ],
  },
];
/** The same steps in another thread, with other ids. */
const elsewhere = (thread, steps) =>
  steps.map((step) => {
    if (step.emit) return { emit: [step.emit[0], thread, ...step.emit.slice(2)] };
    if (!step.dispatch) return step;
    const { commandId, messageId } = step.dispatch;
    const named = messageId && { messageId: `${messageId}:${thread}` };
    return { dispatch: { ...step.dispatch, threadId: thread, commandId: `${commandId}:${thread}`, ...named } };
  });
/** This thread is a fork of another one's only turn. */
const forked = () => [
  ...elsewhere("thread:source", [...thread, ...running(1), says("assistantMessage", "Done"), says("turnCompleted"), work, wait]),
  {
    dispatch: {
      type: "thread.fork",
      commandId: "command:fork",
      sourceThreadId: "thread:source",
      targetThreadId: threadId,
      sourcePoint: { type: "latest_stable" },
      createdBy: "user",
      creationSource: "web",
    },
  },
  wait,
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

/** Claude says which messages it read; here it never does. */
const reports = agents({ reportsSteerAcceptance: true });
const steer = (n, over) => [send(n, { deliveryIntent: "auto", ...over }), work, wait];
/** The first run is active, `sent` happens meanwhile, and the turn ends. */
const unread = (name, sent, over = {}) => ({
  name,
  providers: reports,
  prepare: [...thread, ...running(1), ...sent, says("turnCompleted"), wait],
  watch: [work],
  tables: ["orchestration_v2_effect_outbox"],
  ...over,
});

const joins = { dispatchMode: { type: "steer_active", targetRunId: run(1) } };

/** This thread, and the one whose agent sends into it. */
const withSender = [
  thread[0],
  ...elsewhere("thread:other", thread.slice(1)),
  ...thread.slice(1),
];
/** Stop ends the turn that took what `sent` put into it. */
const dropped = (name, sent, over = {}) => ({
  name,
  providers: reports,
  prepare: [...withSender, ...running(1), ...sent, other("run.interrupt", { runId: run(1), holdQueue: true }), wait],
  watch: [says("turnInterrupted")],
  tables: ["orchestration_v2_effect_outbox"],
  ...over,
});

const failedStart = (n) => ({ run: [threadId, run(n), { status: "failed", completedAt: "1970-01-01T00:00:09.000Z" }] });
/** The server stops during the first run and goes on with it in the second. */
const restarted = [{ restart: true }, { work: 1 }];
const carriesOn = (name, before, n = 2) => ({
  name,
  prepare: [...thread, ...running(1), wait, ...before.flat()],
  watch: [failedStart(n)],
  tables: ["orchestration_v2_effect_outbox"],
});

/** A recording as a phone sends it. */
const voice = {
  type: "file",
  id: "attachment-voice",
  name: "recording-1700000000000-1200ms.m4a",
  mimeType: "audio/mp4",
  sizeBytes: 5000,
};
const spoken = "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]";
/** A thread no one has named, so that its first message titles it. */
const unnamed = thread.map((step) =>
  step.dispatch ? { dispatch: { ...step.dispatch, title: "New thread" } } : step,
);
/** The turn that the first message opened completes. */
const opened = (name, over, sent = [], more = {}) => ({
  name,
  prepare: [...unnamed, ...running(1, { titleSeed: "Voice message", ...over }), ...sent, says("assistantMessage", "You asked for a list."), says("turnCompleted"), wait],
  watch: [work],
  tables: ["orchestration_v2_effect_outbox"],
  ...more,
});
/** The recording's chip as the composer writes it, and its record. */
const chip = "[recording](t3-context://v1/file/context-voice)";
const chips = {
  version: 1,
  records: [
    {
      version: 1,
      kind: "file",
      contextId: "context-voice",
      label: "recording",
      attachmentId: "attachment-voice",
      name: voice.name,
      mimeType: voice.mimeType,
      sizeBytes: voice.sizeBytes,
    },
  ],
};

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
  // Two accounts of one agent.
  completes("account", [queue(2, { modelSelection: home })], { providers: accounts() }),
  completes("account-shared-home", [queue(2, { modelSelection: home })], {
    providers: accounts({ continuationKey: "claude:home:/shared" }),
  }),
  completes("account-shared-home-busy", [queue(2, { modelSelection: home }), queue(3)], {
    providers: accounts({ continuationKey: "claude:home:/shared", backgroundWork: true }),
  }),
  completes("account-busy", [queue(2, { modelSelection: home })], {
    providers: accounts({ backgroundWork: true }),
  }),
  completes("account-fresh", [queue(2, { modelSelection: home, freshContext: true })], {
    providers: accounts(),
  }),
  completes("account-not-told", [queue(2, { modelSelection: home })], {
    providers: accounts({ capabilities: { context: { canConsumeHandoffSummaries: false } } }),
  }),
  {
    // The second message goes to the other account, and the third one back.
    name: "account-back",
    providers: accounts(),
    prepare: [
      ...thread,
      ...running(1),
      queue(2, { modelSelection: home }),
      queue(3, { modelSelection: opus }),
      says("turnCompleted"),
      work,
      wait,
      says("turnRunning"),
      says("assistantMessage", "Here now"),
      says("turnCompleted"),
      wait,
    ],
    watch: [work],
    tables: ["orchestration_v2_effect_outbox"],
  },
  {
    // An import's first message failed; the next one is told again.
    name: "imported",
    prepare: [...thread, ...imported, ...running(1), queue(2), wait],
    watch: [failed({ class: "validation_error" })],
    tables: ["orchestration_v2_effect_outbox"],
  },
  completes("imported-account", [queue(2, { modelSelection: home })], {
    providers: accounts(),
    prepare: [
      ...thread,
      ...imported,
      ...running(1),
      queue(2, { modelSelection: home }),
      wait,
      says("turnCompleted"),
      wait,
    ],
  }),
  completes("forked", [queue(2)], {
    prepare: [...forked(), ...running(1), queue(2), wait, says("turnCompleted"), wait],
  }),
  // The other account is told what the fork took over too.
  completes("forked-account", [queue(2, { modelSelection: home })], {
    providers: accounts(),
    prepare: [
      ...forked(),
      ...running(1),
      queue(2, { modelSelection: home }),
      wait,
      says("turnCompleted"),
      wait,
    ],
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
  unread("unread", steer(2)),
  unread("unread-in-order", [...steer(2), queue(3), ...steer(4), queue(5)]),
  unread("unread-other-model", steer(2, { modelSelection: sonnet })),
  unread("unread-files", steer(2, { attachments: [image], text: "Look" })),
  unread("unread-from-agent", steer(2, agent)),
  unread("unread-promoted", [
    queue(2),
    queue(3),
    other("queued-message.promote-to-steer", { queuedRunId: run(3), targetRunId: run(1) }),
    work,
    wait,
  ]),
  unread("unread-thread-moved-on", [
    ...steer(2),
    other("thread.model-selection.set", { modelSelection: sonnet }),
  ]),
  // An older server refused the first id for good.
  unread("unread-refused-before", [
    ...steer(2),
    {
      sql: `INSERT INTO orchestration_command_receipts
        (command_id, aggregate_kind, aggregate_id, accepted_at, result_sequence, status, error, command_type)
        VALUES ('command:unread-steer:${run(1)}:message:2', 'thread', '${threadId}',
          '1970-01-01T00:00:01.000Z', 0, 'rejected', 'No.', 'message.dispatch')`,
    },
  ], { tables: ["orchestration_v2_effect_outbox", "orchestration_command_receipts"] }),
  unread("unread-failed", [...steer(2), queue(3)], {
    prepare: [...thread, ...running(1), ...steer(2), queue(3), wait],
    watch: [failed()],
  }),
  // Stop reached the run, so nobody knows whether the agent read it.
  unread("unread-stopped", [], {
    prepare: [
      ...thread,
      ...running(1),
      ...steer(2),
      queue(3),
      other("run.interrupt", { runId: run(1), holdQueue: true }),
      wait,
    ],
    watch: [says("turnInterrupted")],
  }),
  unread("unread-stopped-goes-on", [], {
    prepare: [
      ...thread,
      ...running(1),
      ...steer(2),
      queue(3),
      other("run.interrupt", { runId: run(1) }),
      wait,
    ],
    watch: [says("turnInterrupted")],
  }),
  // The agent that sent the steer hears that it may not have arrived.
  dropped("dropped-steer", steer(2, agent)),
  dropped("dropped-steer-promoted", [
    queue(2, agent),
    other("queued-message.promote-to-steer", { queuedRunId: run(2), targetRunId: run(1) }),
    work,
    wait,
  ]),
  dropped("dropped-steer-archived", [
    ...steer(2, agent),
    { dispatch: { type: "thread.archive", commandId: "command:archive-other", threadId: "thread:other" } },
  ]),
  // A notice for each message.
  dropped("dropped-steer-two", [...steer(2, agent), ...steer(3, agent)]),
  // Two messages wait for the turn that starts, one for a turn of its own.
  {
    name: "parked",
    prepare: [
      ...thread,
      send(1),
      queue(2),
      send(3, joins),
      send(4, joins),
      other("queued-run.reorder", { runId: run(4), beforeRunId: run(2) }),
      work,
      wait,
    ],
    watch: [says("turnRunning")],
  },
  // The agent did not start when the server went on with a turn: the turn is still
  // owed, twice.
  carriesOn("continuation-retried", [restarted]),
  carriesOn("continuation-retried-again", [restarted, failedStart(2), wait, { advance: 60_000 }, { work: 2 }], 3),
  carriesOn("continuation-given-up", [
    restarted,
    failedStart(2),
    { advance: 60_000 },
    { work: 2 },
    failedStart(3),
    { advance: 180_000 },
    { work: 2 },
  ], 4),
  carriesOn("continuation-stopped", [restarted, other("run.interrupt", { runId: run(2) })]),
  carriesOn("continuation-ran", [restarted, work, says("turnRunning")]),
  // A thread opened by a voice message is titled again from the conversation.
  opened("voice-title", { text: spoken, attachments: [voice] }),
  opened("voice-title-chips", { text: chip, context: chips, attachments: [voice] }),
  opened("voice-title-words", { text: `${chip} and in writing`, context: chips, attachments: [voice] }),
  opened("voice-title-picture", { text: spoken, attachments: [voice, image] }),
  opened("voice-title-renamed", { text: spoken, attachments: [voice] }, [
    other("thread.metadata.update", { title: "Mine" }),
  ]),
];
