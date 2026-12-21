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

export const scenarios = [...interrupts, ...subagents, ...answers].map((scenario) => ({
  records: records(),
  ...scenario,
}));
