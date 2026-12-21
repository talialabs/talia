// Records and events as upstream stores them, for the scenarios. Every value
// passes upstream's own decoder before it is used.

const START = Date.parse("2026-03-01T10:00:00.000Z");

/** The n-th second of a scenario. */
export const at = (n) => new Date(START + n * 1000).toISOString();

export const INSTANCE = "claudeAgent";
export const DRIVER = "claudeAgent";
export const SELECTION = { instanceId: INSTANCE, model: "claude-sonnet-5-5" };

export const thread = (id, over = {}) => ({
  createdBy: "user",
  creationSource: "web",
  id,
  projectId: "project:1",
  title: `Thread ${id}`,
  providerInstanceId: INSTANCE,
  modelSelection: SELECTION,
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  activeProviderThreadId: null,
  lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: id },
  forkedFrom: null,
  createdAt: at(0),
  updatedAt: at(0),
  archivedAt: null,
  settledOverride: null,
  settledAt: null,
  lastVisitedAt: null,
  deletedAt: null,
  ...over,
});

export const run = (threadId, id, over = {}) => ({
  id,
  threadId,
  ordinal: 1,
  providerInstanceId: INSTANCE,
  modelSelection: SELECTION,
  providerThreadId: null,
  userMessageId: `message:${id}`,
  rootNodeId: null,
  activeAttemptId: null,
  status: "starting",
  queuePosition: null,
  requestedAt: at(1),
  startedAt: null,
  completedAt: null,
  checkpointId: null,
  contextHandoffId: null,
  ...over,
});

export const attempt = (runId, id, over = {}) => ({
  id,
  runId,
  attemptOrdinal: 1,
  rootNodeId: `node:${runId}`,
  providerInstanceId: INSTANCE,
  providerThreadId: "provider-thread:1",
  providerTurnId: null,
  reason: "initial",
  status: "pending",
  startedAt: null,
  completedAt: null,
  ...over,
});

export const node = (threadId, id, over = {}) => ({
  id,
  threadId,
  runId: null,
  parentNodeId: null,
  rootNodeId: id,
  kind: "root_turn",
  status: "running",
  countsForRun: true,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  runtimeRequestId: null,
  checkpointScopeId: null,
  startedAt: at(1),
  completedAt: null,
  ...over,
});

export const message = (threadId, id, over = {}) => ({
  createdBy: over.role === "user" ? "user" : "agent",
  creationSource: over.role === "user" ? "web" : "provider",
  id,
  threadId,
  runId: null,
  nodeId: null,
  role: "assistant",
  text: `Message ${id}`,
  attachments: [],
  streaming: false,
  createdAt: at(1),
  updatedAt: at(1),
  ...over,
});

export const item = (type, threadId, id, over = {}) => ({
  id,
  threadId,
  runId: null,
  nodeId: null,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal: 0,
  status: "completed",
  title: null,
  startedAt: at(1),
  completedAt: null,
  updatedAt: at(1),
  type,
  ...over,
});

export const userItem = (threadId, id, over = {}) =>
  item("user_message", threadId, id, {
    createdBy: "user",
    creationSource: "web",
    messageId: `message:${id}`,
    inputIntent: "turn_start",
    text: "Hello",
    attachments: [],
    ...over,
  });

export const assistantItem = (threadId, id, over = {}) =>
  item("assistant_message", threadId, id, {
    messageId: `message:${id}`,
    text: "Hi",
    streaming: false,
    ...over,
  });

export const commandItem = (threadId, id, over = {}) =>
  item("command_execution", threadId, id, { input: "ls -la", ...over });

export const toolItem = (threadId, id, over = {}) =>
  item("dynamic_tool", threadId, id, {
    toolName: "mcp__server__tool",
    input: { path: "a.txt" },
    ...over,
  });

export const session = (id, capabilities, over = {}) => ({
  id,
  driver: DRIVER,
  providerInstanceId: INSTANCE,
  status: "ready",
  cwd: "/work/project",
  model: "claude-sonnet-5-5",
  capabilities,
  createdAt: at(1),
  updatedAt: at(1),
  lastError: null,
  ...over,
});

export const providerThread = (appThreadId, id, over = {}) => ({
  id,
  driver: DRIVER,
  providerInstanceId: INSTANCE,
  providerSessionId: "provider-session:1",
  appThreadId,
  ownerNodeId: null,
  nativeThreadRef: null,
  nativeConversationHeadRef: null,
  status: "idle",
  firstRunOrdinal: 1,
  lastRunOrdinal: 1,
  handoffIds: [],
  forkedFrom: null,
  createdAt: at(1),
  updatedAt: at(1),
  ...over,
});

export const providerTurn = (id, over = {}) => ({
  id,
  providerThreadId: "provider-thread:1",
  nodeId: "node:run:1",
  runAttemptId: "attempt:1",
  nativeTurnRef: { driver: DRIVER, nativeId: "native-turn-1", strength: "strong" },
  ordinal: 1,
  status: "running",
  startedAt: at(2),
  completedAt: null,
  ...over,
});

export const request = (id, over = {}) => ({
  id,
  nodeId: "node:run:1",
  providerTurnId: "provider-turn:1",
  nativeRequestRef: null,
  kind: "command",
  status: "pending",
  responseCapability: { type: "live", providerSessionId: "provider-session:1" },
  createdAt: at(4),
  resolvedAt: null,
  ...over,
});

export const scope = (threadId, id, over = {}) => ({
  id,
  threadId,
  runId: null,
  nodeId: "node:run:1",
  parentScopeId: null,
  providerThreadId: null,
  kind: "root_run",
  ordinalWithinParent: 0,
  advancesAppRunCount: true,
  cwd: "/work/project",
  createdAt: at(1),
  ...over,
});

/** Builds events with ids that are unique in one scenario. */
export const eventsOf = () => {
  let count = 0;
  const event = (type, threadId, second, payload, extra = {}) => ({
    id: `event:${(count += 1)}`,
    threadId,
    ...extra,
    occurredAt: at(second),
    type,
    payload,
  });
  return event;
};

/** One scenario: a list of writes, each one transaction of the sink. */
export const scenario = (name, build) => {
  const writes = [];
  build({
    event: eventsOf(),
    write: (events, options = {}) => writes.push({ ...options, events }),
  });
  return { name, writes };
};
