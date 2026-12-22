// Stored threads and what happens around one effect. Records are as upstream
// stores them (encoded). tests/it/world.rs plays the same scenarios.

export const at = (second) => `2026-01-02T03:04:${String(second).padStart(2, "0")}.000Z`;
const driver = "claudeAgent";
const instance = "claude-1";
const thread = "thread:1";
const session = "provider-session:claude-1";
const main = "provider-thread:main";
const turn = "provider-turn:claudeAgent:native-1";
const run = "run:thread%3A1:1";
const attempt = "run-attempt:1:1";
const request = "runtime-request:1";
const model = { instanceId: instance, model: "claude-test" };

export const appThread = {
  createdBy: "user",
  creationSource: "web",
  id: thread,
  projectId: "project:1",
  title: "A thread",
  providerInstanceId: instance,
  modelSelection: model,
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  activeProviderThreadId: main,
  lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: thread },
  forkedFrom: null,
  createdAt: at(0),
  updatedAt: at(0),
  archivedAt: null,
  settledOverride: null,
  settledAt: null,
  lastVisitedAt: null,
  deletedAt: null,
};

const providerThread = (patch = {}) => ({
  id: main,
  driver,
  providerInstanceId: instance,
  providerSessionId: session,
  appThreadId: thread,
  ownerNodeId: null,
  nativeThreadRef: { driver, nativeId: "native-thread", strength: "strong" },
  nativeConversationHeadRef: null,
  status: "active",
  firstRunOrdinal: 1,
  lastRunOrdinal: 1,
  handoffIds: [],
  forkedFrom: null,
  createdAt: at(0),
  updatedAt: at(1),
  ...patch,
});

const providerTurn = (patch = {}) => ({
  id: turn,
  providerThreadId: main,
  nodeId: "node:root:1",
  runAttemptId: attempt,
  nativeTurnRef: { driver, nativeId: "native-1", strength: "strong" },
  ordinal: 1,
  status: "running",
  startedAt: at(1),
  completedAt: null,
  ...patch,
});

const runAttempt = (patch = {}) => ({
  id: attempt,
  runId: run,
  attemptOrdinal: 1,
  rootNodeId: "node:root:1",
  providerInstanceId: instance,
  providerThreadId: main,
  providerTurnId: turn,
  reason: "initial",
  status: "running",
  startedAt: at(1),
  completedAt: null,
  ...patch,
});

const storedRun = (patch = {}) => ({
  id: run,
  threadId: thread,
  ordinal: 1,
  providerInstanceId: instance,
  modelSelection: model,
  providerThreadId: main,
  userMessageId: "message:first",
  rootNodeId: "node:root:1",
  activeAttemptId: attempt,
  status: "running",
  requestedAt: at(0),
  startedAt: at(1),
  completedAt: null,
  checkpointId: null,
  contextHandoffId: null,
  ...patch,
});

const message = (patch = {}) => ({
  createdBy: "user",
  creationSource: "web",
  id: "message:steer",
  threadId: thread,
  runId: run,
  nodeId: "node:root:1",
  role: "user",
  text: "Also add a test.",
  attachments: [],
  streaming: false,
  createdAt: at(4),
  updatedAt: at(4),
  ...patch,
});

const runtimeRequest = (patch = {}) => ({
  id: request,
  nodeId: "node:request:1",
  providerTurnId: turn,
  nativeRequestRef: null,
  kind: "command",
  status: "resolved",
  responseCapability: { type: "live", providerSessionId: session },
  createdAt: at(2),
  resolvedAt: at(3),
  ...patch,
});

const records = (patch = {}) => ({
  thread: appThread,
  attempts: [runAttempt()],
  providerThreads: [providerThread()],
  providerTurns: [providerTurn()],
  ...patch,
});
const over = { status: "completed", completedAt: at(5) };
const stop = {
  type: "provider-turn.interrupt",
  providerSessionId: session,
  providerThreadId: main,
  providerTurnId: turn,
};
const stopSubagent = { ...stop, subagent: { id: "node:subagent:1", nativeTaskId: "task-1" } };
const answer = (patch = {}) => ({
  type: "runtime-request.respond",
  providerSessionId: session,
  requestId: request,
  ...patch,
});
const asked = (patch) => records({ runtimeRequests: [runtimeRequest(patch)] });

// `ends`: what of the turn is over how many milliseconds after the effect began;
// 0 is inside the agent's own answer.
const interrupts = [
  { name: "stop, ends at once", ends: [{ at: 0, turn: true, attempt: true }] },
  {
    name: "stop, ends later",
    ends: [
      { at: 300, turn: true },
      { at: 800, attempt: true },
    ],
  },
  { name: "stop, the turn never ends", ends: [{ at: 300, turn: true }] },
  { name: "stop, ends too late", ends: [{ at: 2500, turn: true, attempt: true }] },
  { name: "stop, nothing is heard" },
  {
    name: "stop, turn without a run",
    records: records({ attempts: [], providerTurns: [providerTurn({ runAttemptId: null })] }),
    ends: [{ at: 300, turn: true }],
  },
  { name: "stop, turn over", records: records({ providerTurns: [providerTurn(over)] }) },
  {
    name: "stop, turn not begun",
    records: records({ providerTurns: [providerTurn({ status: "pending", startedAt: null })] }),
  },
  { name: "stop, session gone", live: false },
  {
    name: "stop, session and turn gone",
    live: false,
    records: records({ providerTurns: [providerTurn(over)] }),
  },
  { name: "stop, not confirmed", agent: { interrupt: "timeout" } },
  { name: "stop, refused", agent: { interrupt: "the agent said no" }, willRetry: true },
  { name: "stop, refused for the last time", agent: { interrupt: "the agent said no" } },
  { name: "stop, agent has no such turn", agent: { interrupt: "Provider turn x is not active." } },
  {
    name: "stop, agent is being ended",
    agent: { interrupt: "Hard teardown is already in progress" },
  },
  {
    name: "stop, agent had stopped",
    agent: { interrupt: "A prior Stop; treating as already interrupted" },
  },
  { name: "stop, command refused", dispatchFails: true },
  { name: "stop, not confirmed, command refused", agent: { interrupt: "timeout" }, dispatchFails: true },
  { name: "stop, no provider thread", records: records({ providerThreads: [] }) },
  { name: "stop, no turn", records: records({ providerTurns: [] }) },
  {
    name: "stop, other session",
    records: records({ providerThreads: [providerThread({ providerSessionId: "provider-session:2" })] }),
  },
  {
    name: "stop, no session",
    records: records({ providerThreads: [providerThread({ providerSessionId: null })] }),
  },
  {
    name: "stop, turn of another provider thread",
    records: records({ providerTurns: [providerTurn({ providerThreadId: "provider-thread:2" })] }),
  },
].map((scenario) => ({ request: stop, ...scenario }));

const outcome = { status: "cancelled", completedAt: at(9), result: null };
const subagents = [
  { name: "stop a subagent", agent: { subagent: outcome } },
  {
    name: "stop a subagent that finished",
    agent: { subagent: { status: "completed", completedAt: at(9), result: "Done." } },
    records: records({ providerTurns: [providerTurn(over)] }),
  },
  { name: "stop a subagent, no outcome", agent: { subagent: null } },
  { name: "stop a subagent, not supported" },
  { name: "stop a subagent, session gone", live: false, agent: { subagent: outcome } },
  { name: "stop a subagent, refused", agent: { subagent: "Provider turn x is not active." } },
  { name: "stop a subagent, not confirmed", agent: { subagent: "timeout" } },
  { name: "stop a subagent, no turn", agent: { subagent: null }, records: records({ providerTurns: [] }) },
].map((scenario) => ({ request: stopSubagent, ...scenario }));

const answers = [
  { name: "answer: accept", request: answer({ decision: "accept" }) },
  { name: "answer: for the session", request: answer({ decision: "acceptForSession" }) },
  {
    name: "answer: decline with feedback",
    request: answer({ decision: "decline", feedback: "Use the other file." }),
  },
  {
    name: "answer: a question",
    request: answer({ answers: { "Which one?": ["The first", "The second"], Name: "x" } }),
  },
  { name: "answer: nothing", request: answer() },
  { name: "answer: no such request", records: records() },
  { name: "answer: no such request, will retry", records: records(), willRetry: true },
  { name: "answer: not stored yet", records: asked({ status: "pending", resolvedAt: null }) },
  { name: "answer: expired", records: asked({ status: "expired" }) },
  {
    name: "answer: by message",
    records: asked({ responseCapability: { type: "message" } }),
  },
  {
    name: "answer: not resumable",
    records: asked({ responseCapability: { type: "not_resumable", reason: "gone" } }),
  },
  {
    name: "answer: other session",
    records: asked({
      responseCapability: { type: "live", providerSessionId: "provider-session:2" },
    }),
  },
  { name: "answer: session gone", live: false },
  { name: "answer: session gone, will retry", live: false, willRetry: true },
  { name: "answer: agent refuses", agent: { respond: "the agent said no" } },
  { name: "answer: agent refuses, will retry", agent: { respond: "no" }, willRetry: true },
  { name: "answer: agent refuses, command too", agent: { respond: "no" }, dispatchFails: true },
].map((scenario) => ({ request: answer({ decision: "accept" }), records: asked(), ...scenario }));

const live = { runs: [storedRun()], messages: [message()] };
const steer = {
  type: "provider-turn.steer",
  providerSessionId: session,
  providerThreadId: main,
  providerTurnId: turn,
  messageId: "message:steer",
  steerFollowUpAfterRunOrdinal: 1,
};
const other = { instanceId: instance, model: "claude-other", options: [{ id: "effort", value: "high" }] };
const sent = (patch) => records({ ...live, messages: [message(patch)] });
const nextAttempt = "run-attempt:1:2";
const betweenTurns = records({ ...live, providerTurns: [providerTurn(over)] });
const runOver = records({
  messages: [message()],
  runs: [storedRun(over)],
  providerTurns: [providerTurn(over)],
});

const completion = { parentRunId: run, generation: 2, taskIds: ["node:task:1", "node:task:2"] };
const delivery = { generation: 2, messageId: "message:steer", taskIds: completion.taskIds };
const cohort = (patch = {}) => ({ disposition: "open", nextGeneration: 3, delivery, ...patch });
const tasks = (delegatedCompletion, patch = {}) =>
  records({
    messages: [
      message({
        createdBy: "agent",
        creationSource: "server",
        text: "Two tasks finished, with this long result.",
        delegatedCompletion: completion,
      }),
    ],
    runs: [storedRun({ delegatedCompletion })],
    ...patch,
  });
const launched = {
  outcome: "completed",
  summary: "The thread finished",
  source: { kind: "system", launchedThreadId: "thread:9" },
};
const long = "Please look at the failing check of the other branch. ".repeat(6);

// A message with chips and a quoted answer, as the web app stores one.
const chips = {
  text: "[Assistant quote](t3-citation://v1/env-1/thread%3A1/message%3Aanswer?text=Use+the+queue&start=0&end=13&prefix=&suffix=) like ![shot.png](t3-context://v1/image/img_1) says, see [queue.rs](t3-context://v1/mention/mention_1) [gone](t3-context://v1/skill/skill_gone)",
  attachments: [
    { type: "image", id: "thread-1-img-1", name: "shot.png", mimeType: "image/png", sizeBytes: 68 },
  ],
  context: {
    version: 1,
    records: [
      {
        version: 1,
        contextId: "img_1",
        label: "shot.png",
        kind: "image",
        attachmentId: "thread-1-img-1",
        name: "shot.png",
        mimeType: "image/png",
        sizeBytes: 68,
      },
      { version: 1, contextId: "mention_1", label: "queue.rs", kind: "mention", path: "src/queue.rs" },
    ],
  },
};

const steers = [
  { name: "steer" },
  { name: "steer with a model", request: { ...steer, modelSelection: other } },
  {
    name: "steer with a file",
    records: sent({
      attachments: [
        { type: "file", id: "attachment-1", name: "a.txt", mimeType: "text/plain", sizeBytes: 3 },
      ],
    }),
  },
  {
    name: "steer from another thread",
    records: sent({ createdBy: "agent", creationSource: "mcp", senderThreadId: "thread:2" }),
  },
  {
    name: "steer from another thread, as a reference",
    agent: { references: true },
    records: sent({ createdBy: "agent", creationSource: "mcp", senderThreadId: "thread:2", text: long }),
  },
  {
    name: "steer from a schedule",
    records: sent({ creationSource: "server", scheduledTaskId: "schedule:1" }),
  },
  {
    name: "steer: a launched thread finished",
    records: sent({ createdBy: "agent", creationSource: "server", notification: launched }),
  },
  { name: "steer between two turns", records: betweenTurns },
  {
    name: "steer, agent asked for a pending turn",
    records: records({ ...live, providerTurns: [providerTurn({ status: "pending" })] }),
  },
  { name: "steer, run over", records: runOver },
  {
    name: "steer, run over, with a model",
    request: { ...steer, modelSelection: other },
    records: runOver,
  },
  { name: "steer, run over, agent disabled", records: runOver, disabled: true },
  { name: "steer, run over, command refused", records: runOver, dispatchFails: true },
  {
    name: "steer, run interrupted",
    records: records({
      messages: [message()],
      runs: [storedRun({ status: "interrupted", completedAt: at(5) })],
      providerTurns: [providerTurn({ status: "interrupted", completedAt: at(5) })],
    }),
  },
  {
    name: "steer, a new attempt runs",
    records: records({
      messages: [message()],
      runs: [storedRun({ activeAttemptId: nextAttempt })],
      attempts: [runAttempt(over), runAttempt({ id: nextAttempt, attemptOrdinal: 2 })],
      providerTurns: [providerTurn(over)],
    }),
  },
  {
    name: "steer, a new attempt runs beside the turn",
    records: records({
      messages: [message()],
      runs: [storedRun({ activeAttemptId: nextAttempt })],
      attempts: [runAttempt(), runAttempt({ id: nextAttempt, attemptOrdinal: 2 })],
    }),
  },
  { name: "steer, session gone", live: false, records: records(live) },
  { name: "steer, session gone, run over", live: false, records: runOver },
  { name: "steer, no message", records: records({ ...live, messages: [] }) },
  { name: "steer, run over, no message", records: { ...runOver, messages: [] } },
  { name: "steer, no turn", records: records({ ...live, providerTurns: [] }) },
  {
    name: "steer, other session",
    records: records({
      ...live,
      providerThreads: [providerThread({ providerSessionId: "provider-session:2" })],
    }),
  },
  { name: "steer with chips", records: sent(chips) },
  {
    name: "steer with chips from another thread",
    records: sent({ ...chips, createdBy: "agent", creationSource: "mcp", senderThreadId: "thread:2" }),
  },
  {
    name: "steer with chips from another thread, references preferred",
    agent: { references: true },
    records: sent({
      ...chips,
      createdBy: "agent",
      creationSource: "mcp",
      senderThreadId: "thread:2",
      text: `${long}[queue.rs](t3-context://v1/mention/mention_1)`,
    }),
  },
  { name: "steer with chips, declined", agent: { steer: "declined" }, records: sent(chips) },
  { name: "steer, declined", agent: { steer: "declined" } },
  {
    name: "steer, declined, everything the message has",
    agent: { steer: "declined" },
    request: { ...steer, modelSelection: other, steerFollowUpAfterRunOrdinal: 4 },
    records: sent({
      createdBy: "agent",
      creationSource: "mcp",
      senderThreadId: "thread:2",
      linkedSender: { environmentId: "environment:2", threadId: "thread:2", title: "A linked thread" },
      scheduledTaskId: "schedule:1",
      notification: launched,
      context: { version: 1, records: [] },
    }),
  },
  {
    name: "steer, declined, without an ordinal",
    agent: { steer: "declined" },
    request: { ...steer, steerFollowUpAfterRunOrdinal: undefined },
  },
  { name: "steer, declined, message without a run", agent: { steer: "declined" }, records: sent({ runId: null }) },
  { name: "steer, refused", agent: { steer: "the agent said no" } },
  { name: "steer, not supported", agent: { steer: "unsupported" } },
  { name: "steer, turn completed meanwhile", agent: { steer: "too late", turn: "completed" } },
  { name: "steer, turn stopped meanwhile", agent: { steer: "too late", turn: "interrupted" } },
  { name: "steer, task results", records: tasks(cohort()) },
  { name: "steer, task results as a reference", agent: { references: true }, records: tasks(cohort()) },
  { name: "steer, task results, command refused", records: tasks(cohort()), dispatchFails: true },
  { name: "steer, task results, run over", records: tasks(cohort(), { providerTurns: [providerTurn(over)], runs: [storedRun({ ...over, delegatedCompletion: cohort() })] }) },
  { name: "steer, task results, stopped", records: tasks(cohort({ disposition: "stopped" })) },
  { name: "steer, task results, no cohort", records: tasks(undefined) },
  { name: "steer, task results, delivered", records: tasks(cohort({ delivery: null })) },
  {
    name: "steer, task results, older generation",
    records: tasks(cohort({ delivery: { ...delivery, generation: 3 } })),
  },
  {
    name: "steer, task results, other message",
    records: tasks(cohort({ delivery: { ...delivery, messageId: "message:other" } })),
  },
  {
    name: "steer, task results, no tasks",
    records: tasks(cohort({ delivery: { ...delivery, taskIds: [] } })),
  },
].map((scenario) => ({ request: steer, records: records(live), ...scenario }));

const applyModel = {
  type: "provider-session.apply-model-selection",
  providerSessionId: session,
  providerThreadId: main,
  modelSelection: other,
};
const models = [
  { name: "model" },
  { name: "model, session cannot", agent: { applies: false } },
  { name: "model, session gone", live: false },
  { name: "model, refused", agent: { apply: "the agent said no" } },
  { name: "model, no run", records: records() },
  { name: "model, run over", records: runOver },
  { name: "model, between two turns", records: betweenTurns },
  {
    name: "model, other provider thread",
    request: { ...applyModel, providerThreadId: "provider-thread:2" },
  },
  {
    name: "model, other session",
    records: records({
      ...live,
      providerThreads: [providerThread({ providerSessionId: "provider-session:2" })],
    }),
  },
  {
    name: "model, turn of another node",
    records: records({ ...live, providerTurns: [providerTurn({ nodeId: "node:2" })] }),
  },
  {
    name: "model, turn of an older attempt",
    records: records({ ...live, runs: [storedRun({ activeAttemptId: nextAttempt })] }),
  },
].map((scenario) => ({ request: applyModel, records: records(live), ...scenario }));

const titles = [
  { name: "title" },
  { name: "title, turn over", records: records({ providerTurns: [providerTurn(over)] }) },
  { name: "title, session cannot", agent: { applies: false } },
  { name: "title, session gone", live: false },
  { name: "title, refused", agent: { apply: "the agent said no" } },
  {
    name: "title, no session",
    records: records({ providerThreads: [providerThread({ providerSessionId: null })] }),
  },
  { name: "title, no provider thread", records: records({ providerThreads: [] }) },
  {
    name: "title, only another provider thread",
    records: records({ providerThreads: [providerThread({ id: "provider-thread:2" })] }),
  },
].map((scenario) => ({
  request: { type: "provider-session.apply-thread-title", title: "A better title" },
  ...scenario,
}));

const detach = { type: "provider-session.detach", providerSessionId: session };
const handOff = {
  ...detach,
  detail: "The thread moves to another session.",
  handoffProviderThread: providerThread(),
  handoffRunId: run,
};
const waiting = (patch) => records({ runs: [storedRun({ status: "starting", ...patch })] });
const detaches = [
  { name: "detach" },
  { name: "detach, archived", request: { ...detach, detail: "Archived", revokeMcpCredential: true } },
  { name: "detach, refused", agent: { detach: "the agent said no" } },
  { name: "hand off", request: handOff, records: waiting() },
  { name: "hand off, no run", request: handOff },
  { name: "hand off, run runs", request: handOff, records: records({ runs: [storedRun()] }) },
  { name: "hand off, no attempt", request: handOff, records: waiting({ activeAttemptId: null }) },
  { name: "hand off, no root node", request: handOff, records: waiting({ rootNodeId: null }) },
  {
    name: "hand off, not released",
    request: handOff,
    records: waiting(),
    agent: { detach: "the agent said no" },
  },
  {
    name: "hand off, not released, run cannot fail",
    request: handOff,
    records: waiting(),
    agent: { detach: "the agent said no", failRun: "the disk is full" },
  },
  {
    name: "hand off without a run",
    request: { ...detach, handoffProviderThread: providerThread() },
  },
].map((scenario) => ({ request: detach, ...scenario }));

const all = [
  ...interrupts,
  ...subagents,
  ...answers,
  ...steers,
  ...models,
  ...titles,
  ...detaches,
].map((scenario) => ({ records: records(), ...scenario }));
// As JSON, so that an absent field is not one that is `undefined`.
export const scenarios = JSON.parse(JSON.stringify(all));
