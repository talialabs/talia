> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 134/191 (70%) of cited lines unchanged, 20% churn in cited files ([drift table](drift.md)). Not yet corrected.

# Orchestrator.ts lines 2213–7795: queue start, thread commands, steer and restart
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07
- Scope: apps/server/src/orchestration-v2/Orchestrator.ts lines 2213–7795, read line by line
- Pass: second pass

All line numbers refer to `apps/server/src/orchestration-v2/Orchestrator.ts` unless another file is named. Contract types are in `packages/contracts/src/orchestrationV2.ts`.

The assigned range was 2213–7200. Reading continued to 7795 because `dispatchSteerIntoRun` starts at 6929 and ends at 7761. `dispatchMessage` starts at 7797 and is covered by the next note.

## Contents

1. Structural map
2. Handlers and decision helpers
3. State machines
4. Where optional features are interleaved into core paths
5. Invariants, conventions and traps
6. Corrections to the first-pass summary
7. Exactly what was read

---

## 1. Structural map

Everything below lives inside the `makeOrchestrator` closure.

| Lines | Function | Role |
|---|---|---|
| 2202–2209 | `completionDeliveryRun` | Delivery → its wake message → that message's run. |
| 2211–2217 | `completionDeliveryMessage` (range starts mid-function) | Finds the wake message for a delegated-completion delivery. |
| 2219–2226 | `isUnobservedAcknowledgement` | Type guard: `delegated_task.completion-delivery.acknowledge` with `observedByRunId === null`. |
| 2229–2264 | `delegatedCompletionPlanEvents` | Turns a delivery plan into `run.updated` (parent run) and `message.updated` (wake) events. |
| 2267–2292 | `readDelegatedCompletionPlanRecords` | Reads the parent run, the wake message (user role), the wake's run, and the delivery's tasks plus this task. |
| 2294–2352 | `offerDelegatedCompletionDelivery` | Offers a wake to the in-memory `continuationRequests` queue. Emits no events. |
| 2354–2366 | `offerDelegatedCompletionDeliveries` | Calls the above for every run with a non-null delivery. |
| 2368–2383 | `offerChildTaskDeliveries` | Calls it for the parent runs that spawned a given child thread. |
| 2386–2481 | `acceptDelegatedCompletionDelivery` | Marks a received wake delivered and reserves the next generation for pending siblings. |
| 2483–2496 | `emitQueuedRunCancellation` | Wraps `queuedRunCancellationEvents` (1353). |
| 2498–2622 | `failQueuedRunStart` | Fails a queued run whose start threw. |
| 2624–2661 | `isStaleQuestionWake` | Decides whether a queued delegated-task question wake is obsolete. |
| 2663–2701 | `cancelStaleQuestionWakes` | Cancels obsolete question wakes. Returns whether it wrote anything. |
| 2703–3634 | `startNextQueuedRunOnce` | Queue drainer, about 930 lines. Not a command handler. |
| 3637–3642 | `startNextQueuedRun` | Runs once more if the first pass returns `true`. |
| 3644–3657 | `readContinuationStartRetry` | Reads a run and computes `continuationStartRetryDelayMs`. |
| 3660–3696 | `retryContinuationStart` | Reschedules a restart continuation that timed out. |
| 3700–3743 | `releaseUnattendedHolds` | Clears `queueHeld` on held runs nobody will review. |
| 3749–3757 | `awaitsCheckpointCapture` | Is a completed run still waiting for its checkpoint capture? |
| 3759–3764 | `hasUnsettledCheckpointCapture` | Outbox query per thread. |
| 3766–3773 | `getWorkspaceMoveBlocker` | Public shape member. Returns `"unfinished-work"`, `"checkpoint-capture"` or `null`. |
| 3775–3783 | `awaitLatestRunCapture` | Waits for the latest started run's capture effect to settle. Errors ignored. |
| 3785–3791 | `awaitActiveSteerDelivery` | Waits for all unsettled steer effects. Errors ignored. |
| 3795–3803 | `awaitLaunchWorktree` | Waits for a launch's worktree to be released, outside the lock. |
| 3805–3944 | `requeueUnreadSteers` | Turns steers still pending after their run ended into queued messages. |
| 3946–3976 | `resumeQueuedRuns` | Startup recovery of queued runs. |
| 3978–4198 | `dispatchDelegatedTaskCompletionDeliveryResolution` | Handler for acknowledge and dispose. |
| 4200–4304 | `disposeDelegatedCompletionCohort` | Closes one parent run's delegated cohort. |
| 4306–4334 | `disposeAllDelegatedCompletionCohorts` | Runs the above for every run that has a cohort or app-owned tasks. |
| 4336–4344 | `nativeImportProviderThreadId` | Derives a provider-thread id for an imported native thread. |
| 4346–4457 | `dispatchThreadCreate` | `thread.create`. |
| 4459–4513 | `dispatchThreadVisit` | `thread.visit`. |
| 4516–4617 | `dispatchPullRequestWatchSync` | `thread.pull-request-watch.sync` (top-level entry). |
| 4620–4638 | `releaseGuestAttachments` | Enqueues `attachment.cleanup` for guest files the share change released. |
| 4640–4681 | `dispatchGuestShare` | Guest share commands. |
| 4685–4711 | `emitGuestMessageSent` | Called from `dispatchMessage` for guest messages. |
| 4713–6346 | `dispatchThreadMutation` | 30 thread command types. |
| 6348–6399 | `dispatchProviderSessionDetach` | `provider-session.detach`. |
| 6401–6449 | `dispatchThreadProjectAdoptFolder` | `thread.project.adopt-folder`. |
| 6453–6460 | `turnStartedModes` | The modes the run's active attempt started with. |
| 6464–6473 | `limitForbidsParkedSteer` | Is the caller's mode limit narrower than full-access/default? |
| 6475–6499 | `refuseAboveDispatchModeLimit` | Raises `OrchestratorThreadAboveModeLimitError`. |
| 6501–6524 | `refuseAboveRuntimeModeCeiling` | Raises `OrchestratorRuntimeModeAboveCeilingError` for threads starting work in a batch. |
| 6526–6657 | `dispatchThreadFork` | `thread.fork`. |
| 6659–6840 | `dispatchThreadMergeBack` | `thread.merge_back`. |
| 6843–6860 | `ensureWithinTurnInputLimit` | Message length check. |
| 6862–6888 | `ensureSteeringMessage` | Steer-only message checks. |
| 6890–6927 | `dismissPendingSecretRequests` | Cancels waiting `secret_request` items on a run. |
| 6929–7761 | `dispatchSteerIntoRun` | Steer into a running turn, or restart it. |
| 7764–7781 | `refuseNativeSubagentMessage` | Refuses messages to provider-native subagent threads. |
| 7783–7795 | `refuseMovedThread` | Refuses when `thread.handoff.state` is `departing` or `departed`. |

Helpers used here but defined outside the range (definitions read):

- `writeSystemEvents` (2191): assigns ids through `makeSystemEvent` and calls `eventSink.writeWithEffects({events, effects, ...options})` directly. The option `updateDelegatedCompletionOnly` exists.
- `nextQueuedRun` (1141): the first run of `queuedRunsInDeliveryOrder` with `queueHeld !== true`.
- `followsCurrentConversation` (1149) and `queuedRunModelSelection` (1169), described in §2.1.
- `queuedRunCancellationEvents` (1353): run → `cancelled` (`queuePosition:null`, `completedAt`); the attempt → `cancelled` if both attempt and root node exist; the root node → `cancelled`.
- `latestStartedRun` (1395): the highest-ordinal run that is not queued and not `cancelledBeforeStart`.
- `latestStableRun`: the highest-ordinal completed run with a checkpoint.
- `isActiveRun` (`apps/server/src/orchestration-v2/CommandPolicy.ts:148`): status is `preparing`, `starting`, `running` or `waiting`.
- `stopReachedRun` (14544): `projectionStore.hasRunInterruptRequest(threadId, runId)`.

---

## 2. Handlers and decision helpers

### 2.1 `startNextQueuedRunOnce` (2703–3634): start the next queued message

Options: `failedRunId`, `endedRunId`, `queuedRunId`, `latestRunEnded` (treat the latest executed run as the one that just ended), `userStarted`.

**Reads.** `readCommandProjection(threadId, recentRuns)` with `omitOlderCompletedRuns: true` and `keepRunIds` set to the option run ids. It is re-read after every intermediate write. It does a full `readCommandProjection(threadId)` before a provider switch (2997). It also reads `serverSettings.getSettings` (2817), turn items of newer runs (2864), and `run_interrupt_request` items of the ended run (3298).

**Silent returns, in order:**

1. `!projectionStore.canStartQueuedRun(threadId)` (2715).
2. The thread is archived or deleted, or `thread.handoff` exists with a state other than `failed`, or any run is active (2723–2731).
3. After `cancelStaleQuestionWakes` and the pull-request wake loop, no queued run remains (2774).
4. `usageLimitHoldsQueue(projection, instanceId, now)` (2787). `now` is `undefined` when `userStarted` is set.
5. `isRuntimeModeAbove(thread.runtimeMode, runtimeModeCeiling?.maxRuntimeMode)` (2797). This sets no hold.

**Run selection.**

- The run is `options.queuedRunId` if it is still queued, else `nextQueuedRun`.
- Stale pull-request watch wakes (`isStalePullRequestWatchWake`) are cancelled in a loop, each with its own write (2742–2751).
- If `currentPullRequestWatchWake` returns a rewritten message, a `message.updated` is written and the projection re-read (2753–2773).
- Model selection (`queuedRunModelSelection`, 1169): the thread's current selection if the message `followsCurrentConversation`, otherwise the run's frozen selection. A message follows the current conversation if it has `delegatedCompletion`, has `followsThreadSelection === true`, or is a monitor notification that is not a buffered provider notification (1149–1166). The run's `providerInstanceId` becomes the selection's instance.

**Holds (2800–2856).**

- `failedRun` is `latestExecutedRun(runs)`.
- `endedRunId` is that run's id if `latestRunEnded`, else `options.endedRunId`.
- `failedRunId` is that run's id if `latestRunEnded` and its status is `failed`, else `options.failedRunId`.
- `failureClass` is `latestRootProviderFailure(failedRun, turnItems)?.class`, but only when `failedRun.id === failedRunId`.
- The hold conditions:
  - `worktreeMissing`: the ended run is the latest executed run, `startedAt === null`, `workspacePreparation.type === "worktree"`, and `thread.worktreePath === null`.
  - `instanceDisabled`: `instanceDisabledForProject(settings, projectId, instanceId)`.
  - `providerFailed`: a failure class exists, is not `validation_error`, and the failed run is on the same instance.
- If any condition holds, every queued run gets `run.updated {queueHeld: true}`. The exception, only for `providerFailed`, is buffered-provider-notification wakes that are not already held, in delivery order: they stay unheld because "a buffered wake prompts nothing". The function returns `wakes.length > 0`. `startNextQueuedRun` (3637) then runs a second pass with only the thread id.

**Ordinal (2857–2868).** If any non-queued run has a higher ordinal and has `user_message` or `notification` turn items, the queued run gets `nextRunOrdinal(projection)`. Otherwise it keeps its ordinal. A cancelled queued message has no prompt items, so it does not count.

**Errors** (`OrchestratorDispatchError`, `commandType: "message.dispatch"`, `commandId: command:system:start-queued:<runId>`):

- `rootNodeId`, `activeAttemptId` or `providerThreadId` is null: "missing execution identity" (2873).
- The root node, attempt, queued message or stored provider thread is missing, or the root node has a `checkpointScopeId` with no stored scope: "missing projection state" (2897).
- `ensureGoalCommandSupported` (2911): a scheduled `/goal` must suit the current provider.
- Adapter lookup failure (2918), capabilities failure (3087), provider switch plan failure (3017), handoff preparation failures, runtime policy or checkpoint scope failures, session id allocation failures.
- `commandPolicy.ensureContextHandoff` (3144) can raise `CommandPolicyCapabilityUnsupportedError`.

All of these are caught by the `Effect.catch` at 3630 and handed to `failQueuedRunStart(threadId, cause, options.queuedRunId)`. Queue-start errors never reach the caller.

**Provider-thread resolution (2928–2980).**

- `freshContext = queuedRun.freshContext === true`.
- `supersededForkTransfer` is `pendingForkTransferForThread` only for a fresh run that is not a scheduled task. A scheduled fresh run is a side conversation and must not drop the fork's context.
- `activeProviderThread` is `dispatchProviderThread(projection, message, freshContext)`.
- `contextBoundary` is the run ordinal for a fresh run, else `contextBoundaryOrdinal(projection)`.
- `followsLatestContext`: not fresh, and any of: the message follows the current conversation, the stored provider thread is on another instance, or `providerThreadPredatesBoundary(stored, boundary)`.
- Target thread:
  - If following the latest context: the active thread when it is on the same instance and does not predate the boundary, else `rootProviderThreadsForProvider(projection, instanceId)[0]`.
  - Else, for a fresh run whose stored row is on another instance, or has `firstRunOrdinal !== null`, or has `nativeThreadRef !== null`: `undefined`.
  - Else the stored provider thread.
- If there is no target, a new row is built with id `idAllocator.derive.providerThread({driver, nativeThreadId})`. The native id is `pending:<run>:fresh` for a fresh run, `pending:<run>` when the stored row's instance matches, else `pending:<run>:<instanceId>`. The row has `status:"not_loaded"`, null refs, `handoffIds: []` and `forkedFrom: null`.

**Provider switch (2981–3086).**

- `selectionChanged` is `!modelSelectionsEqual(thread.modelSelection, run.modelSelection)`.
- `switchFromActiveProvider`: the message follows the current conversation and the active provider thread is on another instance.
- `providerSwitchService.plan` runs if either is true. When switching from the active provider, the projection's thread selection is overridden with the active thread's instance.
- `releasableSessions` are unique: sessions in `plan.releaseProviderSessionIds` that are not `stopped` or `error`, plus `sessionsReleasedByFreshContext` for a fresh run.
- Each is probed with `sessionHasBackgroundWork(session, providerThreads)`, which is live I/O. If any is busy, the run is not fresh, and the transition is `restart_and_resume`, every queued run gets `queueHeld: true`, an info log is written, and the function returns (3046–3068). A handoff runs in its own session, so a busy session simply stays up. A fresh run never waits.
- `canResumeAcrossInstances`: not fresh, `instanceChanged`, transition `restart_and_resume`, and the active provider thread has a `nativeThreadRef`. In that case the delivery provider thread copies the active thread's `status`, `nativeThreadRef`, `nativeConversationHeadRef` and `nativeMetadata`.

**Context handoff (3097–3222).**

- `coveredRuns` is empty if the run is fresh, if resuming across instances, if there is no handoff source run (`isHandoffSourceRun`), or if the latest such run is on the target instance. Otherwise it holds handoff source runs with `ordinal >= contextBoundary`, `ordinal >` the ordinal of `lastDeliveredRunForProviderThread`, and `ordinal <=` the latest handoff run.
- `needsFullContext` is `deliveryProviderThread.nativeThreadRef === null`. The strategy is `full_thread_summary`, else `delta_since_target_last_seen`. The policy strategy is `full_thread_summary`, else `delta_context`.
- A transfer id is allocated (`provider_handoff`) only if `coveredRuns` is non-empty. `prepareProviderHandoff` items are, in order:
  - inherited items, if full context and boundary 0;
  - legacy v1-import items, if full context and some run is completed;
  - `readProviderSwitchItems(coveredRunIds)`.
- `legacyImportItems` come from `readHandoffItems(threadId, [null])` only when `historyOrigin === "v1_import"` and the boundary is 0. A `prepareLegacyImport` handoff is made when no run has completed, full context is needed, and legacy items exist.

**Execution environment (3231–3293).**

- cwd: the stored checkpoint scope's cwd if it equals `thread.worktreePath`, else `runtimePolicy.resolve(...).cwd ?? thread.worktreePath ?? process.cwd()`.
- The checkpoint scope is reused only if its cwd equals the execution cwd. Otherwise `checkpointService.prepareRootRunScope`.
- The provider session id is the provider thread's existing session (when not resuming across instances and not released), else `providerSessionIdFor({adapter, providerInstanceId, threadId})`.
- The provider thread gets `status: "error"` if it was `error`, else `not_loaded`. `firstRunOrdinal` is kept or set to the ordinal, `lastRunOrdinal` is the ordinal, and handoff ids are appended through `appendContextHandoffId`.

**Delivery kind (3295–3309).** `explicit-queue` if `endedRunId` is undefined, or the run had `queueHeld === true`, or the ended run has a completed `run_interrupt_request` turn item. Otherwise `automatic-queue`. This is passed to `wakeWorkStartedAt` together with the message's `createdBy`, `creationSource`, `senderThreadId`, `notification`, `delegatedCompletion` and the run's `restartContinuationOfRunId`.

**Starting run:** `{...queuedRun, providerThreadId, ordinal, status:"starting", queuePosition:null, startedAt:null, contextHandoffId}` plus the `wakeWorkStartedAt` fields (3310).

**User turn item (3331–3375).** It reuses a legacy queued `user_message` item if one exists. Otherwise it is built with id `idAllocator.derive.userTurnItem({messageId})` and ordinal `ordinal * 100`, carrying the message's text, attachments, context, createdBy, creationSource, scheduledTaskId, senderThreadId, linkedSender, idleCompaction and retryOfRunId. It is then overlaid with `freshContext`, `providerThreadId`, `inputIntent: "queued_turn"`, `status: "completed"` and timestamps, plus `modelSwitchSince(projection, selection)` when there is no handoff. It is wrapped by `notificationTurnItem(..., notificationTasks(threadId, message, subagents))`.

**Handoff turn item (3376–3416).** Id `idAllocator.derive.runSignalTurnItem({runId, signal: "context-handoff:<handoffId>"})`, ordinal `ordinal * 100 - 1`, type `handoff`. Title is "Imported context" for a legacy handoff, else "Provider handoff". `fromModelSelections` are deduplicated by the key `instanceId\0model`.

**Execution identity events (3417–3458).** These are emitted when the checkpoint scope was not reused, the provider thread changed, or the attempt's instance changed: `checkpoint-scope.created`, `node.updated` (provider thread and scope id), and `run-attempt.updated` (instance and provider thread).

**Single `writeSystemEvents` call (3462–3628). Events, in order:**

1. If the selection changed: `thread.model-selection-updated` when the run's instance equals `thread.providerInstanceId`, else `thread.provider-switched`. The payload is the thread with the new instance and selection.
2. `context-transfer.created` (`provider_handoff`, `status: "consumed"`, resolution `portable_context` or `delta_context`, `basePoint` null when full context or no prior delivered run) and `context-handoff.updated`.
3. A legacy-import `context-handoff.updated`.
4. `forkTransferSupersededEvent(...)`.
5. The handoff `turn-item.updated`.
6. `provider-session.detached` for each session in `sessionsToDetach` (releasable sessions that are not busy). The reason is `FRESH_CONTEXT_DETACH_REASON`, else "Provider or model selection changed."
7. The execution identity events.
8. `provider-thread.updated`.
9. The user `turn-item.updated`.
10. `run.updated` with status `starting`.

**Outbox effects:**

- `effect:<commandId>:provider-session.detach:<sessionId>` with `{type:"provider-session.detach", providerSessionId, detail}`. When resuming across instances, the active thread's session also carries `handoffProviderThread` and `handoffRunId`.
- `effect:<commandId>:provider-turn.start:<runId>:<allocated event id>` with `{type:"provider-turn.start", runId}`.

### 2.2 `failQueuedRunStart` (2498–2622)

- **Reads:** runs, nodes, attempts, providerThreads, user_message turnItems, user messages.
- **Target:** the given queued run if it is still queued, else `nextQueuedRun`. Returns if none.
- **Unwrapping:** the cause is unwrapped from `OrchestratorDispatchError.cause`. `makeProviderFailure` gets code `context_handoff_unsupported` with class `validation_error` when the raw cause is tagged `CommandPolicyCapabilityUnsupportedError`; otherwise code `queued_start_failed` with class `unknown`.
- **`writeSystemEvents`, in order:**
  1. Every retained `user_message` item of the run → `failed`. A steer that fell back to the queue keeps its user item, hidden while queued; republishing lets clients with a bounded snapshot show the prompt next to the error.
  2. The attempt → `failed`, if both attempt and root node exist.
  3. The root node → `failed`.
  4. An `error` turn item, if root node and provider thread exist. Its id is `derive.turnItemFromProviderItem({driver, nativeItemId: "queued-start-failure:<runId>"})`, title "Queued provider could not start", ordinal `nextTurnItemOrdinal`.
  5. `run.updated` → `failed`, `queuePosition: null`, `completedAt`.

### 2.3 Stale question wakes (2624–2701)

`isStaleQuestionWake` applies only to messages with `notification.source.kind === "delegated_task"` and `outcome === "updated"`. The task is looked up in the command projection, falling back to a store read, because command projections omit settled tasks. An unknown task returns `false`. A task with a null `childThreadId`, or a status of completed, failed, cancelled or interrupted, returns `true`. Otherwise it reads the child thread's `runtimeRequests` (a cross-thread read). The wake is stale unless some pending `user_input` request satisfies `messageId === "message:delegated-task-question:<parentThreadId>:<requestId>"`.

`cancelStaleQuestionWakes` checks every queued run. An `OrchestratorProjectionError` on the child read is logged and treated as not stale, so a child read cannot fail the parent's queue. Stale wakes are cancelled with command id `command:system:stale-question:<runId>` and written in one `writeSystemEvents` call.

### 2.4 `retryContinuationStart` (3660–3696)

Returns if the run has an interrupt request, or if `continuationStartRetryDelayMs` is undefined. It writes no events and one effect:

- id `effect:restart-continuation:<runId>`
- command id `command:restart-continuation-retry:<runId>`
- request `{type:"provider-runtime.continue", sourceRunId, processLossCount?}`
- `availableAt` = now + delay

`processLossCount` is copied from the outbox effect `effect:restart-continuation:<run.restartContinuationOfRunId>`. Per the comment, a start retry is not a crash, so the crash budget carries forward unchanged.

### 2.5 `releaseUnattendedHolds` (3700–3743)

Reads `projectionStore.getHeldQueuedRuns`, then runs, those messages, and the completed run's completed `run_interrupt_request` items. It exits unless all of these hold: the completed run is `latestExecutedRun`, no Stop marker, and `!worktreeSetupPending(projection)`. It releases (`queueHeld: false`) held runs whose message has `createdBy !== "user"` or a `scheduledTaskId`.

### 2.6 Outbox waits (3749–3803)

- `awaitsCheckpointCapture(run)`: `false` unless `status === "completed"` and `checkpointId === null`. Then it checks whether outbox effect `effect:checkpoint.capture:<runId>` is `pending` or `running`. Errors count as false.
- `getWorkspaceMoveBlocker`: `threadHasUnfinishedWork(records)` gives `"unfinished-work"`; otherwise an unsettled capture for the thread gives `"checkpoint-capture"`.
- `awaitLaunchWorktree`: when `worktreeSetupTracker.workspaceIsHeld`, the thread has no `worktreePath`, and no run is active, it waits on `awaitWorkspaceRelease`. It must run outside the thread lock, which the worktree bind needs.

### 2.7 `requeueUnreadSteers` (3805–3944)

- **Candidates:** pending `user_message` items with `inputIntent` `steer` or `promoted_queued_to_steer`, optionally filtered by run ids.
- **Skipped** when the run or message is missing (the message must have the same `runId`), the run is active, or `awaitsCheckpointCapture(run)`.
- **If Stop reached the run:** the item → `cancelled`, plus a `system_notice` item with id `runSignalTurnItem({runId, signal:"unread-steer:<messageId>"})` at the same ordinal, title "Steer delivery not confirmed", message `The agent did not confirm reading your steer before Stop. It may not have been delivered. Resend it if needed: "<text>"`.
- **Otherwise the item is placed:**
  - `afterRunOrdinal = max(0, min(firstSteer.steerFollowUpAfterRunOrdinal ?? maxRunOrdinal, ...ordinal-1 of any run whose userMessageId is this message))`.
  - `firstSteer` comes from `effectOutbox.firstSteer(threadId, messageId)`.
  - Items are sorted by `afterRunOrdinal`, then item ordinal, because each requeue starts the queue once it commits.
- **Each placed item is dispatched** through `dispatchWithReceiptEffect`:
  - `type: "message.dispatch"`, `commandId: command:unread-steer:<runId>:<messageId>`.
  - The same `messageId`, `steerFollowUpOfRunId`, `steerFollowUpAfterRunOrdinal` and `dispatchMode: {type:"queue_after_active"}`.
  - `modelSelection` is omitted when `followsThreadSelection`; otherwise it is the steer effect's selection or the run's.
  - It carries text, context, attachments, delegatedCompletion, notification, createdBy, creationSource, scheduledTaskId, senderThreadId and linkedSender.
  - Failures are logged, not raised.

### 2.8 `resumeQueuedRuns` (3946–3976)

For each id from `getRecoveryThreadIds("queued-runs")` where `canStartQueuedRun` holds, it runs `threadDispatch.withLock(threadId, startNextQueuedRun(threadId))`. Per-thread failures are logged. It returns the count. Errors map to command id `command:system:resume-queued-runs`.

### 2.9 Delegated completion delivery (later phase; summary)

`dispatchDelegatedTaskCompletionDeliveryResolution` (3978) serves `delegated_task.completion-delivery.acknowledge` and `delegated_task.completion-delivery.dispose`.

- **Rejects** if the task is not app-owned on the parent thread.
- **Unobserved acknowledgement:** proceeds only for a terminal task with delivery `pending` and a parent run that is not live. It then runs `planDelegatedCompletionDelivery` and emits the task plus the plan events.
- **Idempotency:** when the state is already the target state, or it is an acknowledgement and the state is already `disposed`, the existing row is re-emitted. Two observers (task_status, t3_thread_read) race with distinct command ids.
- **Otherwise:**
  - The task gets `{state, observedByRunId}` and is removed from the delivery's task ids.
  - The delivery is cleared when it is empty and its run is missing or queued.
  - An emptied queued wake is cancelled.
  - A partially emptied queued wake's message text is rewritten with `delegatedCompletionWakeDetail`.

`acceptDelegatedCompletionDelivery` (2386) runs only when the parent cohort is `open` and the delivery's message id and generation match the message's `delegatedCompletion`.

- Pending tasks are app-owned, on this parent run, with delivery `pending`, a terminal status, and either the parent is not live or `completionWake === "always"`. A deleted or archived thread has none.
- Pending tasks → `claimed`. Tasks in the accepted delivery that were `claimed` → `delivered`.
- A new delivery uses generation `nextGeneration` and a new message id from `idAllocator.allocate.message({threadId, ordinal: messageCount + 1})`.

`disposeDelegatedCompletionCohort` (4200) sets the cohort to `{disposition: "stopped" | "disposed", nextGeneration, delivery: null}` (an already `disposed` cohort stays `disposed`). Tasks not yet acknowledged, delivered or disposed → `disposed`. A queued delivery run is cancelled unless `cancelQueuedDelivery === false`. With `interruptedWakeTaskIds`, sibling tasks outside the wake stay and the cohort is unchanged.

### 2.10 `thread.create` (4346–4457)

- **Rejects** with `OrchestratorThreadAlreadyExistsError` if `findThread(id)` is non-null. Deleted tombstones also reserve their ids; recreating one would overwrite its history. There is no project validation.
- **`thread.created` payload:**
  - from the command: createdBy, creationSource, id, projectId, title, `titleRenamed` (only if true), `providerInstanceId = modelSelection.instanceId`, modelSelection, runtimeMode, interactionMode, branch, worktreePath, toolOverrides, linkOrigin;
  - `delegatedFrom`, only when `linkOrigin` is also set ("only stamped work names a remote parent");
  - workflowRun;
  - `activeProviderThreadId: null`, `pullRequests: []`;
  - `lineage {parentThreadId:null, relationshipToParent:null, rootThreadId:id, workflowStep?:true}`, `forkedFrom:null`;
  - created and updated time, and null for archivedAt, settledOverride, settledAt, snoozedUntil, snoozedAt, lastVisitedAt and deletedAt.
- **Imported native thread:** also emits `provider-thread.updated`. The id is `derive.providerThread({driver, providerInstanceId, nativeThreadId})`, or `IdAllocator.deriveReimportedProviderThread(id, threadId)` if `projectionStore.hasProviderThread` says a deleted thread kept that row. The row has `status: "not_loaded"`, the native ref, `contextUsage: null` and `nativeMetadata`.

### 2.11 `thread.visit` (4459–4513)

- **Rejects** a deleted thread or an unparseable `visitedAt`.
- `movesForward`: `lastVisitedAt` is null, or the new time is later.
- If `opened`, `recordThreadOpen(thread.opens, serverNow, searchQuery)` runs on the server clock so devices with skewed clocks agree.
- Returns with no event if neither.
- Emits `thread.visit-recorded` with only `{lastVisitedAt, opens?}`. It does not bump `updatedAt` or copy the thread, so a read receipt does not grow with the thread.

### 2.12 `dispatchThreadMutation` (4713–6346)

**Command types (30):** `thread.archive`, `unarchive`, `settle`, `unsettle`, `snooze`, `unsnooze`, `auto-settle.set`, `pin`, `unpin`, `pin.reorder`, `tag.set`, `tool-overrides.set`, `active.reorder`, `mark-unread`, `metadata.update`, `workspace.move`, `pull-request.link`, `pull-request.unlink`, `pull-request-link.sync`, `issue.link`, `issue.unlink`, `pull-request.watch`, `pull-request-watch.sync`, `pull-request-watch.checks-reopen`, `pull-request.sync`, `title.regeneration.complete`, `runtime-mode.set`, `interaction-mode.set`, `model-selection.set`, and `provider.switch`. All except `provider.switch` carry the `thread.` prefix.

**Rejections, in code order:**

1. The thread is deleted.
2. `pull-request.watch` with `watching`:
   - on a provider-native subagent thread: `OrchestratorSubagentThreadReadOnlyError`;
   - on a settled or archived thread;
   - on a thread with `lineage.relationshipToParent === "subagent"`;
   - with `link.source === "agent"` when Stop reached `latestExecutedRun`.
3. `metadata.update` compare-and-set checks: `expectedWorktreePath`, `expectedBranch`, and `expectedEmpty` (message count > 0 or any run).
4. `archive` when already archived, or when `hasRunningDelegatedTasks(subagents)`. `unarchive` when not archived.
5. On an archived thread: settle, unsettle, snooze, unsnooze, auto-settle.set, pin, unpin, pin.reorder, active.reorder and pull-request.sync.
6. `pin.reorder` when not pinned (so a raced reorder cannot restore a cleared pin). `active.reorder` when pinned or settled.
7. `pull-request.sync` (4921):
   - the project is missing or deleted, or its `workspaceRoot` differs from `expected.workspaceRoot`;
   - `linkedPullRequest` is set and `eventSink.latestSequence > snapshotSequence`;
   - projectId, branch, worktreePath, linkedPullRequest or branchPullRequest differ from the expected values.
8. `settle` (4957):
   - `expectedLatestRunId` is not the highest-ordinal run.
   - Then the first applicable blocker, with these messages:
     1. a pending request that is not a `user_input` answerable by message: "is waiting on an approval or question. Answer it before settling.";
     2. a run in preparing, starting, running or waiting: "is still running. Stop it before settling.";
     3. a queued non-automatic run: "has a queued message. Send it or remove it from the queue before settling.";
     4. with no running run, `backgroundWorkHoldsCompletion(derivePendingBackgroundWork(...))` over pending, running or waiting `command_execution`, `dynamic_tool` and `subagent` items (app-owned subagent items excluded): "is still running background agents or commands...".
   - An automatic queued message has role `user` and any of: `createdBy !== "user"`, `scheduledTaskId`, `notification`, `delegatedCompletion`.
   - On success, every pending request goes through `dispatchRuntimeRequestRespond` with decision `cancel`, and every automatic queued run through `dispatchQueuedRunCancel(..., "cohort")`, both under the same command id.
9. `workspace.move` (5072):
   - `refuseMovedThread`;
   - project or worktree compare-and-set mismatch;
   - archived, or a subagent thread;
   - `handoff.state === "pending"`;
   - `getWorkspaceMoveBlocker`;
   - the target project is missing, deleted or archived;
   - `fileSystem.stat(worktreePath ?? workspaceRoot)` is not a directory.
   - `workspaceChanged` is true when the project or worktree path changes. For `metadata.update` it is true when the worktree path changes. A `workspace.move` always detaches sessions, even when nothing changed, because a repaired project folder still has live sessions in the old folder.
10. Model and provider changes (5151):
    - `providerAdapters.get` failure: `OrchestratorProviderAdapterError`;
    - `providerSwitchService.plan` on `getThreadProviderContext(threadId, targetInstance)`;
    - if the instance changes or sessions are released while any run is active: `OrchestratorProviderSelectionBusyError`.
11. Session detach safety, for commands other than archive and settle that have live sessions to detach:
    - `metadata.update` with no `expectedWorktreePath` and no `continuation` while a run is starting or running: "has an active turn. Stop the current turn to switch worktrees.";
    - `sessionHasBackgroundWork` over all provider threads (`omitSettledSubagentRecords`): "still running background agents or commands...".
12. `tool-overrides.set` (only when the overrides changed) with unfinished work: "Tools can change once the thread's current work finishes."
13. `metadata.update` with `limitRecovery` set:
    - `snooze` with a reset time already past;
    - a settled thread;
    - otherwise: non-finite reset, archived, the run is not `usageLimitBlockedRun`, failure class not `usage_limit`, `resetAt` mismatch, reset not after the run's completion, or any pending request.
14. `unsettle` with an unparseable `restoreUnsettledAt`.
15. `snooze`:
    - `snoozedUntil` not in the future;
    - a pending non-`user_input` request;
    - queued user runs (no notification, delegation or scheduled task) unless the latest run failed and every one is held by `usageLimitHoldsQueue`.
16. `mark-unread` with no `latestRunCompletedAt`. The visit is set to that time minus 1 ms.

**Which sessions detach (5187).** Only sessions that are not `stopped` or `error`.

- All sessions for archive, settle, a workspace detach, or changed tool overrides.
- Sessions lacking `capabilities.sessions.supportsRuntimeModeSwitchInSession` for `runtime-mode.set`.
- The plan's `releaseProviderSessionIds` for model and provider changes.

**Thread updates (5403–6002), selected rules:**

- `archive`: archivedAt, `titleRegeneration: null`, `guestShare: null`, every PR watch cleared through `withPullRequestWatch(link, undefined)`.
- `settle`:
  - `settledOverride: "settled"`;
  - `settledAt` kept if already settled and unpinned, else `command.settledAt ?? now`;
  - `limitRecovery.autoResume` and `snooze` set false;
  - watches cleared;
  - unsettledAt, pin, pinOrderKey, activeOrderKey, activeOrderAt, snoozedUntil and snoozedAt cleared;
  - `updatedAt` unchanged if nothing changed.
- `unsettle`: `settledOverride: "active"`; `unsettledAt` kept if already active, else `restoreUnsettledAt ?? now`.
- `snooze`: also clears `limitRecovery.snooze`. Re-snoozing at the same time still acknowledges the latest wake.
- `unsnooze`: sets `lastSnoozeWakeAt` if it was snoozed.
- `pin`: un-settles a settled thread and clears the snooze.
- `active.reorder`: does not bump `updatedAt`.
- `tool-overrides.set`, `tag.set`: no `updatedAt` bump.
- `mark-unread`: retires an expired snooze first.
- `workspace.move`: clears `branch` and `branchPullRequest` when the workspace changed.
- `metadata.update`:
  - title sets `titleRenamed: true`;
  - `limitRecovery` gets `requestId = commandId` and inherits autoResume and snooze from a matching previous recovery;
  - a recovery snooze sets `snoozedUntil = resetAt`, or clears a snooze that matched the old reset;
  - branch and worktree;
  - a legacy `linkedPullRequest` rewrites `pullRequests`;
  - `regenerateTitle` true sets `titleRegeneration {requestId, startedAt}`; false or a title clears it.
- PR link, unlink and sync: deduplication by key and URL, a branch-PR keep rule, `stack-dismissed` tombstones (5635–5782).
- `title.regeneration.complete`: applies only if `requestId` matches; sets `titleRenamed: false`.
- `runtime-mode.set`, `interaction-mode.set`, `model-selection.set` and `provider.switch` set their fields and `updatedAt`.

**Events (6003–6105).** One event per command, carrying the full updated thread:

| Command | Event |
|---|---|
| archive / unarchive | `thread.archived` / `thread.unarchived` |
| settle / unsettle | `thread.settled` / `thread.unsettled` |
| snooze / unsnooze | `thread.snoozed` / `thread.unsnoozed` |
| auto-settle.set | `thread.auto-settle-set` |
| pin / unpin / pin.reorder | `thread.pinned` / `thread.unpinned` / `thread.pin-reordered` |
| active.reorder | `thread.active-reordered` |
| tag.set | `thread.tags-updated` |
| tool-overrides.set | `thread.tool-overrides-updated` |
| mark-unread | `thread.marked-unread` |
| workspace.move, metadata.update, title.regeneration.complete | `thread.metadata-updated` |
| pull-request.link/unlink/watch/sync, pull-request-watch.checks-reopen | `thread.pull-request-synced` |
| issue.link / issue.unlink | `thread.issue-synced` |
| runtime-mode.set / interaction-mode.set | `thread.runtime-mode-updated` / `thread.interaction-mode-updated` |
| model-selection.set | `thread.model-selection-updated` if the instance is unchanged, else `thread.provider-switched` |
| provider.switch | `thread.provider-switched` |
| pull-request-link.sync, pull-request-watch.sync | `thread.pull-request-link-updated` (payload is the link only) |

`checks-reopen`, `pull-request-link.sync` and `pull-request-watch.sync` emit nothing when the thread is unchanged (the same object). For `pull-request-link.sync` that is only when the thread has no link with the key: a sync of a link it has rebuilds the link list, so it emits `thread.pull-request-link-updated` even when the snapshot and stack are the ones already stored (`Orchestrator.ts:5733–5751, 6017–6021`; checked by talia-core `pull_request_links_match_upstreams_orchestrator`). A `pull-request.link` of a key the thread already has returns the thread as it is and still emits `thread.pull-request-synced` with it.

**Effects and follow-ups:**

- `attachment.cleanup` through `releaseGuestAttachments`, id `effect:<cmd>:guest-attachment.cleanup`.
- `model-selection.set` with no instance change and no released sessions: if `getRunningTurnContext` has a provider thread, a provider turn and a session id, and `providerSessions.get(sessionId)` is live with `applyModelSelection`, then `effect:<cmd>:provider-session.apply-model-selection` `{providerSessionId, providerThreadId, modelSelection}`.
- Title changed via `metadata.update` or `title.regeneration.complete`: `effect:<cmd>:provider-session.apply-thread-title` `{title}`. It is queued even with no live session, because it runs after any in-flight turn start publishes one.
- `regenerateTitle === true`: `pendingThreadTitleGenerationEffect(cmd, thread, {type:"regenerate"})`.
- `archive` (6175):
  - runs that are `queued` or `preparing` → `cancelled`;
  - their running `command_execution` items whose input is `WORKSPACE_PREPARATION_INPUT` → `cancelled`, title "Workspace preparation cancelled";
  - their pending or running attempts → `cancelled`;
  - their pending, running or waiting nodes → `cancelled`;
  - then `disposeAllDelegatedCompletionCohorts` with `cancelQueuedDelivery: false`, on `getProjectionWithPendingEvents`.
- `archive` and `settle`: `closePendingLinkRequests`.
- Each live session to detach: a `provider-session.detached` event and effect `effect:<cmd>:provider-session.detach:<sessionId>`. The detail is one of "Thread archived.", "Thread settled.", "Workspace changed.", "Runtime mode changed.", "Tools changed.", "Provider or model selection changed." Archive adds `revokeMcpCredential: true`; other detach reasons keep MCP credentials so a reattachment can use them.
- `archive`: `effect:<cmd>:terminal.cleanup` `{type:"terminal.cleanup"}`.

### 2.13 Smaller handlers

- **`thread.pull-request-watch.sync` (4516):**
  - The command can name several pull requests (`others`).
  - Rejects if any entry's link watch `startedAt` differs from the command's, or a wake targets an inactive thread (archived, settled, departing or departed, native subagent), or a multi-PR wake has an outdated entry. The sender must split such wakes.
  - Each entry goes through `dispatchThreadMutation`, then the wake goes through `dispatchMessage` with `queue_after_active`, `createdBy: "agent"` and `creationSource: "server"`.
- **`dispatchGuestShare` (4640):** `decideGuestShareCommand`; no event if unchanged; otherwise `thread.guest-share-updated` plus attachment cleanup.
- **`emitGuestMessageSent` (4685):** `decideGuestMessageSend`, then `thread.guest-share-updated`. It is emitted before the message so both commit together and `dispatchMessage`, which reads pending events, sees the updated share.
- **`provider-session.detach` (6348):** rejects a session not on the thread. Emits `provider-session.detached {providerSessionId, detachedAt, reason?}` and effect `effect:<cmd>:provider-session.detach:<id>` with `detail = reason`.
- **`thread.project.adopt-folder` (6401):** rejects a deleted thread, unfinished work, a missing or deleted target, or `thread.worktreePath ?? currentProject.workspaceRoot !== target.workspaceRoot`. Emits `thread.metadata-updated` with `projectId` set to the target and `worktreePath: null`.
- **`thread.fork` (6526), later phase:**
  - `refuseAboveDispatchModeLimit` on the source thread (read under the source's lock);
  - rejects a deleted source, a side chat whose worktree is pending or held, or an existing target;
  - requires a source run, except a `latest_stable` side chat;
  - the run must have a forkable status;
  - `threadForkService.plan` → `thread.created` and `context-transfer.created`.
- **`thread.merge_back` (6659), later phase:**
  - the source must be a fork of the target, and not deleted;
  - the target is not archived or deleted, and has no active or queued runs;
  - no pending merge-back from another source;
  - the source run must be `completed` or `waiting`;
  - a fork transfer must exist;
  - supersedes this pair's pending merge-backs (`context-transfer.updated`), then `context-transfer.created` (pending, `basePoint` = the fork's source point).

### 2.14 Message checks (6843–6888)

- `ensureWithinTurnInputLimit`: `expandAssistantCitationsForProvider(text).length > PROVIDER_SEND_TURN_MAX_INPUT_CHARS` raises `OrchestratorCommandRejectedError` ("Message exceeds N characters after expanding quotes (it has M). Shorten it and try again.").
- `ensureSteeringMessage`: the length check, then `isNativeMaintenanceCommand` (`/compact` gets the compaction message, anything else the sign-out message), then `parseGoalCommand !== null`. Each tells the user to queue the message or wait.

### 2.15 `dispatchSteerIntoRun` (6929–7761)

Serves `message.dispatch` and `queued-message.promote-to-steer`.

**Rejections, in order:**

1. The target run was not found.
2. `ensureSteeringMessage` fails.
3. `!forceRestart && isSlashCommand`: "Commands must run as a separate turn...".
4. The target run's message is a maintenance command: "Wait for context compaction / sign-out to finish...".
5. `rootNodeId === null`.
6. `status !== "running"`.
7. `stopReachedRun`: "is stopping and cannot be steered".
8. The provider thread is missing or has no `providerSessionId`.
9. No provider turn with `runAttemptId === activeAttemptId` and status `running`.
10. `providerSessions.get` is none: "is not active".
11. Same instance, selection changed, and `adapter.planSelectionTransition({current, target, sessionCapabilities})` returns `reject`. The error carries its reason.

**Policy.**

- `selectionMustApplyNow = selectionChanged && (instanceChanged || transition !== "apply_on_next_turn")`. A selection the provider applies on its next turn joins as a steer; restarting for it would end the turn's native subagents.
- `attachmentsNeedRestart` when attachments are present and `capabilities.turns.activeSteeringAcceptsAttachments === false`.
- `commandPolicy.decideSteeringExecution({..., forceRestart: forceRestart || selectionMustApplyNow || attachmentsNeedRestart})`.

**Active steering (7210–7279):**

- `refuseAboveDispatchModeLimit` against `turnStartedModes`, which default to `full-access`/`default` when the attempt recorded none.
- `steerCarriesSelection` is true when there is no `delegatedCompletion` and no `notification`. In that case, if the thread's instance or selection differs, `thread.provider-switched` or `thread.model-selection-updated` is emitted.
- If the selection is carried and `createdBy === "user"` with no `scheduledTaskId`, `dismissPendingSecretRequests` runs: waiting `secret_request` items with `secretStatus: "pending"` → `cancelled`.
- `appendSteeringMessage`:
  - `message.updated` (role user, `streaming: false`, the run, the root node);
  - `turn-item.updated` `user_message`, completed, `inputIntent` `promoted_queued_to_steer` or `steer`, id `derive.userTurnItem({messageId})`, ordinal `nextTurnItemOrdinal`, wrapped by `notificationTurnItem`.
- Effect `effect:<cmd>:provider-turn.steer:<providerTurnId>` with `{providerSessionId, providerThreadId, providerTurnId, messageId, modelSelection? (only if carried), steerFollowUpAfterRunOrdinal: max(0, ...run ordinals)}`.

**Restart (7282–7760):**

- `attemptOrdinal` is the maximum attempt ordinal of the run plus 1. The new ids are `derive.runAttempt({runId, attemptOrdinal})` and `derive.rootNodeAttempt({runId, attemptOrdinal})`.
- `canResumeAcrossInstances`: the instance changed, the provider thread has a native ref, and `providerSwitchService.plan` (with the thread selection set to the run's) gives `restart_and_resume`.
- **Handoff** (instance changed and cannot resume, or transition `create_with_handoff`):
  - adapter, capabilities and `ensureContextHandoff(full_thread_summary)`;
  - reuse another root provider thread on the target instance, or create one with native id `pending:<run>:attempt:<n>`;
  - session from the reused thread, or `providerSessionIdFor`;
  - `prepareProviderHandoff` covering ordinals `max(1, boundary)` up to the run's ordinal, items from `readHandoffItems` (all, or runs at or after the boundary);
  - a consumed `provider_handoff` transfer (`portable_context`);
  - session transition `{type: "detach"}`.
- **Session restart** (cross-instance resume, or transition `restart_session`):
  - `idAllocator.allocate.providerSession`;
  - provider thread updated with the new instance and session, `not_loaded`;
  - transition `{type: "replace", replacementProviderSessionId}`.
- cwd is `runtimePolicy.resolve().cwd ?? thread.worktreePath ?? session.providerSession.cwd`, then `prepareRootRunScope`.
- **Events, in order:**
  1. old attempt → `superseded`;
  2. old root node → `interrupted`;
  3. the model or provider thread event, if the selection changed;
  4. `provider-thread.updated`, if handoff or session restart;
  5. `context-handoff.updated`;
  6. `context-transfer.created`;
  7. `run.updated`: same run id, new instance, selection, provider thread, root node and attempt, `userMessageId` set to the steer message, `status: "starting"`, `contextHandoffId`;
  8. `run-attempt.created` (`reason: "steering_restart"`, `pending`);
  9. the new node (`root_turn`, `pending`, `countsForRun: true`);
  10. `checkpoint-scope.created`;
  11. `acceptDelegatedCompletionDelivery` for the old `userMessageId` (the restart replaces the run's input, so the wake it was running already landed);
  12. the handoff turn item at `steeringOrdinal`;
  13. `dismissPendingSecretRequests`, unconditionally;
  14. the steer message at `steeringOrdinal` (+1 if there is a handoff), with `modelSwitchSince` measured on the pre-restart projection when there is no handoff.
- Rejects if `activeAttemptId === null`.
- Effect `effect:<cmd>:provider-turn.restart:<providerTurnId>` with `{providerSessionId, providerThreadId (old), providerTurnId, interruptedAttemptId, runId, sessionTransition?}`.

---

## 3. State machines

**Run statuses** (contracts 795–806): `preparing`, `queued`, `starting`, `running`, `waiting`, `completed`, `interrupted`, `failed`, `cancelled`, `rolled_back`.

| From | To | Cause |
|---|---|---|
| queued | starting | Queue drain (3313) |
| queued | cancelled | Stale question wake (2684); stale PR wake (2746); emptied delegated wake (4154, 4296); archive (6202); settle (5058) |
| queued | failed | Start error (2619) |
| preparing | cancelled | Archive (6202) |
| running | starting | Steer restart; same run id, new attempt (7519) |

- `queueHeld` is set to true at 2852 and 3064, and false at 3740.
- `queuePosition` becomes null when a run leaves the queue.
- The queue start sets `startedAt: null`; something later sets it.

**Run attempts.**

- pending or running → `cancelled` (archive, queued-run cancellation);
- → `failed` (`failQueuedRunStart`);
- → `superseded` (restart, 7560);
- a restart creates a new attempt in `pending` with reason `steering_restart`;
- the queue start only rewrites the attempt's instance and provider thread.

**Execution nodes:** → `cancelled` (archive, queue cancel), → `failed` (start failure), → `interrupted` (the old root on restart). New nodes start `pending`.

**Provider turns:** only read here. Steering requires a `running` provider turn on the active attempt.

**Provider threads:** set to `not_loaded` at queue start unless already `error`. New rows use `pending:` native ids until the provider assigns one.

**User-message turn items:**

- queued message → `completed`, `queued_turn` at start;
- steer → written `completed` as `steer` or `promoted_queued_to_steer`;
- steer still `pending` after its run ends → requeued, or `cancelled` with a notice if Stop was requested (3805);
- queued start failure → retained items `failed`.

The `pending` status implies the adapter later rewrites steer items; the comment at 3745 says a provider marks a read steer completed, and a Stop-dropped one cancelled.

**Secret requests:** waiting/`pending` → `cancelled` on a user steer or any restart.

**Runtime requests:** only `pending` → respond(`cancel`) on settle.

**Delegated completion:**

- task delivery: `pending` → `claimed` → `delivered`, or → `acknowledged` / `disposed`;
- cohort: `open` → `stopped` / `disposed`;
- delivery: `{generation, messageId, taskIds}`, with generations increasing through `nextGeneration`.

---

## 4. Where optional features are interleaved into core paths

| Place | Feature | Can a core-only port omit it? |
|---|---|---|
| `cancelStaleQuestionWakes` (2733) | Delegation | Yes. |
| PR wake loop (2742–2773) | Pull requests | Yes. |
| `thread.handoff` gate (2727), `refuseMovedThread` | Machine move / linked environments | Yes. |
| Buffered-notification wakes in the hold (2829–2841) | Monitors | Yes; keep the hold itself. |
| `supersededForkTransfer` (2931) | Forks, scheduled tasks | Yes. |
| Goal check (2911) | Goal commands | Yes if goals are out of scope. |
| `wakeWorkStartedAt` (3318), `notificationTasks` (3593) | Wakes | No-ops for plain user messages. |
| v1-import handoffs (3117, 3200) | Legacy import | Yes unless importing history. |
| Cross-provider handoff in queue start (3103–3222) and restart (7328–7457) | Model change | Core: model and provider changes are in scope. |
| Usage-limit, provider-failure and worktree-missing holds | — | Core. |
| `acceptDelegatedCompletionDelivery` in a restart (7658) | Delegation | Yes; it returns early without `delegatedCompletion`. |
| `steerCarriesSelection` (7219) | Wakes | Always true in core. |
| Archive: delegated-task check (4869), cohort disposal (6263), link requests (6272), guest share and PR watch clearing (5410), guest attachments (6107) | Several | Yes. Core archive still cancels queued and preparing runs and detaches sessions. |
| Settle's "automatic" queued runs (4985), app-owned subagent exclusion (5021) | Wakes, scheduled tasks, delegation | In core, every queued user run blocks settle. |
| `releaseUnattendedHolds` (`createdBy`, `scheduledTaskId`) | Agent and scheduled messages | Mostly a no-op in core. |
| Requeue field passthrough (3909) | Several | Keep the optional fields. |
| PR, issue, pin, snooze and tag cases in `dispatchThreadMutation` | Several | Independent switch branches. |

---

## 5. Invariants, conventions and traps

1. **Queue-start errors never reach the caller.** They become a failed run (3630). Missing projection state therefore fails the run instead of throwing.
2. **Second pass.** It runs only when the hold left wakes unheld (3637).
3. **Queue holds.** A provider failure holds the whole queue: "A limited provider would fail and consume every waiting message" (2786). The worktree-missing hold exists because "Failed worktree creation would run queued work in the project checkout" (2800). A mode above the ceiling waits without a hold (2796).
4. **Start effect id.** It is `effect:<cmd>:provider-turn.start:<run>:<allocated event id>`, unique because a restart can return a run to the queue after its earlier start effect was cancelled (3621).
5. **Id conventions:**
   - **System command ids:** `command:system:start-queued:<run>`, `command:system:stale-question:<run>`, `command:unread-steer:<run>:<msg>`, `command:restart-continuation-retry:<run>`, `command:system:resume-queued-runs`.
   - **Native ids for pending provider threads:** `pending:<run>`, `pending:<run>:fresh`, `pending:<run>:<instance>`, `pending:<run>:attempt:<n>`.
   - **Run signals:** `context-handoff:<id>`, `unread-steer:<msg>`. Synthetic native item: `queued-start-failure:<run>`.
   - **Outbox ids that are looked up directly:** `effect:checkpoint.capture:<run>`, `effect:restart-continuation:<run>`.
   - **Effect ids per command:** `effect:<cmd>:provider-session.detach:<session>`, `...:provider-session.apply-model-selection`, `...:provider-session.apply-thread-title`, `...:terminal.cleanup`, `...:guest-attachment.cleanup`, `...:provider-turn.steer:<turn>`, `...:provider-turn.restart:<turn>`.
   - **Parsed message id:** `message:delegated-task-question:<thread>:<request>` (2659).
6. **Ordinals.** The queued user item is run ordinal × 100 and its handoff item × 100 − 1. On restart the handoff item takes the steer ordinal and the steer +1. A queued run's ordinal is reassigned if newer runs started ahead of it.
7. **Checkpoint ordering.** A completed run with `checkpointId === null` and a pending or running capture is still busy for steer requeue. Per the comment at 3747, queued turns advance when the capture commits.
8. **Lock assumptions.**
   - `awaitLaunchWorktree` must run outside the thread lock.
   - `resumeQueuedRuns` takes `threadDispatch.withLock`.
   - `requeueUnreadSteers` calls the full `dispatchWithReceiptEffect`. That presumably takes the per-thread lock, which would mean it must not be called while the lock is held. This was inferred, not checked.
   - Fork reads the source "under the source's lock" (6555). Merge-back notes "The source is unlocked" (6689).
9. **Detaching ends work.** Changing the runtime mode, tools, model or workspace detaches sessions and would end background shells or subagents, so handlers probe `sessionHasBackgroundWork` live and refuse. The probe covers every provider thread of the thread, because a session kept busy by an earlier queued handoff owns neither the active nor the target thread (5229).
10. **Stop marker.** A run reads as running until its provider stops. `stopReachedRun` (a lookup for a `run_interrupt_request`) gates steers and agent PR watches.
11. **Started modes.** The steer mode check uses the attempt's `startedModes`, not the thread's current modes (6451). A missing record counts as unrestricted.
12. **Visit is cheap.** It must not copy the thread or bump `updatedAt` (4498).
13. **Tombstones keep their ids** (4357). Reimported provider threads get a derived id.
14. **Racing acknowledgements.** They re-emit the existing row so the second dispatch succeeds (4056).
15. **Settle and recovery.** Settling disables `limitRecovery.autoResume` and `snooze`, because settled threads refuse recovery (5424).
16. **Unconditional title effect.** `apply-thread-title` is queued even with no live session (6149).

---

## 6. Corrections to the first-pass summary

- **Not everything commits through `EventSink.commitCommand`.** `writeSystemEvents` (2191) writes through `eventSink.writeWithEffects` with no receipt. The queue drainer writes in up to four separate, non-atomic transactions: stale-wake cancellation, the PR-wake rewrite, the hold or the start, and `failQueuedRunStart` on error. It re-reads the projection between writes.
- **Starting a queued run is not a command.** It is a system procedure that ends with an outbox `provider-turn.start`, plus `resumeQueuedRuns` at boot.
- **Handlers call other handlers.** Settle calls `dispatchRuntimeRequestRespond` and `dispatchQueuedRunCancel`; `pull-request-watch.sync` calls `dispatchThreadMutation` and `dispatchMessage`. These share one events Ref. Steer requeue dispatches whole commands.
- **More live I/O than listed:**
  - `providerSessions.get` (steer, in-session model apply);
  - `sessionHasBackgroundWork`;
  - `fileSystem.stat`;
  - `serverSettings.getSettings`;
  - adapter `getCapabilities` and `planSelectionTransition`;
  - `runtimePolicy.resolve`;
  - `checkpointService.prepareRootRunScope`;
  - `contextHandoffService` (reads history);
  - outbox lookups by id;
  - `eventSink.latestSequence`;
  - `projects.get`.

  Delegation also pushes into the in-memory `continuationRequests` queue.
- **`dispatchThreadMutation` handles core settings.** It serves 30 command types, including `provider.switch`, `thread.model-selection.set`, `runtime-mode.set` and `interaction-mode.set`, so core model and mode changes live there.
- **A steer restart keeps the same run id** and replaces `userMessageId`. "Restart" in the core scope maps to this path.

---

## 7. Exactly what was read

- **Read in full, line by line:** `apps/server/src/orchestration-v2/Orchestrator.ts` 2213–7795. This is the assigned 2213–7200 plus the end of `dispatchSteerIntoRun` (7200–7761) and the two guards after it (7764–7795).
- **Also read, outside the range:** Orchestrator.ts 2185–2212, 1141–1175, 1353–1404 and 14544–14570; `apps/server/src/orchestration-v2/CommandPolicy.ts` 145–155; `packages/contracts/src/orchestrationV2.ts` 795–860.
- **Not read:** helpers referenced but defined elsewhere, including `usageLimitHoldsQueue`, `wakeWorkStartedAt`, `planDelegatedCompletionDelivery`, `queuedRunsInDeliveryOrder`, `isStalePullRequestWatchWake`, `currentPullRequestWatchWake`, `closePendingLinkRequests`, `dispatchRuntimeRequestRespond`, `dispatchQueuedRunCancel`, `dispatchMessage`, and the injected services. They are described only from how they are called.
