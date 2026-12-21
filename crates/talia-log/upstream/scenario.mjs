// The steps record.mjs runs through upstream and tests/it/parity.rs runs
// through talia. Everything in them is made up.

const at = (second) => `2026-12-21T10:00:${String(second).padStart(2, "0")}.000Z`;
const AT = at(0);
const THREAD = "thread:a";

const thread = (id, fields = {}) => ({
  id,
  projectId: "project:1",
  title: "Naïve café — ✓",
  providerInstanceId: "claude",
  modelSelection: { instanceId: "claude", model: "a-model" },
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  createdBy: "user",
  creationSource: "web",
  activeProviderThreadId: null,
  lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: id },
  forkedFrom: null,
  createdAt: AT,
  updatedAt: AT,
  archivedAt: null,
  deletedAt: null,
  ...fields,
});

const run = (fields = {}) => ({
  id: "run:1",
  threadId: THREAD,
  ordinal: 1,
  providerInstanceId: "claude",
  modelSelection: { instanceId: "claude", model: "a-model" },
  providerThreadId: "provider-thread:1",
  userMessageId: "message:1",
  rootNodeId: "node:1",
  activeAttemptId: "attempt:1",
  status: "running",
  requestedAt: AT,
  startedAt: AT,
  completedAt: null,
  checkpointId: null,
  contextHandoffId: null,
  ...fields,
});

const node = (id, status, fields = {}) => ({
  id,
  threadId: THREAD,
  runId: "run:1",
  parentNodeId: null,
  rootNodeId: "node:1",
  kind: "root_turn",
  status,
  countsForRun: true,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  runtimeRequestId: null,
  checkpointScopeId: null,
  startedAt: AT,
  completedAt: null,
  ...fields,
});

const providerThread = (fields = {}) => ({
  id: "provider-thread:1",
  driver: "claudeAgent",
  providerInstanceId: "claude",
  providerSessionId: null,
  appThreadId: THREAD,
  ownerNodeId: null,
  nativeThreadRef: { driver: "claudeAgent", nativeId: "native-1", strength: "strong" },
  nativeConversationHeadRef: null,
  status: "idle",
  firstRunOrdinal: 1,
  lastRunOrdinal: 1,
  handoffIds: [],
  forkedFrom: null,
  pendingBackgroundTasks: [],
  contextUsage: null,
  nativeMetadata: null,
  goal: null,
  createdAt: AT,
  updatedAt: AT,
  ...fields,
});

const itemBase = (id, type, status, fields = {}) => ({
  id,
  threadId: THREAD,
  runId: "run:1",
  nodeId: null,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal: 0,
  status,
  title: null,
  startedAt: null,
  completedAt: null,
  updatedAt: AT,
  type,
  ...fields,
});

const tool = (status, fields = {}) =>
  itemBase("item:tool", "dynamic_tool", status, {
    toolName: "mcp__example",
    input: { z: 1, a: "two", big: 1e21 },
    ...fields,
  });

const reply = (id, text) =>
  itemBase(id, "assistant_message", "completed", {
    messageId: "message:2",
    text,
    streaming: false,
  });

const ask = (status, fields = {}) =>
  itemBase("item:ask", "user_input_request", status, {
    requestId: "request:1",
    questions: [],
    ...fields,
  });

const interruptRequest = itemBase("item:interrupt", "run_interrupt_request", "completed", {
  message: "Stop",
});

const request = (status, fields = {}) => ({
  id: "request:1",
  nodeId: "node:ask",
  providerTurnId: null,
  nativeRequestRef: null,
  kind: "user_input",
  status,
  responseCapability: { type: "live", providerSessionId: "session:1" },
  createdAt: AT,
  resolvedAt: null,
  ...fields,
});

const subagent = (status) => ({
  id: "node:task",
  threadId: THREAD,
  runId: "run:1",
  parentNodeId: "node:1",
  origin: "provider_native",
  createdBy: "agent",
  driver: "claudeAgent",
  providerInstanceId: "claude",
  providerThreadId: null,
  childThreadId: null,
  nativeTaskRef: null,
  prompt: "Look at the files",
  title: null,
  model: null,
  status,
  result: null,
  startedAt: null,
  completedAt: null,
  updatedAt: AT,
});

const answer = {
  requestId: "request:1",
  answers: { second: "b", first: "a" },
  attachmentsByQuestionId: {},
};

let counter = 0;
/** An event with the next id. */
const event = (type, payload, fields = {}) => ({
  id: `event:${++counter}`,
  threadId: payload.threadId ?? THREAD,
  occurredAt: AT,
  type,
  payload,
  ...fields,
});

const effect = (id, request, threadId = THREAD, commandId = "command:x") => ({
  id,
  commandId,
  threadId,
  request,
});

const turnStart = effect("effect:start", { type: "provider-turn.start", runId: "run:1" });
const title = effect("effect:title", {
  type: "thread-title.generate",
  kind: { type: "initial", messageId: "message:1" },
});
const interrupt = effect("effect:interrupt", {
  type: "provider-turn.interrupt",
  providerSessionId: "session:1",
  providerThreadId: "provider-thread:1",
  providerTurnId: "turn:1",
});
const capture = effect("effect:capture", {
  type: "checkpoint.capture",
  runId: "run:1",
  scopeId: "scope:1",
});

const message = {
  createdBy: "user",
  creationSource: "web",
  id: "message:1",
  threadId: THREAD,
  runId: "run:1",
  nodeId: "node:1",
  role: "user",
  text: "Hello\u2028there",
  attachments: [],
  streaming: false,
  createdAt: AT,
  updatedAt: AT,
};

const userItem = itemBase("item:user", "user_message", "completed", {
  createdBy: "user",
  creationSource: "web",
  messageId: "message:1",
  inputIntent: "turn_start",
  text: "Hello",
  attachments: [],
});

const dispatch = {
  op: "commit",
  commandId: "command:dispatch",
  threadId: THREAD,
  commandType: "message.dispatch",
  events: [
    event("run.created", run(), { runId: "run:1" }),
    event("node.updated", node("node:1", "running"), { runId: "run:1", nodeId: "node:1" }),
    event("message.updated", message),
    event("turn-item.updated", userItem, { runId: "run:1" }),
    event("provider-thread.updated", providerThread()),
  ],
  effects: [turnStart, title],
};

const waiting = [
  event("runtime-request.updated", request("pending")),
  event("node.updated", node("node:ask", "waiting")),
  event("turn-item.updated", ask("waiting")),
];
const cancelledRequest = () => [
  event("runtime-request.updated", request("cancelled")),
  event("node.updated", node("node:ask", "cancelled")),
  event("turn-item.updated", ask("cancelled")),
];
const reportWithoutAnswer = () => [
  event("runtime-request.updated", request("resolved", { resolvedAt: at(12) })),
  event("turn-item.updated", ask("completed")),
];
const usage = (usedTokens, updatedAt, fields = {}) =>
  event(
    "provider-thread.updated",
    providerThread({ contextUsage: { usedTokens }, updatedAt }),
    fields,
  );
const ofRun = { runId: "run:1" };

let second = 0;
const step = (fields) => ({ at: at(++second), ...fields });
const write = (events, fields = {}) => step({ op: "write", events, ...fields });
const current = (events, fields = {}) =>
  step({
    op: "writeIfRunCurrent",
    threadId: THREAD,
    runId: "run:1",
    attemptId: "attempt:1",
    status: "running",
    events,
    ...fields,
  });

export const steps = [
  step({
    op: "commit",
    commandId: "command:create",
    threadId: THREAD,
    commandType: "thread.create",
    events: [event("thread.created", thread(THREAD))],
  }),
  step(dispatch),
  step(dispatch),
  step({
    op: "reject",
    commandId: "command:refused",
    threadId: THREAD,
    commandType: "thread.archive",
    error: "Thread is busy.",
  }),
  step({ op: "claim", lane: "turns", worker: "worker:1" }),
  step({ op: "claim", lane: "titles", worker: "worker:2" }),
  step({ op: "claim", lane: "turns", worker: "worker:3" }),
  write([
    event("turn-item.updated", tool("running"), {
      runId: "run:1",
      driver: "claudeAgent",
      providerInstanceId: "claude",
      rawEventId: "raw:1",
    }),
  ]),
  write([event("turn-item.updated", reply("item:reply", "Working."), ofRun)]),
  write([event("turn-item.updated", tool("completed", { output: "done" }), ofRun)], {
    moveTurnItemToEnd: "item:tool",
  }),
  write([event("node.updated", node("node:1", "running"))], { skipUnchangedNode: true }),
  write([event("node.updated", node("node:1", "waiting"))], { skipUnchangedNode: true }),
  write(waiting),
  step({
    op: "commit",
    commandId: "command:respond",
    threadId: THREAD,
    commandType: "runtime-request.respond",
    events: [
      event(
        "runtime-request.updated",
        request("resolved", { resolvedAt: at(11), answers: { second: "b", first: "a" } }),
      ),
      event("turn-item.updated", ask("completed", { questionAnswer: answer })),
    ],
    effects: [
      effect("effect:respond", {
        type: "runtime-request.respond",
        providerSessionId: "session:1",
        requestId: "request:1",
        answers: { second: "b", first: "a" },
      }),
    ],
  }),
  write(reportWithoutAnswer()),
  write(cancelledRequest(), { guardCancellations: true }),
  write([event("runtime-request.updated", request("pending", { id: "request:2" }))]),
  write([event("runtime-request.updated", request("cancelled", { id: "request:2" }))], {
    guardCancellations: true,
  }),
  write([usage(70, at(30))]),
  write([usage(10, at(5), ofRun)]),
  write([usage(20, at(40), ofRun)]),
  write([usage(30, at(41))], { keepContextUsage: true }),
  write([event("subagent.updated", subagent("running"))]),
  write([event("subagent.updated", subagent("running"))]),
  step({
    op: "writeIfUnchanged",
    type: "subagent.updated",
    expected: subagent("running"),
    events: [event("subagent.updated", subagent("completed"))],
  }),
  step({
    op: "writeIfUnchanged",
    type: "subagent.updated",
    expected: subagent("running"),
    events: [event("subagent.updated", subagent("failed"))],
  }),
  step({
    op: "writeIfUnchanged",
    type: "turn-item.updated",
    expected: reply("item:reply", "Not what is stored."),
    events: [event("turn-item.updated", reply("item:reply", "Changed."), ofRun)],
  }),
  step({
    op: "writeIfUnchanged",
    type: "provider-thread.updated",
    expected: providerThread({ contextUsage: { usedTokens: 20 }, updatedAt: at(41) }),
    events: [event("provider-thread.updated", providerThread({ status: "active" }))],
  }),
  step({
    op: "writeIfProviderThreadOwner",
    providerThreadId: "provider-thread:1",
    runId: "run:1",
    attemptId: "attempt:1",
    lastRunOrdinal: 2,
    events: [event("node.updated", node("node:1", "failed"))],
  }),
  step({
    op: "writeIfProviderThreadOwner",
    providerThreadId: "provider-thread:1",
    runId: "run:1",
    attemptId: "attempt:1",
    lastRunOrdinal: 1,
    events: [event("node.updated", node("node:1", "running"))],
  }),
  write([event("node.updated", node("node:1", "completed"))], { onlyIf: false }),
  write(
    [
      event(
        "provider-thread.updated",
        providerThread({ id: "provider-thread:2", appThreadId: "thread:b" }),
        { threadId: "thread:b" },
      ),
    ],
    { unlessNativeThreadOwned: providerThread({ appThreadId: "thread:b" }) },
  ),
  current([event("node.updated", node("node:1", "waiting"))], { attemptId: "attempt:2" }),
  current([event("node.updated", node("node:1", "waiting"))], {
    effects: [interrupt, capture],
    cancel: { effectTypes: ["provider-turn.start"], reason: "Cancelled by a stop." },
  }),
  write([event("turn-item.updated", interruptRequest, ofRun)]),
  current([event("node.updated", node("node:1", "completed"))], {
    unlessInterrupt: { requestId: "item:interrupt", resultId: "item:interrupt-result" },
  }),
  step({ op: "succeed", id: "effect:start", worker: "worker:1" }),
  step({ op: "succeed", id: "effect:title", worker: "worker:1" }),
  step({
    op: "retry",
    id: "effect:title",
    worker: "worker:2",
    error: "The model was busy.",
    delayMs: 2000,
  }),
  step({ op: "claim", lane: "titles", worker: "worker:2" }),
  step({ op: "claim", lane: "control", worker: "worker:4" }),
  step({ op: "fail", id: "effect:interrupt", worker: "worker:4", error: "Not claimed." }),
  step({ op: "fail", id: "effect:respond", worker: "worker:4", error: "No such request." }),
  step({ op: "claim", lane: "control", worker: "worker:4" }),
  step({ op: "claim", lane: "titles", worker: "worker:2" }),
  step({ op: "claim", lane: "control", worker: "worker:4" }),
  step({ op: "claim", lane: "housekeeping", worker: "worker:5" }),
  step({ op: "reconcile" }),
  step({
    op: "commit",
    commandId: "command:stop-again",
    threadId: THREAD,
    commandType: "run.interrupt",
    events: [],
    effects: [
      effect("effect:stop-tasks", { type: "delegated-tasks.stop", reason: "Stopped" }),
    ],
  }),
  write([
    event(
      "run.updated",
      run({ status: "completed", completedAt: at(50) }),
      ofRun,
    ),
  ]),
  write(
    [
      event(
        "run.updated",
        run({ delegatedCompletion: { disposition: "open", nextGeneration: 2, delivery: null } }),
        ofRun,
      ),
    ],
    { delegatedOnly: true },
  ),
  step({
    op: "commit",
    commandId: "command:cohort",
    threadId: THREAD,
    commandType: "delegated_completion.update",
    delegatedRun: "run:1",
    events: [
      event(
        "run.updated",
        run({ delegatedCompletion: { disposition: "stopped", nextGeneration: 3, delivery: null } }),
        ofRun,
      ),
    ],
  }),
  step({
    op: "commit",
    commandId: "command:fork",
    threadId: "thread:fork",
    commandType: "thread.fork",
    events: [
      event(
        "thread.created",
        thread("thread:fork", {
          forkedFrom: { type: "run", threadId: "thread:gone", runId: "run:gone" },
        }),
        { threadId: "thread:fork" },
      ),
    ],
  }),
];
