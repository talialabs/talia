// Every upstream module the cases run, each with the functions it keeps to
// itself: name a new private one here. The names are registered before anything
// is imported, because one module loads another.
import { expose, upstream } from "./harness.mjs";

const v2 = (file) => `apps/server/src/orchestration-v2/${file}.ts`;

expose(v2("Orchestrator"), [
  "nextRunOrdinal",
  "isLiveRun",
  "hasLiveRun",
  "latestStartedRun",
  "latestStableRun",
  "isHandoffSourceRun",
  "threadHasUnfinishedWork",
  "worktreeSetupPending",
  "delegatedTaskTerminalStatus",
  "isTerminalDelegatedTaskStatus",
  "providerThreadForRun",
  "providerTurnForRun",
  "sessionsReleasedByFreshContext",
  "uniqueSessions",
  "hasTitleSetBeforeFirstMessage",
  "nextQueuedRun",
  "followsCurrentConversation",
  "queuedRunModelSelection",
  "queueTailModelSelection",
  "queuedRunCancellationEvents",
  "instanceDisabledForProject",
  "usageLimitHoldsQueue",
  "pullRequestWatchWakeAwaitsRead",
  "isStalePullRequestWatchWake",
  "currentPullRequestWatchWake",
  "contextSourcePointForRun",
  "pendingForkTransferForThread",
  "forkTransferSupersededEvent",
  "pendingMergeBackTransfersForThread",
  "latestContextTransfer",
  "shouldPrepareLegacyImportHandoff",
  "appendContextHandoffId",
  "conversationProviderThread",
  "dispatchProviderThread",
  "providerThreadPredatesBoundary",
  "rootProviderThreadsForProvider",
  "lastDeliveredRunForProviderThread",
  "wakeWorkStartedAt",
  "pendingThreadTitleGenerationEffect",
  "delegatedTasksStopEffect",
  "withoutPreparationResult",
  "cancelledAppOwnedTask",
  "decodeUserInputAnswers",
  "metadataUpdateContinuation",
  "threadCreateInitialMessage",
  "mayStartSubagentFollowup",
  "delegatedCompletionWakeDetail",
  "parentTaskSyncRetry",
  "runForSourcePoint",
  "cancelCoversRun",
  "ranSince",
  "reportRunsRead",
  "hasRunningDelegatedTasks",
  "WORKSPACE_PREPARATION_INPUT",
  "RUNTIME_REQUEST_DELIVERY_FAILED_MESSAGE",
  "QUEUED_TURN_STEER_WINDOW_MS",
  "DELEGATED_CHILD_RUN_WINDOW",
  "FRESH_CONTEXT_DETACH_REASON",
]);
expose(v2("UserFacingErrors"), ["providerDisplayName", "policyRejectionMessage"]);
expose(v2("CommandPolicy"), [
  "ensureQueuedMessages",
  "decideSteeringExecution",
  "ensureInterrupt",
  "ensureNativeFork",
  "ensureRollback",
  "ensureContextHandoff",
  "decideForkExecution",
]);

expose(v2("ProviderSessionManager"), ["delegatedTaskWillWake"]);

export const orchestrator = await upstream(v2("Orchestrator"));
export const sessionManager = await upstream(v2("ProviderSessionManager"));
export const policy = await upstream(v2("CommandPolicy"));
export const queue = await upstream(v2("QueuedRunOrder"));
export const boundary = await upstream(v2("contextBoundary"));
export const modelSwitch = await upstream(v2("modelSwitch"));
export const mailbox = await upstream(v2("NotificationMailbox"));
export const background = await upstream("packages/shared/src/orchestrationV2PendingBackgroundWork.ts");
export const compaction = await upstream(v2("IdleCompaction"));
export const interrupt = await upstream(v2("runInterruptResult"));
export const ids = await upstream("packages/provider-core/src/server/IdAllocator.ts");
export const userErrors = await upstream(v2("UserFacingErrors"));
export const restart = await upstream(v2("RestartBackgroundNote"));
export const placeholder = await upstream(v2("placeholderThreadTitle"));
export const errors = await upstream("packages/shared/src/orchestrationV2ThreadError.ts");
export const composer = await upstream("packages/shared/src/composerTrigger.ts");
export const model = await upstream("packages/shared/src/model.ts");
export const subagents = await upstream("packages/provider-core/src/server/subagentProjection.ts");
export const notifications = await upstream("packages/provider-core/src/server/notification.ts");
export const links = await upstream("packages/shared/src/threadLinks.ts");
export const usageLimits = await upstream("packages/shared/src/usageLimits.ts");
