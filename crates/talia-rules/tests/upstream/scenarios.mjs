// Random threads: small pools of ids and times, so that records refer to each
// other often and ties happen. Every record is checked against upstream's
// schema here and read by the crate's own types in the test.
import { below, chance, decode, many, pick, seed } from "./harness.mjs";

export const THREAD = "thread-1";
export const OTHER_THREAD = "thread-2";
export const times = [
  "2026-01-01T00:00:00.000Z",
  "2026-01-01T00:00:01.000Z",
  "2026-01-01T00:05:00.000Z",
  "2026-01-01T00:10:00.000Z",
  "2026-01-01T01:00:00.000Z",
  "2026-01-01T02:00:00.000Z",
];
export const time = () => pick(times);
export const maybe = (value, p = 0.5) => (chance(p) ? value() : null);
/** A key that is sometimes left out. */
export const opt = (key, value, p = 0.3) => (chance(p) ? { [key]: value() } : {});

export const instances = ["claudeAgent", "claude-2", "codex"];
export const driverOf = (instance) => (instance === "codex" ? "codex" : "claudeAgent");
export const runIds = ["run-1", "run-2", "run-3", "run-4", "run-5", "run-6"];
export const messageIds = ["msg-1", "msg-2", "msg-3", "msg-4", "msg-5", "msg-6", "msg-7"];
export const attemptIds = ["attempt-1", "attempt-2", "attempt-3", "attempt-4"];
export const providerThreadIds = ["pt-1", "pt-2", "pt-3"];
export const sessionIds = ["ps-1", "ps-2"];
export const turnIds = ["turn-1", "turn-2", "turn-3", "turn-4"];
export const nodeIds = ["node-1", "node-2", "node-3", "node-4"];

export const runStatuses = [
  "preparing", "queued", "starting", "running", "waiting",
  "completed", "interrupted", "failed", "cancelled", "rolled_back",
];

export const modelSelection = () => ({
  instanceId: pick(instances),
  model: pick(["model-a", "model-a", "model-b"]),
  ...opt("options", () =>
    pick([
      [],
      [{ id: "effort", value: "high" }],
      [{ id: "effort", value: "low" }],
      [{ id: "fastMode", value: true }, { id: "effort", value: "high" }],
      [{ id: "effort", value: "high" }, { id: "fastMode", value: true }],
      [{ id: "effort", value: "high" }, { id: "effort", value: "low" }],
    ]),
  ),
});

const providerRef = (strength = pick(["strong", "weak"])) => ({
  driver: "claudeAgent",
  nativeId: pick(["native-1", "native-2", null]),
  strength,
});

const strength = () => pick(["strong", "strong", "weak", "none"]);
const flag = () => chance(0.6);
function capabilitySet() {
  return {
    sessions: {
      supportsMultipleProviderThreadsPerSession: flag(),
      supportsModelSwitchInSession: flag(),
      supportsProviderSwitchingViaHandoff: flag(),
      supportsRuntimeModeSwitchInSession: flag(),
      pendingRequestsSurviveRestart: flag(),
    },
    threads: {
      canCreateEmptyThread: flag(),
      canReadThreadSnapshot: flag(),
      canRollbackThread: flag(),
      canForkThread: flag(),
      canForkFromTurn: flag(),
      ...opt("canForkWhileSourceRunning", flag, 0.6),
      canForkFromSubagentThread: flag(),
      exposesNativeThreadId: flag(),
    },
    turns: {
      exposesNativeTurnId: flag(),
      emitsTurnStarted: flag(),
      emitsTurnCompleted: flag(),
      supportsInterrupt: flag(),
      supportsActiveSteering: flag(),
      ...opt("activeSteeringInterruptsTools", flag, 0.3),
      ...opt("activeSteeringAcceptsAttachments", flag, 0.3),
      supportsSteeringByInterruptRestart: flag(),
      supportsQueuedMessages: flag(),
      terminalStatusQuality: "strong",
    },
    streaming: {
      streamsAssistantText: true,
      streamsReasoning: true,
      streamsToolOutput: true,
      streamsPlanText: true,
      emitsMessageCompleted: true,
    },
    tools: {
      exposesToolItemIds: true,
      emitsToolStarted: true,
      emitsToolCompleted: true,
      emitsToolOutput: true,
      supportsMcpTools: true,
      supportsDynamicToolCallbacks: true,
    },
    approvals: {
      supportsCommandApproval: true,
      supportsFileReadApproval: true,
      supportsFileChangeApproval: true,
      supportsApplyPatchApproval: true,
      approvalsHaveNativeRequestIds: true,
      approvalCallbacksAreLiveOnly: true,
      approvalsCanOriginateFromSubagents: true,
    },
    planning: {
      emitsPlanUpdated: true,
      emitsTodoList: true,
      emitsProposedPlan: true,
      supportsStructuredQuestions: true,
      planDeltasHaveItemIds: true,
    },
    subagents: {
      supportsSubagents: true,
      exposesSubagentThreadIds: true,
      emitsSubagentLifecycle: true,
      canWaitForSubagents: true,
      canCloseSubagents: true,
      canForkSubagentThread: true,
    },
    context: {
      acceptsSystemContext: true,
      acceptsDeveloperContext: true,
      acceptsSyntheticUserContext: chance(0.8),
      canGenerateSummaries: true,
      canConsumeHandoffSummaries: chance(0.75),
      supportsDeltaHandoff: flag(),
      supportsFullThreadHandoff: flag(),
      maxRecommendedHandoffChars: null,
    },
    checkpointing: {
      appCanCheckpointFilesystem: true,
      supportsNestedCheckpointScopes: true,
      providerCanRollbackConversation: flag(),
      providerRollbackReturnsSnapshot: flag(),
      providerCanReadConversationSnapshot: true,
    },
    identity: {
      nativeThreadIds: strength(),
      nativeTurnIds: strength(),
      nativeItemIds: "strong",
      nativeRequestIds: "strong",
    },
  };
}

seed("capabilities");
/** Referred to by index where a record would hold them, to keep the files small. */
export const capabilities = Array.from({ length: 40 }, () =>
  JSON.parse(JSON.stringify(decode("OrchestrationV2ProviderCapabilities", capabilitySet()))),
);

export function threadJson(overrides = {}) {
  return {
    createdBy: "user",
    creationSource: "web",
    id: THREAD,
    projectId: "project-1",
    title: pick([
      "New thread", "Fix the build", "  spaced title  ", "Parent thread 2", "a thread 12",
      "thread x", "Fix the build thread ١",
    ]),
    providerInstanceId: pick(instances),
    modelSelection: modelSelection(),
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: maybe(() => "main", 0.3),
    worktreePath: maybe(() => "/work/tree", 0.3),
    activeProviderThreadId: maybe(() => pick(providerThreadIds), 0.8),
    ...opt("historyOrigin", () => "v1_import", 0.1),
    lineage: {
      parentThreadId: maybe(() => OTHER_THREAD, 0.2),
      relationshipToParent: maybe(() => pick(["fork", "subagent"]), 0.2),
      rootThreadId: THREAD,
      ...opt("sideChat", () => chance(0.5), 0.15),
      ...opt("workflowStep", () => chance(0.5), 0.1),
    },
    forkedFrom: maybe(() => ({ type: "node", nodeId: "node-1" }), 0.15),
    createdAt: times[0],
    updatedAt: time(),
    archivedAt: maybe(time, 0.05),
    settledOverride: maybe(() => pick(["settled", "active"]), 0.1),
    settledAt: maybe(time, 0.05),
    ...opt("snoozedUntil", () => maybe(time), 0.1),
    ...opt("titleRenamed", () => chance(0.5), 0.2),
    deletedAt: maybe(time, 0.03),
    ...overrides,
  };
}

export function runJson(index, overrides = {}) {
  const status = pick(runStatuses);
  const attempt = maybe(() => pick(attemptIds), 0.85);
  return {
    id: runIds[index],
    threadId: THREAD,
    ordinal: index + 1 + (chance(0.15) ? below(3) : 0),
    providerInstanceId: pick(instances),
    modelSelection: modelSelection(),
    providerThreadId: maybe(() => pick(providerThreadIds), 0.85),
    userMessageId: messageIds[index],
    rootNodeId: maybe(() => pick(nodeIds), 0.8),
    activeAttemptId: attempt,
    status,
    ...opt("queuePosition", () => maybe(() => 1 + below(4)), status === "queued" ? 0.6 : 0.05),
    ...opt("queueHeld", () => chance(0.7), status === "queued" ? 0.3 : 0.03),
    requestedAt: time(),
    startedAt: maybe(time, status === "queued" ? 0.05 : 0.7),
    completedAt: maybe(time, ["completed", "failed", "interrupted", "cancelled"].includes(status) ? 0.85 : 0.1),
    checkpointId: maybe(() => "checkpoint-1", 0.4),
    contextHandoffId: maybe(() => "handoff-1", 0.1),
    ...opt("restartContinuationOfRunId", () => pick(runIds), 0.08),
    ...opt("usageLimitContinuationOfRunId", () => pick(runIds), 0.15),
    ...opt("workStartedAt", time, 0.15),
    ...opt("workspacePreparation", () => (chance(0.7) ? { type: "worktree", baseRef: "main" } : { type: "root" }), 0.3),
    ...opt("freshContext", () => chance(0.8), 0.15),
    ...opt("delegatedTaskId", () => pick(nodeIds), 0.1),
    ...overrides,
  };
}

export const notification = () =>
  pick([
    { source: { kind: "monitor" }, outcome: "updated", summary: "Monitor" },
    { source: { kind: "monitor" }, outcome: "completed", summary: "Monitor done" },
    { source: { kind: "background_task" }, outcome: "completed", summary: "Task done" },
    { source: { kind: "system" }, outcome: "updated", summary: "Resumed" },
    { source: { kind: "system", launchedThreadId: OTHER_THREAD }, outcome: "completed", summary: "Launched" },
  ]);

export const messageText = () =>
  pick([
    "hello", "please fix the build", "/compact", "  /COMPACT ", "/logout", "/context all",
    "/src/a.ts is broken", "/goal ship it", "/goal", "/review-pr 12", "$deploy now", "",
  ]);

export function messageJson(index, overrides = {}) {
  const createdBy = pick(["user", "user", "agent"]);
  return {
    createdBy,
    creationSource: pick(["web", "mcp", "server", "provider", "web"]),
    ...opt("notification", notification, 0.2),
    ...opt("scheduledTaskId", () => "schedule-1", 0.1),
    ...opt("followsThreadSelection", () => true, 0.1),
    ...opt("senderThreadId", () => pick([OTHER_THREAD, THREAD]), createdBy === "agent" ? 0.6 : 0.02),
    ...opt("delegatedCompletion", () => ({
      parentRunId: pick(runIds),
      generation: 1 + below(2),
      taskIds: many(1, 2, () => pick(nodeIds)),
    }), 0.12),
    id: messageIds[index],
    threadId: THREAD,
    runId: maybe(() => pick(runIds), 0.8),
    nodeId: null,
    role: pick(["user", "user", "assistant"]),
    text: messageText(),
    attachments: chance(0.08) ? [{ type: "image", id: "attachment-1", name: "a.png", mimeType: "image/png", sizeBytes: 1 }] : [],
    streaming: false,
    createdAt: time(),
    updatedAt: time(),
    ...overrides,
  };
}

export function providerThreadJson(index, overrides = {}) {
  const instance = pick(instances);
  const first = maybe(() => 1 + below(5), 0.7);
  return {
    id: providerThreadIds[index],
    driver: driverOf(instance),
    providerInstanceId: instance,
    providerSessionId: maybe(() => pick(sessionIds), 0.75),
    appThreadId: chance(0.9) ? THREAD : pick([OTHER_THREAD, null]),
    ownerNodeId: maybe(() => pick(nodeIds), 0.1),
    nativeThreadRef: maybe(providerRef, 0.6),
    nativeConversationHeadRef: null,
    status: pick(["not_loaded", "idle", "active", "closed"]),
    firstRunOrdinal: first,
    lastRunOrdinal: maybe(() => 1 + below(6), first === null ? 0.2 : 0.9),
    handoffIds: [],
    forkedFrom: null,
    ...opt("pendingBackgroundTasks", () =>
      many(0, 2, () => ({
        taskId: pick(["task-1", "task-2", "native-1", "node-1"]),
        kind: pick(["subagent", "command", "monitor", "background_task"]),
        ...opt("description", () => pick(["watch", "build"]), 0.6),
      })), 0.25),
    createdAt: time(),
    updatedAt: time(),
    ...overrides,
  };
}

export function sessionJson(index, overrides = {}) {
  const instance = pick(instances);
  return {
    id: sessionIds[index],
    driver: driverOf(instance),
    providerInstanceId: instance,
    status: pick(["starting", "ready", "running", "waiting", "stopped", "error"]),
    cwd: "/work",
    model: maybe(() => "model-a"),
    capabilities: below(capabilities.length),
    createdAt: time(),
    updatedAt: time(),
    lastError: maybe(() => pick(["usage limit", "boom"]), 0.25),
    ...overrides,
  };
}

export function providerTurnJson(index, overrides = {}) {
  return {
    id: turnIds[index],
    providerThreadId: pick(providerThreadIds),
    nodeId: pick(nodeIds),
    runAttemptId: maybe(() => pick(attemptIds), 0.9),
    nativeTurnRef: maybe(providerRef),
    ordinal: 1 + below(4),
    status: pick(["pending", "running", "running", "completed", "interrupted", "failed"]),
    startedAt: maybe(time),
    completedAt: maybe(time),
    ...opt("tokenUsage", () => ({
      usedTokens: pick([1000, 199999, 200000, 500000]),
      ...opt("promptCacheExpiresAt", () => time(), 0.8),
      updatedAt: time(),
    }), 0.3),
    ...opt("promptDropped", () => true, 0.1),
    ...overrides,
  };
}

export function attemptJson(index, overrides = {}) {
  return {
    id: attemptIds[index],
    runId: pick(runIds),
    attemptOrdinal: 1 + below(3),
    rootNodeId: pick(nodeIds),
    providerInstanceId: pick(instances),
    providerThreadId: pick(providerThreadIds),
    providerTurnId: maybe(() => pick(turnIds), 0.5),
    reason: "initial",
    status: pick(["pending", "running", "completed"]),
    startedAt: maybe(time),
    completedAt: maybe(time),
    ...overrides,
  };
}

export function nodeJson(index, overrides = {}) {
  return {
    id: nodeIds[index],
    threadId: THREAD,
    runId: maybe(() => pick(runIds), 0.8),
    parentNodeId: null,
    rootNodeId: nodeIds[index],
    kind: pick(["root_turn", "tool_call", "subagent"]),
    status: pick(["idle", "pending", "running", "waiting", "completed", "failed"]),
    countsForRun: true,
    providerThreadId: maybe(() => pick(providerThreadIds)),
    providerTurnId: maybe(() => pick(turnIds)),
    nativeItemRef: null,
    runtimeRequestId: null,
    checkpointScopeId: null,
    startedAt: maybe(time),
    completedAt: maybe(time),
    ...overrides,
  };
}

export const subagentStatuses = [
  "idle", "pending", "running", "waiting", "completed", "failed", "cancelled", "interrupted",
];

export function subagentJson(index, overrides = {}) {
  const instance = pick(instances);
  return {
    id: nodeIds[index],
    threadId: THREAD,
    runId: maybe(() => pick(runIds), 0.8),
    parentNodeId: "node-1",
    origin: pick(["provider_native", "app_owned"]),
    createdBy: "agent",
    driver: driverOf(instance),
    providerInstanceId: instance,
    providerThreadId: null,
    childThreadId: maybe(() => pick([OTHER_THREAD, "thread-3"]), 0.8),
    nativeTaskRef: null,
    prompt: "do a thing",
    title: maybe(() => pick(["Review", "  two\n lines ", ""])),
    model: null,
    status: pick(subagentStatuses),
    result: maybe(() => pick(["done", "é".repeat(20)])),
    startedAt: maybe(time),
    completedAt: maybe(time),
    updatedAt: time(),
    ...overrides,
  };
}

export function turnItemJson(index, overrides = {}) {
  const type = pick([
    "user_message", "user_message", "user_message", "command_execution", "dynamic_tool",
    "subagent", "compaction", "error", "assistant_message",
  ]);
  const base = {
    id: `item-${index + 1}`,
    threadId: THREAD,
    runId: maybe(() => pick(runIds), 0.9),
    nodeId: maybe(() => pick(nodeIds), 0.8),
    providerThreadId: maybe(() => pick(providerThreadIds), 0.8),
    providerTurnId: null,
    nativeItemRef: maybe(() => providerRef(), 0.25),
    parentItemId: null,
    ordinal: below(600),
    status: pick(["pending", "running", "waiting", "completed", "completed", "failed"]),
    title: maybe(() => pick(["  npm test  ", "   ", "Task"]), 0.4),
    startedAt: maybe(time),
    completedAt: maybe(time),
    updatedAt: time(),
    type,
  };
  switch (type) {
    case "user_message":
      return {
        ...base,
        createdBy: pick(["user", "agent"]),
        creationSource: pick(["web", "mcp", "server"]),
        messageId: pick([...messageIds, "async-answer:1"]),
        ...opt("scheduledTaskId", () => pick(["schedule-1", "schedule-2"]), 0.35),
        inputIntent: pick(["turn_start", "queued_turn", "steer", "promoted_queued_to_steer"]),
        text: messageText(),
        attachments: [],
        ...overrides,
      };
    case "assistant_message":
      return { ...base, messageId: pick(messageIds), text: "ok", streaming: false, ...overrides };
    case "command_execution":
      return {
        ...base,
        input: pick([" sleep 1 ", "  "]),
        ...opt("monitor", () => chance(0.5), 0.2),
        ...overrides,
      };
    case "dynamic_tool":
      return {
        ...base,
        toolName: maybe(() => pick(["mcp__t3__t3_thread_wait", "Read"]), 0.8),
        input: pick([{}, { persistent: true }, { persistent: "yes" }, [], "text", null]),
        ...overrides,
      };
    case "subagent": {
      const instance = pick(instances);
      return {
        ...base,
        subagentId: pick(nodeIds),
        origin: pick(["provider_native", "app_owned"]),
        driver: driverOf(instance),
        providerInstanceId: instance,
        childThreadId: maybe(() => pick([OTHER_THREAD, "thread-3"]), 0.6),
        ...opt("remoteChild", () => ({
          environmentId: "env-1",
          environmentLabel: "other",
          label: "other",
          threadId: pick([OTHER_THREAD, "thread-3"]),
        }), 0.0),
        prompt: pick(["  look  ", "  "]),
        result: null,
        ...overrides,
      };
    }
    case "compaction":
      return { ...base, driver: "claudeAgent", ...overrides };
    default:
      return {
        ...base,
        failure: {
          class: pick(["usage_limit", "usage_limit", "provider_error"]),
          message: "failed",
          code: null,
          retryable: null,
          ...opt("resetAt", () => maybe(time, 0.7), 0.7),
        },
        ...overrides,
      };
  }
}

export function requestJson(index, overrides = {}) {
  return {
    id: `request-${index + 1}`,
    nodeId: pick(nodeIds),
    providerTurnId: null,
    nativeRequestRef: null,
    kind: "command",
    status: pick(["pending", "resolved", "resolved", "expired"]),
    responseCapability: { type: "live", providerSessionId: "ps-1" },
    createdAt: time(),
    resolvedAt: null,
    ...overrides,
  };
}

export function transferJson(index, overrides = {}) {
  const thread = () => pick([THREAD, THREAD, OTHER_THREAD]);
  return {
    id: `transfer-${index + 1}`,
    type: pick(["fork", "merge_back", "provider_handoff"]),
    sourceThreadId: thread(),
    targetThreadId: thread(),
    sourcePoint: { threadId: OTHER_THREAD },
    basePoint: null,
    sourceProviderInstanceId: null,
    targetProviderInstanceId: null,
    targetRunId: null,
    status: pick(["pending", "pending", "consumed", "superseded"]),
    resolution: null,
    createdBy: "user",
    error: null,
    createdAt: time(),
    updatedAt: time(),
    consumedAt: null,
    ...overrides,
  };
}

/** The lists of the records and the schema of each one's members. */
export const lists = {
  runs: "OrchestrationV2Run",
  attempts: "OrchestrationV2RunAttempt",
  nodes: "OrchestrationV2ExecutionNode",
  subagents: "OrchestrationV2Subagent",
  providerSessions: "OrchestrationV2ProviderSession",
  providerThreads: "OrchestrationV2ProviderThread",
  providerTurns: "OrchestrationV2ProviderTurn",
  runtimeRequests: "OrchestrationV2RuntimeRequest",
  messages: "OrchestrationV2ConversationMessage",
  turnItems: "OrchestrationV2TurnItem",
  contextTransfers: "OrchestrationV2ContextTransfer",
};

/** The JSON of records to what upstream's functions read. */
export function decodeRecords(json) {
  const records = { thread: decode("OrchestrationV2AppThread", json.thread) };
  for (const [list, schema] of Object.entries(lists)) {
    records[list] = json[list].map((record) =>
      decode(
        schema,
        list === "providerSessions"
          ? { ...record, capabilities: capabilities[record.capabilities] }
          : record,
      ),
    );
  }
  return records;
}

/** The records of a thread with nothing in it, for cases to add to. */
export const emptyThread = () => ({
  thread: threadJson(),
  ...Object.fromEntries(Object.keys(lists).map((list) => [list, []])),
});

function scenarioJson() {
  const runs = many(0, 5, (index) => runJson(index));
  return {
    thread: threadJson(),
    runs,
    attempts: many(0, 3, (index) => attemptJson(index)),
    nodes: many(0, 3, (index) => nodeJson(index)),
    subagents: many(0, 2, (index) => subagentJson(index)),
    providerSessions: many(0, 2, (index) => sessionJson(index)),
    providerThreads: many(0, 3, (index) => providerThreadJson(index)),
    providerTurns: many(0, 3, (index) => providerTurnJson(index)),
    runtimeRequests: many(0, 1, (index) => requestJson(index)),
    messages: runs.map((_, index) => messageJson(index)).concat(chance(0.3) ? [messageJson(6)] : []),
    turnItems: many(0, 6, (index) => turnItemJson(index)),
    contextTransfers: many(0, 2, (index) => transferJson(index)),
  };
}

seed("scenarios");
export const scenarios = Array.from({ length: 120 }, () => {
  const json = scenarioJson();
  return { json, records: decodeRecords(json) };
});
