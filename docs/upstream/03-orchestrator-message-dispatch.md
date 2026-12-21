> Read at upstream `5c94125b`, corrected against `e6cb4d2b65` (the pin). Line numbers are the pin's; `~` marks an approximate or changed range.

# Orchestrator.ts lines ~7675–13267: message dispatch, steering, delegation and card handlers
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07; corrected against `e6cb4d2b65` on 2026-12-21 (the diffs of these handlers; unchanged passages were not reread)
- Scope: apps/server/src/orchestration-v2/Orchestrator.ts lines ~7675–13267, read line by line
- Pass: second pass

All line numbers refer to `apps/server/src/orchestration-v2/Orchestrator.ts` unless another file is named. Other files cited: `apps/server/src/orchestration-v2/CommandPolicy.ts` and `apps/server/src/orchestration-v2/ThreadManagementService.ts`.

Context for readers: every handler appends domain events to a `Ref<Array<OrchestrationV2DomainEvent>>` through `emit(events, command)`, and outbox effects to a `Ref<Array<PendingOrchestrationEffectV2>>`. Nothing is written until the command commits, so a handler that fails after emitting events loses those events. Several checks in this range depend on that.

## Changed since 5c94125b

**Steering (what an ordinary chat sees).**
- A steered user message now starts as `pending`, not `completed`, when the session reports steer acceptance, a provider turn exists, and it is not a delegated completion (notifications: only launch notices). The adapter's `steer.updated` completes it; an unread one is queued again.
- A `message.dispatch` with `creationSource: "mcp"` that would steer into a turn waiting on a live user question fails with `OrchestratorSteerBlockedByQuestionError` (not recorded as a rejection). Queued promotions and people's sends still steer.
- A scheduled `auto` send (`scheduledTaskId` set) joins a turn only if `unattendedSteerAllowed` (CommandPolicy.ts): the run is running with a running turn, no pending request, no held queue, a provider that steers without interrupting tools, the same model selection; otherwise it queues. It never stops a run for `/goal`.
- An agent's `auto` send now also queues when any non-held queued run (not a parked steer) has waited 5 minutes (`QUEUED_TURN_STEER_WINDOW_MS`); the "same sender" check understands `linkedSender`.

**Load and guards.** Every send except idle compaction loads with `omitOlderCompletedRuns: "dispatch"`. A provider switch (full reload) is now detected from fork or merge-back transfers, the thread the send would use, the queue tail's destination, or an active run with another selection. A send to a deleted or archived thread is rejected ("Thread X is deleted."/"is archived.") after the no-op guards. `retryOfRunId` no longer exists.

**Queue and start.**
- `message.dispatch` can be run with `preserveQueueHold` (a question answered by message): it does not release a held queue.
- A queued model selection whose provider instance was removed falls back to the thread's.
- A send also queues behind a run whose start is deferred by a pending rewind (`rewindStarts`).
- Pending provider threads are now `derive.pendingProviderThread({ driver, attemptId })`; threads retired by compaction are not reused.
- Starting on another provider thread is refused while a rollback is pending: "Wait for the thread to finish rewinding before changing providers."
- The checkpoint cwd comes from `runtimePolicy.resolve(..., includeWorkspace: false)`.

**Forks and switches (not daily use).** A side chat inherits a digest of the parent's later turns (`readSideChatDigest`); a provider switch with only inherited history still builds a handoff; a fork handoff keeps no `sourceThreadId` unless it is a side chat.

## 1. Structural map

| Lines | Function | What it does |
|---|---|---|
| ~7675–8514 | `dispatchSteerIntoRun` | Delivers a steer (active steering) or a restart (new attempt) into the running turn. Called from `dispatchMessage` (9404 area) and from the `queued-message.promote-to-steer` handler (14377). |
| ~7840–7939 | `appendSteeringMessage` (nested in the above) | Emits the user `message.updated` and the `user_message` `turn-item.updated` for a steer. |
| 8517–8534 | `refuseNativeSubagentMessage` | Loads the thread; rejects with `OrchestratorSubagentThreadReadOnlyError` if `isProviderNativeSubagentThread(thread)`. Returns the thread. |
| 8536–8548 | `refuseMovedThread` | Rejects with `OrchestratorThreadMovedError` if `thread.handoff.state` is `departing` or `departed`. |
| ~8550–11573 | `dispatchMessage` | The whole send pipeline (phases below). |
| 11576–11589 | `backgroundSubagentOutlivesRun` | `projectionStore.getThreadShell` probe: shell exists, not archived, `activeRunId === null`, `latestRunId === run.id`, and `hasPendingBackgroundSubagent(shell.pendingBackgroundTasks, run.providerInstanceId)`. |
| 11591–11856 | `dispatchDelegatedTaskRequest` | `delegated_task.request`: creates a child thread, subagent node, task and turn item on the parent, then calls `dispatchMessage` recursively for the child. |
| ~11858–12094 | `recordSubagentFollowup` | Runs after a send to a subagent child thread; binds the new child run to a follow-up task on the parent. |
| 12097–12132 | `dispatchThreadLinkOriginAdopt` | `thread.link-origin.adopt`: sets `linkOrigin.adopted = true`. |
| ~12135–12268 | `dispatchThreadHandoffUpdate` | `thread.handoff.update`: compare-and-set on the thread's move (handoff) state; can accept a pending move-request card. |
| 12275–12420 | `dispatchRemoteDelegatedTaskRequest` | `delegated_task.remote.request`: records a delegated task that runs in a linked environment (node, task, turn item; no child thread here). |
| ~12428–12596 | `dispatchRemoteDelegatedTaskComplete` | `delegated_task.remote.complete`: records the remote result and plans completion delivery to the parent. |
| 12599–12672 | `dispatchRemoteDelegatedTaskStart` | `delegated_task.remote.start`: moves a pending remote task to running. |
| ~12679–12710 | `dispatchRemoteDelegatedTaskStop` | `delegated_task.remote.stop`: records that a stop is owed to a finished remote task. |
| 12712–12742 | `emitRemoteStopOwed` | Emits `subagent.updated` with `remoteChild.stoppedThere = false` and `stopCount + 1`. |
| 12746–12854 | `dispatchDelegatedTaskWakePolicy` | `delegated_task.wake-policy`: changes `completionWake`; may plan a delivery. Returns a parent run id (consumed at 19268 as `updateDelegatedCompletionOnlyRunId`). |
| ~12856–12958 | `dispatchCreatedThreadRecord` | `thread.created.record`: adds a `thread_created` turn item on the parent run. |
| 12960–13077 | `dispatchSecretRequestRecord` | `secret_request.record`: upserts a `secret_request` card. |
| 13080–13169 | `dispatchFeedbackRequestRecord` | `feedback_request.record`: upserts a `feedback_request` card. |
| 13172–13267 | `dispatchHandoffRequestRecord` | `handoff_request.record`: upserts a `handoff_request` (move this thread) card. |

Helpers outside the range that I read to understand calls:

| Lines | Helper | Behaviour |
|---|---|---|
| 7164–7173 | `turnStartedModes(attempts, run)` | The active attempt's `startedModes`, default `{ runtimeMode: "full-access", interactionMode: "default" }`. |
| 7175–7184 | `limitForbidsParkedSteer` | True when a `DispatchModeLimit` (narrowed to `runtimeModeCeiling`) would refuse a full-access/default turn. Comment: a parked steer is later delivered by the server without the caller's limit. |
| 7186–7210 | `refuseAboveDispatchModeLimit` | Fails with `OrchestratorThreadAboveModeLimitError` if the modes exceed the limit; also writes the refusal into `limit.refused`. |
| 7589–7606 | `ensureWithinTurnInputLimit` | `expandAssistantCitationsForProvider(text).length > PROVIDER_SEND_TURN_MAX_INPUT_CHARS` fails with `OrchestratorCommandRejectedError`. |
| 7608–7634 | `ensureSteeringMessage` | The input limit, then rejects maintenance commands (`/compact`, `/logout`) and goal commands (`parseGoalCommand !== null`): these "must run as a separate turn". |
| 7636–7673 | `dismissPendingSecretRequests` | Store read of the run's `secret_request` items with status `waiting`; each with `secretStatus === "pending"` gets `turn-item.updated` with status `cancelled`, `secretStatus: "cancelled"`. Used by `message.dispatch`, `queued-message.promote-to-steer` and `run.interrupt`. |
| 15667–15671 | `stopReachedRun(command, threadId, runId)` | `projectionStore.hasRunInterruptRequest(threadId, runId)`: a committed-store read. |
| 1048 | `isLiveRun` | `preparing`, `starting` or `running` (excludes `waiting`). |
| 1030–1046 | `mayStartSubagentFollowup` | False for scheduled tasks, restart continuations and compaction messages. For notifications: true unless the source is a `monitor` with outcome `updated`. Otherwise true for user sends, `creationSource === "mcp"`, or usage-limit continuations. |
| 1248–1267 | `followsCurrentConversation(message)` | True if the message has `delegatedCompletion`, has `followsThreadSelection === true`, or is a non-buffered `monitor` notification. |
| 1278–1289 | `queueTailModelSelection` | The last queued run (in delivery order) that does not follow the current conversation; its selection, else the thread's. |
| 1807–1833 | `dispatchProviderThread` | For `freshContext` or a notification: the thread's active provider thread. Otherwise the delegated parent run's provider thread, if it does not predate the context boundary; else `conversationProviderThread`. |
| CommandPolicy.ts:82 | `isNativeMaintenanceCommand` | No attachments and trimmed lowercase text is `/compact` or `/logout`. |
| CommandPolicy.ts:113 | `resolveMessageDispatch` | `resolveMessageDispatchIntent`, then a `steer_active` slash command becomes `queue_after_active`. |
| CommandPolicy.ts:132 | `resolveMessageDispatchIntent` | `resolveDeliveryIntent`; then a `steer_active` whose target message is a maintenance command becomes queue; and a provider that cannot actively steer and for which `providerSwitchWaitsForTurn` is true becomes queue. |
| CommandPolicy.ts:156 | `isActiveRun` | `preparing`, `starting`, `running` or `waiting`. Imported by Orchestrator.ts. |
| CommandPolicy.ts:189 | `providerSwitchWaitsForTurn(turns)` | `supportsQueuedMessages && !(supportsInterrupt && supportsSteeringByInterruptRestart)`. |
| CommandPolicy.ts:~270 | `resolveDeliveryIntent` | Rules listed in section 2.2. |
| ThreadManagementService.ts:647 | A second `isActiveRun` | Uses `ACTIVE_RUN_STATUSES`. Not the one Orchestrator.ts imports. |

### Call sites in `dispatchOnce` (outside the range, read for context)

- 18651: `thread.create` runs `dispatchThreadCreate`, then `dispatchMessage(withoutGuestAttribution(initialMessage))` if `threadCreateInitialMessage(command)` returns one. The result becomes `cancelUnsettledEffects`.
- 18929–18964: `thread.metadata.update` with a `metadataUpdateContinuation`: `refuseNativeSubagentMessage` and `refuseMovedThread`, then `dispatchThreadMutation`, then `dispatchMessage(continuation)` and `recordSubagentFollowup`.
- 18988–19003: `message.dispatch`: `refuseNativeSubagentMessage`, `refuseMovedThread`, optional `emitGuestMessageSent` (guest send replaces the text and sets `context: { version: 1, records: [], guest }`), then `dispatchMessage`, then `recordSubagentFollowup`.
- 13941 (another engineer's range): an answer path calls `dispatchMessage` (with `preserveQueueHold`) then `recordSubagentFollowup`; another at 13445 (link request).
- `dispatchMessage`'s return value is `cancelUnsettledEffects`. Only the queue path with `queuedRunStop` returns something (`return yield* stopRunForQueuedCommand(...)` at 9945). `stopRunForQueuedCommand` starts at 16888; I read only its signature and return statements, not its body.

## 2. Handlers in detail

### 2.1 `dispatchSteerIntoRun` (~7675–8514)

**Input:** command (`message.dispatch` or `queued-message.promote-to-steer`), events and effects Refs, a projection subset (`runs`, `messages`, `providerSessions`, `providerThreads`, `providerTurns`, `subagents`, `attempts`, `nodes`, `thread`, `turnItems`), `modelSelection`, `targetRunId`, `messageId`, `text`, `attachments`, optional `context`, `createdBy`, `creationSource`, optional `scheduledTaskId`, `senderThreadId`, `linkedSender`, `idleCompaction`, `delegatedCompletion`, `notification`, and `forceRestart`.

**Rejections, in order** (all `OrchestratorDispatchError` unless noted):
1. The target run is not in the projection (7713).
2. `ensureSteeringMessage` fails (7720): input limit, maintenance command, or goal command.
3. `!forceRestart && isSlashCommand(input)` (7722): "Commands must run as a separate turn. Queue it or wait for the active turn to finish."
4. The target run's own user message is a maintenance command (7733): "Wait for context compaction to finish..." for `/compact`, else "Wait for sign-out to finish...".
5. `targetRun.rootNodeId === null` (7744).
6. `targetRun.status !== "running"` (7751).
7. `stopReachedRun(...)` returns true (7760): "is stopping and cannot be steered". Comment: the run reads as running until its provider stops, but a steer accepted after Stop never reaches the agent.
8. The target's provider thread is missing or has `providerSessionId === null` (7767).
9. No provider turn with `runAttemptId === targetRun.activeAttemptId` and `status === "running"` (7778).
10. Live probe: `providerSessions.get(providerSessionId)` returns none (7789–7805).
11. Adapter I/O: if the selection changed (`!modelSelectionsEqual`) but the provider instance did not, `adapter.planSelectionTransition({ current, target, sessionCapabilities })` is called (7813). A result of type `reject` fails with its `reason` (7833). Adapter lookup errors become `OrchestratorProviderAdapterError`.

**Choosing between active steering and restart (7940–7957):**
- `selectionMustApplyNow = selectionChanged && (providerInstanceChanged || selectionTransition?.type !== "apply_on_next_turn")`. Comment: a selection the provider applies on its next turn joins the running turn as a steer; restarting would end the turn's native subagents, which a steer must never do.
- `attachmentsNeedRestart = attachments.length > 0 && capabilities.turns.activeSteeringAcceptsAttachments === false`.
- `commandPolicy.decideSteeringExecution({ commandId, threadId, providerInstanceId, capabilities, forceRestart: forceRestart || selectionMustApplyNow || attachmentsNeedRestart })` returns the policy.

**Active steering path (`steeringPolicy === "active_steering"`, 7210–7280):**
1. `refuseAboveDispatchModeLimit` with `turnStartedModes(attempts, targetRun)`. Then, for an MCP `message.dispatch`, fail with `OrchestratorSteerBlockedByQuestionError` if `liveQuestionRequestIds` for this provider turn is not empty (the projection subset therefore includes `runtimeRequests`).
2. `steerCarriesSelection = delegatedCompletion === undefined && notification === undefined`. If true and the thread's instance or selection differs from `modelSelection`, emit `thread.provider-switched` (instance changed) or `thread.model-selection-updated`, payload = thread with the new `providerInstanceId`, `modelSelection`, `updatedAt`.
3. If `steerCarriesSelection && createdBy === "user" && scheduledTaskId === undefined`: `dismissPendingSecretRequests`. Comment: user steers unblock a waiting `request_secret` call; background wakes and scheduled runs leave the card open.
4. `appendSteeringMessage` on the current run, root node and provider turn.
5. Effect `provider-turn.steer`, id `effect:${commandId}:provider-turn.steer:${providerTurn.id}`, request `{ providerSessionId, providerThreadId, providerTurnId, messageId, modelSelection? (only if steerCarriesSelection), steerFollowUpAfterRunOrdinal: Math.max(0, ...runs.map(r => r.ordinal)) }`.
6. The run row is not changed.

**`appendSteeringMessage` events:**
- `message.updated`: role `user`, `streaming: false`; copies `createdBy`, `creationSource`, and the optional `delegatedCompletion`, `notification`, `scheduledTaskId`, `senderThreadId`, `linkedSender`, `idleCompaction`, `context`.
- `turn-item.updated`: type `user_message`, id `idAllocator.derive.userTurnItem({ messageId })`, status `pending` with `completedAt: null` while awaiting the agent's receipt (see the top of this note), else `completed`, ordinal = the given one or `nextTurnItemOrdinal(projection)`, `inputIntent` `promoted_queued_to_steer` for promotions, else `steer`, optional `modelSwitch`. The payload is wrapped by `notificationTurnItem(turnItem, message, notificationTasks(threadId, message, projection.subagents))`.

**Restart path (~8045–8513):**
- Attempt ordinal = max attempt ordinal of the run + 1. Ids: `idAllocator.derive.runAttempt({ runId, attemptOrdinal })`, `idAllocator.derive.rootNodeAttempt({ runId, attemptOrdinal })`.
- `canResumeAcrossInstances`: the instance changed, the provider thread has a `nativeThreadRef`, and `providerSwitchService.plan(...)` returns transition `restart_and_resume`. The plan is computed with the thread's selection set to the target run's selection.
- `requiresProviderThreadHandoff = (providerInstanceChanged && !canResumeAcrossInstances) || selectionTransition?.type === "create_with_handoff"`.
- `requiresProviderSessionRestart = canResumeAcrossInstances || selectionTransition?.type === "restart_session"`.

*Handoff branch (~8091–8221):*
- Target adapter `getCapabilities()`; `commandPolicy.ensureContextHandoff` with strategy `full_thread_summary`.
- Reuse the first `rootProviderThreadsForProvider(projection, instanceId)` that is not the current one, else build a new provider thread: id `idAllocator.derive.pendingProviderThread({ driver, attemptId })`, status `not_loaded`, first and last run ordinal = the target run's.
- The session id is the existing thread's, else `providerSessionIdFor(...)`.
- Transfer id from `idAllocator.allocate.contextTransfer({ type: "provider_handoff" })`.
- `contextHandoffService.prepareProviderHandoff` with `coveredRunOrdinals: { from: max(1, contextBoundary), to: targetRun.ordinal }` and items from `readHandoffItems` (limited to runs at or after the boundary when the boundary is non-zero).
- The handoff id is added to the provider thread's `handoffIds`.
- A `provider_handoff` context transfer is built already `consumed`, with resolution `{ strategy: "portable_context", contextHandoffId }`.
- Session transition `{ type: "detach" }`.

*Session-restart branch (8222–8240):* a new session id from `idAllocator.allocate.providerSession`; the provider thread moves to the new instance and session with status `not_loaded`; session transition `{ type: "replace", replacementProviderSessionId }`.

*Then:*
- `resolveCheckpointCwd(thread, modelSelection)`.
- `checkpointService.prepareRootRunScope` with cwd = `checkpointCwd ?? thread.worktreePath ?? session.providerSession.cwd`.
- Restarted run: same id; new `providerInstanceId`, `modelSelection`, `providerThreadId`, `rootNodeId`, `activeAttemptId`; `userMessageId` = the steer message; status `starting`; `contextHandoffId` = new handoff id or the old value.
- New attempt with reason `steering_restart`, status `pending`. New root node: kind `root_turn`, status `pending`, `countsForRun: true`, with the checkpoint scope id.

*Events, in emission order:*
1. Old attempt `run-attempt.updated` with status `superseded`, `completedAt: now` (if it exists).
2. Old root `node.updated` with status `interrupted` (if it exists).
3. If the selection changed: `thread.provider-switched` or `thread.model-selection-updated`.
4. If handoff or session restart: `provider-thread.updated`.
5. `context-handoff.updated` (if a handoff was made).
6. `context-transfer.created` (if a handoff was made).
7. `run.updated` (the restarted run).
8. `run-attempt.created`.
9. `node.updated` (new root).
10. `checkpoint-scope.created`.
11. `acceptDelegatedCompletionDelivery({ messageId: targetRun.userMessageId })`. Comment: the restart replaces the run's input, so the wake it was running can no longer be settled at its terminal.
12. If a handoff was made: a `handoff` turn item, id `idAllocator.derive.runSignalTurnItem({ runId, signal: "context-handoff:${handoffId}" })`, title "Provider handoff", ordinal `steeringOrdinal`.
13. `dismissPendingSecretRequests`: unconditional here, unlike the active path.
14. `appendSteeringMessage` on the new root, `providerTurnId: null`; `modelSwitchSince(projection, modelSelection)` only when there is no handoff; ordinal `steeringOrdinal`, or `+1` when a handoff item was added.

*Then:* if `targetRun.activeAttemptId === null`, reject (8488). This check runs after the events were emitted; it is harmless because the event Ref is discarded on failure.

*Effect:* `provider-turn.restart`, id `effect:${commandId}:provider-turn.restart:${providerTurn.id}`, request `{ providerSessionId, providerThreadId (the old one), providerTurnId, interruptedAttemptId, runId, sessionTransition? }`.

The restart path does not call `refuseAboveDispatchModeLimit`; only the active-steering path does.

### 2.2 `dispatchMessage` (~8550–11573)

#### Phase A: load and early guards (~8556–8836)
- `ensureWithinTurnInputLimit(command.text)`.
- `keepRunIds` = `manualContinuationOfRunId`, `restartContinuationOfRunId`, `usageLimitContinuationOfRunId`, `steerFollowUpOfRunId`, `delegatedCompletion.parentRunId`, and the steer or restart `targetRunId`.
- `getProjectionWithPendingEvents(threadId, events, opts)`. Without `idleCompaction`, opts are `{ keepRunIds, keepMessageId, omitOlderCompletedRuns: "dispatch" }`. With `idleCompaction`, the full projection is loaded (comment: the busy check looks for a delegated result's message under any old run).
- **Steer follow-up guard (~8582–8607).** No-op when the source run is missing, or the mode is not `queue_after_active`, or the message is not already on the source run, or the thread is archived or deleted, or Stop reached the source (except for a launch notice, which is then queued held).
- **Stale question wake (8608–8619).** No-op if `isStaleQuestionWake(projection, messageId, notification)`.
- **Provider switch reload (~8620–8648).** Unless idle compaction: reload the full projection when there is a fork or merge-back transfer; or the dispatch provider thread or the active one belongs to another instance than the send's destination or the queue tail's; or (ordinary send) an active run has another model selection. Comment: a new native thread needs history back to its last delivery.
- **Manual continuation (~8649–8669).** Reject with "This thread can no longer be resumed from that run." unless all hold: mode `start_immediately`; the source exists; the source is `interrupted`, or its `latestRootProviderFailure` is class `usage_limit` or has code `WORKSPACE_MISSING_ERROR_CODE`; the source is `latestExecutedRun`; not archived or deleted; no runtime request has `status === "pending"`.
- **Usage-limit continuation (~8670–8715).** Starts nothing unless all hold, and then stores one `thread.metadata-updated` with the thread as it is and returns: `usageLimitBlockedRun(...)` is this run; `threadShellFromProjection(...).lastErrorClass === "usage_limit"`; `limitRecovery.autoResume`; `recovery.requestId === command.usageLimitRecoveryRequestId`; `recovery.runId === run.id`; `recovery.resetAt === usageLimitRecoveryResetAt(run, runs, turnItems)`; the reset time has passed; not archived or deleted; `settledOverride !== "settled"`; the thread's instance equals the run's; no pending runtime request; not snoozed into the future. In that event, if recovery matches and the thread is archived, on another instance, has a pending request or is snoozed, `limitRecovery.requestId` is rewritten to the command id. The event names no provider instance.
- **Restart continuation (~8717–8764).** No-op if the source is missing; or it is neither `isRestartContinuationSource` nor `continuationFailedBeforePrompt`; or the thread's instance differs from the source's; or `restartContinuationBlockReason(...)` gives a reason (it covers archived and deleted, and reads the source run's `secret_request` items); or any other run that is not `queued` and not `cancelledBeforeStart` ran after the source (`runRanAfter`); or Stop reached the source.
- **Idle compaction (~8769–8793).** When `idleCompaction === "beforeCacheExpires"`, no-op if `idleCompactionWindow(...)` is now null, or any run is queued or active, or has `delegatedCompletion.disposition === "open"` with a delivery whose message does not exist yet.

- **Archived or deleted (new).** After these guards, such a thread rejects the send.

Every "no-op" above emits `thread.metadata-updated` with the unchanged thread and returns. A comment there says this preserves the row so stale automatic deliveries get an accepted receipt without changing work or retrying.

- **Read watermark (8806–8825).** If `lastVisitedAt === null` and this is not a maintenance command: `thread.metadata-updated` with `lastVisitedAt = now - 1ms`, folded into the local projection via `applyToProjection`. Comment: null keeps imported history read; the offset keeps a completion in the same millisecond unread.
- **`continuedTaskId` (~8832–8836).** For a restart continuation, or a steer follow-up that is not a delegated completion: that source run's `delegatedTaskId`. Otherwise, if `senderThreadId === threadId`: the active run's `delegatedTaskId`.

#### Phase B: thread side events (8838–8947)
- `settledOverride !== null` emits `thread.unsettled` with `settledOverride: null`, `settledAt: null`; `unsettledAt` is kept if the override was `active`, else set to now.
- `snoozedUntil != null` and not an automatic wake emits `thread.unsnoozed`. Automatic wake = has `notification`, `delegatedCompletion` or `scheduledTaskId`.
- **Title.** `onlyMaintenanceHistory`: every user message and user turn item is a maintenance command; if so, a store read of all user messages confirms it (a missing thread counts as empty). `seedsUntitledThread`: `titleSeed` is set, `getMessageCount === 0`, and `!hasTitleSetBeforeFirstMessage`. If not a maintenance command and (`seedsUntitledThread`, or a user send with `titleRenamed !== true` and `onlyMaintenanceHistory`): emit `thread.metadata-updated` with title = `titleSeed ?? title` and `titleRegeneration: { requestId: commandId, startedAt }`, and enqueue `pendingThreadTitleGenerationEffect(commandId, threadId, { type: "initial", messageId })`.

#### Phase C: dispatch-mode resolution (~8948–9398), in order
`resolveDeliveryIntent` (CommandPolicy.ts:~270), which runs first inside the resolvers:
- No `deliveryIntent`: keep the requested mode.
- No active run (`findLast(isActiveRun)`): `start_immediately`.
- `steer`: `steer_active` on the active run. `restart`: `restart_active` on it.
- `auto`: `queue_after_active` if the run is `preparing` or `starting` or has no running provider turn. Otherwise, by capability: `supportsActiveSteering` gives steer; `supportsQueuedMessages` gives queue; `supportsSteeringByInterruptRestart` gives restart; else queue.

Then in `dispatchMessage`:
1. `modelSelection = command.modelSelection ?? thread.modelSelection`. A goal command counts only if `goalDriverFor(command, instanceId)` exists. Non-goal sends use `resolveMessageDispatch`; goal commands use `resolveMessageDispatchIntent`.
2. **Too late to steer (8961–8983).** A steer or restart whose target is `completed`; or a restart whose target is not active; or a target that is `running`/`waiting` whose latest provider turn is `completed` (or, for restart, not `pending`/`running`) becomes `start_immediately`.
3. **Stop reached, auto (8988–8994).** `deliveryIntent === "auto"`, mode steer or restart, and Stop reached the target: `queue_after_active`.
4. **Agent ordering barrier (~8999–9042).** An `auto` send with `createdBy === "agent"` in steer or restart mode queues if a non-held queued run without `steerWhenReadyRunId` is at least 5 minutes old, or if any queued run (not `queueHeld`, not `explicitQueue`) has a message (`getMessagesById` store read) created by an agent with the same `linkedSender`, or, without one, the same `senderThreadId`.
5. **Restart that Stop reached (9045–9050):** `start_immediately`. Then **scheduled steer (9051–9065):** `scheduledTaskId` set, `deliveryIntent === "auto"`, mode steer or restart, and `!unattendedSteerAllowed(...)`: `queue_after_active`.
6. **Output schema.** `outputSchema` = the command's, else the continued run's (restart, then usage-limit, then manual continuation). If the command has one, `outputRequestProblem` validates it and a problem is a rejection. `freshContext` or a command output schema forces a steer or restart to `queue_after_active`.
7. **Goal command (~9099–9129).** Target = the steer or restart target; or, for `queue_after_active` with a delivery intent, `findLast(isLiveRun)`. If the send is not a scheduled `auto` one, the target is live, `goalCommandStopsActiveRun(goal, providerThread.goal?.status)` holds, the target's message is not a maintenance command, and Stop has not reached it: `queuedRunStop = { runId, reason: "Stopped to apply /goal" }`. Mode becomes `queue_after_active`.
8. **Notification rule (9130–9145).** Reject unless `createdBy === "agent"`, `creationSource` is `server` or `provider`, and the mode is `queue_after_active` (or `start_immediately` with a restart continuation).
9. **Delegated completion (9146–9185).** Reject unless agent-created, `creationSource === "server"` and `queue_after_active`. Reject as "no longer dispatchable" unless the parent run has `delegatedCompletion.disposition === "open"`, a delivery with matching `generation` and `messageId`, and the message does not already exist (exceptions: a steer follow-up, or `isUndeliveredMailboxSteer`). Stored as `{ parentRunId, generation, taskIds }`.
10. **Provider-switching steer (9189–9209).** `steer_active` with an explicit selection whose instance differs from the active target's (and Stop not reached): capabilities = `providerTurnCapabilities(projection, target)`, else the adapter's `getCapabilities().turns`. Queue if `providerSwitchWaitsForTurn(turns)`.
11. **Restart without interrupt-restart (9212–9240).** Not a maintenance command, target `running`, session turn capabilities with `supportsInterrupt && supportsQueuedMessages && !supportsSteeringByInterruptRestart`, target message not a maintenance command, Stop not reached: `queuedRunStop = { runId, reason: "Stopped to send a new message", skipsHeldQueue: true }` and mode `queue_after_active`.
12. **Background result upgrade (~9241–9299).** If not `freshContext`, not a steer follow-up, not a slash command, and either a delegated completion whose tasks all have `completionWake === "always"` or `notification.source.kind === "delegated_task"`, a launch notice (`isLaunchCompletion`) or a goal notice. A goal notice is server-created with notice kind `command`, or `monitor` with `pullRequest`. Then, with a running run, a running turn, a session id, an active goal (for goal notices), `unattendedSteerAllowed` and a session that reports steer acceptance (both for launch notices), and an active message that is not a maintenance command, call `providerSessions.get` (live probe). If `supportsActiveSteering && activeSteeringInterruptsTools !== true` and Stop has not reached the run, mode becomes `steer_active` on that run.
13. `notification`: for manual continuations, replaced with `{ source: { kind: "system" }, outcome: "updated", summary: "Resumed thread" }`. `dispatchText`: `""` for manual continuations; `delegatedCompletionWakeDetail(taskIds, subagents)` for delegated completions; else `command.text`.
14. **Source plan (9314–9362).** Reject if the plan is not of kind `proposed_plan` ("does not exist"), is from a different project, or is not `active`. `completeSourcePlan` later emits `plan.updated` with status `completed`.
15. **Parked steer (9364–9398).** A `steer_active` whose target is `preparing`/`starting`, or `running` with no running turn, and Stop not reached: if `limitForbidsParkedSteer`, queue. Otherwise adapter `getCapabilities`, `decideSteeringExecution` (no `forceRestart`), `ensureSteeringMessage`, set `steerWhenReadyRunId = target.id`, and queue.

#### Phase D: steer or restart (~9399–9429)
`ensureGoalCommandSupported`, then `dispatchSteerIntoRun`. `modelSelection` is the picker's for normal sends; for delegated completions or notifications it is the target run's own selection. `forceRestart = mode === "restart_active"`.

#### Phase E: pre-queue checks (~9431–9537)
- `activeProviderThread = dispatchProviderThread(...)`; `activeRun = runs.find(isActiveRun)`.
- `worktreeMissingRun`: no active run; mode queue or start; the latest executed run is `failed` or `interrupted` with `startedAt === null` and `workspacePreparation.type === "worktree"`; and `thread.worktreePath === null`.
- If no active run, no worktree-missing run, mode queue or start, and `worktreeSetupTracker.workspaceIsHeld(threadId)`: reject "still preparing its worktree".
- `queueBehindRun = activeRun ?? worktreeMissingRun ?? steerFollowUpSource ?? deferredRun` (`deferredRun`: the queued run a pending rewind will start; not for restart continuations). `shouldQueue = queueBehindRun !== undefined && mode in {defer_start, start_immediately, queue_after_active}`.
- `followsThreadSelection` (stored on the message): no explicit selection, and either a scheduled task, or queued and neither `followsCurrentConversation` nor `isBufferedProviderNotification`.
- Queued model selection: `queueTailModelSelection(projection)` when queued, not behind a steer source, not parked, no explicit selection, no `queuedRunStop`, does not follow the current conversation, and is not a buffered provider notification. If that tail's instance no longer exists, the thread's selection.
- `ensureGoalCommandSupported`.
- **Held queue release (~9509–9537).** `sentByUserFromClient`: not a steer follow-up, user, `creationSource` `web` or `mobile`, not scheduled. If it starts or queues a run, was not called with `preserveQueueHold`, and `!worktreeSetupPending(projection)`, every queued run with `queueHeld === true` gets `run.updated` with `queueHeld: false`. Comment: client messages resume held queues; server continuations and scheduled tasks do not; provider failures or usage limits re-hold.

#### Phase F: queue path (~9538–9957)
- Reject if any merge-back transfer is pending: "queued merge-back consumption is not implemented yet".
- Provider thread = `activeProviderThread`, else `queueBehindRun`'s. Reject if none.
- `ordinal = nextRunOrdinal(projection)`; `runId = idAllocator.derive.run({ threadId, ordinal })`.
- Target provider thread: none for `freshContext`; the queue provider thread if the instance matches; else the first `rootProviderThreadsForProvider` (skipping threads retired by compaction).
- `commandPolicy.ensureQueuedMessages` with the session's capabilities, else the adapter's.
- A new provider thread when needed: id `derive.pendingProviderThread({ driver, attemptId })`, `providerSessionId: null`, `not_loaded`, null run ordinals.
- Attempt id `derive.runAttempt({ runId, attemptOrdinal: 1 })`; root `derive.rootNode({ runId })`.
- Checkpoint scope is null when `queueBehindRun.status === "preparing"` or the worktree is missing; otherwise `resolveCheckpointCwd`, then `prepareRootRunScope` with cwd `checkpointCwd ?? session.cwd ?? thread.worktreePath ?? process.cwd()`.
- `skipsInheritedHold`: worktree setup resolved, active run exists, queue held, Stop has not reached the active run, and one of: a client send with `preserveQueueHold`; an agent `provider` send; a `freshContext` run of the same scheduled task as the active run.
- **Steer follow-up slot (~9668–9690).** `queuePosition = max(queuePosition ?? ordinal)` over queued runs with `ordinal <= steerFollowUpAfterRunOrdinal`, or whose message is an earlier user turn item (by turn-item ordinal) than this one; plus 1.
- Run fields: status `queued`; optional `explicitQueue`, `steerWhenReadyRunId`; `queueHeld: true` if the worktree is missing, or Stop reached a launch notice's follow-up source, or the steer source run is `cancelled` (comment: a restart cancels its run and nobody knows whether the provider read the steer, so a person decides), or (nothing released, queue held, not `skipsInheritedHold`, and not `skipsHeldQueue`). `queuePosition`: 1 with a `queuedRunStop`, else the steer slot, else max + 1. Also carries `sourcePlanRef`, continuation ids, `delegatedTaskId` (from `continuedTaskId`), `freshContext`, `outputSchema`.
- **Events:**
  1. `provider-thread.updated` (only for a new thread).
  2. `run.created`.
  3. With a steer slot: `run.updated` for each queued run at or after the slot, `queuePosition + 1` (and `queueHeld: false` if it was just released).
  4. `plan.updated` (source plan completed).
  5. `run-attempt.created` (reason `initial`, `pending`).
  6. `node.updated` (root, `pending`).
  7. `checkpoint-scope.created` (if a scope exists).
  8. `message.updated`.
  9. If a user turn item for this message already exists (in the projection, or for a steer follow-up in the store): `turn-item.updated` re-pointed to the new run, node and provider thread, `providerTurnId: null`, `inputIntent: "queued_turn"`, status `pending`, null start and completion times. A `notification` item of the source run is rewritten the same way into a `user_message`.
- With `queuedRunStop`: `return yield* stopRunForQueuedCommand({ projection: reloaded with pending events, queuedRunId, targetRunId, reason, now })`.
- **No `provider-turn.start` effect** on this path.

#### Phase G: fork, merge-back and session decisions (~9958–10079)
- `supersedesForkTransfer = freshContext && scheduledTaskId === undefined`. Comment: a scheduled fresh run is a side conversation, so it must not drop the fork's context. Otherwise `pendingForkTransfer = pendingForkTransferForThread(projection)`.
- Merge-back: reject if pending transfers come from more than one source thread. The latest is used; the rest are superseded.
- If the thread's selection or instance differs: `thread.model-selection-updated` (same instance) or `thread.provider-switched`. This is emitted before the next rejection; harmless because events are discarded on failure.
- `freshContext` with a pending fork or merge-back transfer: reject. Message is "Send a message without /clear to apply the merged context first." for merge-back, else "A fresh session can't start while a fork or merge is still being applied."
- `ordinal`, `runId`; `contextBoundary = freshContext ? ordinal : contextBoundaryOrdinal(projection)`; `latestCompletedRun`; `latestHandoffRun = findLast(isHandoffSourceRun)`; `legacyImportItems = readHandoffItems(threadId, [null])` when `historyOrigin === "v1_import"` and the boundary is 0.
- `isProviderSwitch`: the active provider thread's instance differs from the selection's. `providerSwitchService.plan` is computed with the thread's instance set to the native thread's owner (comment: account overlays share native history). `canResumeAcrossInstances`: not fresh, a switch, a native ref, and transition `restart_and_resume`.
- Releasable sessions: the plan's `releaseProviderSessionIds` (not `stopped` or `error`), plus `sessionsReleasedByFreshContext` when fresh.
- For each with `sessionHasBackgroundWork`: fresh scheduled task skips it (leave running); a non-fresh switch that is not `restart_and_resume` skips it (the handoff starts its own session); otherwise reject: "...still running background agents or commands, and a fresh session would end them..." (fresh) or "...switching would end them..." (switch).

#### Phase H: simple start path (~10081–10463)
Taken when there is no pending fork transfer, no pending merge-back, and (not a provider switch, or fresh context).
- Reusable provider thread = the active one unless fresh. The session id is the reused thread's, else `providerSessionIdFor`. The provider thread id is the reused one, else `derive.pendingProviderThread({ driver, attemptId })`. A change of provider thread or instance first passes `ensureProviderCanChange` (both start paths).
- Legacy import handoff when `shouldPrepareLegacyImportHandoff({ hasNativeHistory, historyOrigin, hasCompletedRun, legacyImportItemCount })`, via `contextHandoffService.prepareLegacyImport`.
- Checkpoint scope: none for `defer_start`; otherwise cwd `checkpointCwd ?? thread.worktreePath ?? process.cwd()`.
- Run status `preparing` for `defer_start`, else `starting`; `queuePosition: null`; `workspacePreparation` from `dispatchMode.workspaceStrategy`; `...wakeWorkStartedAt(projection, command)`.
- User turn item ordinal `nextTurnItemOrdinal(projection)`, `inputIntent: "turn_start"`, optional `freshContext`, `modelSwitchSince(...)` when the run has no handoff.
- For `defer_start`: a preparation item, id `derive.turnItemFromProviderItem({ driver, nativeItemId: "workspace-preparation:${runId}" })`, type `command_execution`, status `running`, title and input `WORKSPACE_PREPARATION_INPUT`, ordinal = user item + 1.
- **Events:**
  1. `provider-thread.updated`.
  2. `context-handoff.updated` (legacy import).
  3. `run.created`.
  4. `plan.updated`.
  5. Fork transfer superseded event (`forkTransferSupersededEvent`) when fresh.
  6. `run-attempt.created`.
  7. `node.updated`.
  8. `checkpoint-scope.created`.
  9. `message.updated`.
  10. User `turn-item.updated` (via `notificationTurnItem`).
  11. Preparation item.
  12. For each session to detach (other than the one in use): `provider-session.detached` with reason `FRESH_CONTEXT_DETACH_REASON`.
- **Effects:** `provider-session.detach` per detached session (id `effect:${commandId}:provider-session.detach:${sessionId}`, detail `FRESH_CONTEXT_DETACH_REASON`); `provider-turn.start` with id `effect:${commandId}:provider-turn.start:${runId}`, request `{ runId }`, except for `defer_start`.

#### Phase I: complex start path (~10464–11573)
Fork, side-chat, merge-back and provider-switch starts.
- **Fork source.** `getThreadRecords(sourceThreadId, [runs, attempts, providerThreads, providerTurns, providerSessions])`; the source run is `sourcePoint.runId`; its provider thread and turn (the latest turn for the attempt, else the attempt's `providerTurnId`).
- `sideChatFork = pendingForkTransfer && thread.lineage.sideChat === true`; `sideChatWithoutSource` = a side chat whose source point has no run (opened during the parent's first turn).
- Reject if the source run or provider thread cannot be resolved (unless side chat without source), or `sourceProviderInstanceId === null`.
- Adapter, session id (a fresh `providerSessionIdFor` when resuming across instances), `runtimePolicy.resolve`, `getCapabilities`.
- `forkFromSpecificTurn`: later non-rolled-back turns exist on the same provider thread (or, with no source turn, later runs exist). `forkCapabilities`: the source session's capabilities if it is on the same instance, else the adapter's. `sourceSessionLostForkHistory = !providerCanRollbackConversation && a later run is rolled_back`.
- `commandPolicy.decideForkExecution({ sameProvider, hasStrongNativeSource (nativeThreadRef.strength === "strong" && !lost), hasNativeTurnBoundary, sourceRunStatus, fromSpecificTurn, sourceBusy })` returns `native_fork` or `portable_context`. Native forks call `ensureNativeFork`.
- New provider threads carry `forkedFrom: { providerThreadId, providerTurnId? }` for native forks.
- Portable fork: `readForkHistoryItems`, then `prepareProviderHandoff` (strategy `full_thread_summary`, `coveredRunOrdinals = visibleDeltaRunOrdinals`).
- Side chat: parent items (inherited items first when without source; then `readSideChatDigest` of the later runs, without queued or rolled-back ones), then `prepareSideChatContext`.
- **Provider switch.** Covered runs = handoff source runs from the boundary up to `latestHandoffRun`, after the target thread's last delivered run (or all runs when merge-back forces full context). Full context is needed when there is no target thread, no native ref, or merge-back. Items: inherited, plus legacy, plus `readProviderSwitchItems`. A switch with no covered run but inherited history still builds the handoff (source point = the thread, `coveredRunOrdinals` 1–1). `ensureContextHandoff` with `full_thread_summary` or `delta_context`, then `prepareProviderHandoff` with `full_thread_summary` or `delta_since_target_last_seen`.
- Legacy import recovery handoff: a switch that cannot resume, no native ref, no completed run, legacy items present.
- Provider thread status becomes `active` (unless `error`); handoff ids appended.
- **Merge-back.** Read the source records; reject if the source run or provider thread is unresolved; `ensureContextHandoff("fork_delta_context")`; delta items = visible items since the context boundary up to the source run; `prepareForkDelta`.
- Checkpoint cwd `checkpointCwd ?? existingSession.cwd ?? thread.worktreePath ?? process.cwd()`.
- Run `contextHandoffId` = portable fork, then provider switch, then merge-back, then legacy recovery.
- **User turn item ordinal is `ordinal * 100`.** The handoff item is `ordinal * 100 - 1`, with title "Fork context", "Provider handoff", "Merge-back context" or "Imported context". A side chat shows no portable handoff item (comment: its "Context from" divider marks it).
- **Events:**
  1. Fork transfer → `pending` (native fork).
  2. Fork transfer → `resolved_portable` (portable).
  3. `provider-thread.updated`.
  4. Handoffs: portable, side chat, legacy recovery.
  5. Provider switch `context-transfer.created` (`provider_handoff`, `consumed`, resolution `portable_context` or `delta_context`, `basePoint` = the target's last completed run unless full context), then its `context-handoff.updated`.
  6. Merge-back handoff.
  7. Superseded merge-back transfers.
  8. Merge-back transfer → `consumed`.
  9. `run.created`.
  10. `plan.updated`.
  11. `run-attempt.created`.
  12. `node.updated`.
  13. `checkpoint-scope.created`.
  14. Handoff turn item.
  15. `message.updated`.
  16. User turn item.
  17. Fork transfer → `consumed` with the native or portable resolution.
  18. `provider-session.detached` per session to detach.
- **Effects:** `provider-session.detach`, with detail "Provider account changed; continuing the native thread." when resuming across instances, else "Provider or model selection changed.". When resuming across instances, the detach of the active thread's session also carries `handoffProviderThread` and `handoffRunId`. Then `provider-turn.start`.

### 2.3 Delegation, remote and card handlers

**`dispatchDelegatedTaskRequest` (11591):**
- Reads `getRunProviderRecords(parentThreadId, parentRunId, parentNodeId)`.
- Rejections: the parent run is not active and not `backgroundSubagentOutlivesRun`; Stop reached the parent; the parent node is not in the run or the run has no root.
- Ids are derived from `commandId`: `delegatedTaskNode`, `delegatedTaskThread`, `delegatedTaskMessage`, `delegatedTaskTurnItem`. Title from `subagentThreadTitle` with `subagentCount + 1`.
- The child thread comes from `makeSubagentChildThread`, with runtime and interaction modes; branch and worktree are cleared when a `workspaceStrategy` is given.
- **Events:** `thread.created` (child), `node.updated` (kind `subagent`, `countsForRun: false`), `subagent.updated` (`app_owned`, `running`), `turn-item.updated` (type `subagent`).
- Then `dispatchMessage` for the child with the **same commandId**: `senderThreadId` = parent; mode `start_immediately`, or `defer_start` with the workspace strategy.
- Rejects if the child projection has no run. Emits `context-transfer.created` of type `subagent_spawn`, `consumed`, `resolution: null`, `sourcePoint.turnItemId` = the task turn item.
- This path skips `refuseNativeSubagentMessage`, `refuseMovedThread` and `recordSubagentFollowup`.

**`recordSubagentFollowup` (11858):**
1. Return unless `mayStartSubagentFollowup`.
2. Find the last pending `message.updated` for the message.
3. Return unless the pending events contain `run.created` or `run-attempt.created` for that run. Comment: steers join an existing snapshot that cannot settle newly bound tasks.
4. The child must have `relationshipToParent === "subagent"`. A self-queued run (no notification, not a user send, not a usage-limit continuation, sender = child) is skipped.
5. Return if the run already has a `delegatedTaskId`.
6. For notifications, `latestFollowupId` = the follow-up run whose id appears in `pendingBackgroundTasks` that hold completion (`backgroundWorkHoldsCompletion`), else the newest follow-up.
7. Read the parent with run statuses `preparing`, `starting`, `running`, `waiting`, plus `includeLatestExecutedRun` and specific subagent ids.
8. The original task (`child.forkedFrom.nodeId`) must have a result.
9. An open follow-up (no `cancelledRunId`, no result): bind the run to it (`run.updated`) and stop.
10. Otherwise create a new task under `followUpOwnerRun(parent.runs)` (CommandPolicy: the latest active run, else the latest executed): `completionWake: "always"`, `completionDelivery: { state: "pending", observedByRunId: null }`, status `idle` (held queued), `pending` (queued) or `running`.
11. If the owner's `delegatedCompletion.disposition === "stopped"`, re-read it and reopen it (`disposition: "open"`, `reopenedAfterStop: true`).
12. **Events:** child `run.updated` (`delegatedTaskId`), parent `node.updated`, `subagent.updated`, `turn-item.updated`.

**`dispatchThreadLinkOriginAdopt` (12097):** rejects a deleted thread; no-op if `linkOrigin` is undefined or already adopted; otherwise `thread.metadata-updated`.

**`dispatchThreadHandoffUpdate` (12135):**
- Rejects: thread deleted; current `handoff.state ?? null` is not `command.expected`; next state `departing` while any run is active or queued.
- With `acceptRequestId`: the new handoff state must be `pending` or `departing`; the turn item must be a `handoff_request` with `handoffStatus === "pending"`; its run must exist. It emits `turn-item.updated` (`accepted`, `completed`, `acceptedEnvironmentId`, `acceptedLabel`).
- Then `thread.metadata-updated` with the handoff replaced, or removed when `command.handoff === null`.

**`dispatchRemoteDelegatedTaskRequest` (12275):**
- A follow-up when the parent has a finished task with the same `remoteChild.environmentId` and `threadId`. A follow-up must target `followUpOwnerRun`; otherwise the parent run must be active. Rejects a run with no root, or one Stop reached.
- Status `pending` if `command.queued`, else `running`; `createdBy: "agent"`; `childThreadId: null`; `remoteChild` set.
- **Events:** `node.updated`, `subagent.updated`, `turn-item.updated`.

**`dispatchRemoteDelegatedTaskComplete` (12428):**
- Reads the parent with filtered options (`omitSettledSubagents: { except: [taskId] }`, subagent turn items only, user messages only).
- Rejects if the task is not an app-owned remote task.
- A stopped report whose `stopCount` mismatches is ignored.
- If the task already has a result: a report that is not a stop calls `emitRemoteStopOwed` (a Stop or cancel here lost the race). A stop report updates `remoteChild.stoppedThere = true` unless already stopped or a stop is owed but this is not `stopped`.
- Otherwise: `planDelegatedCompletionDelivery`, then emit `subagent.updated`, `delegatedCompletionPlanEvents(...)`, `node.updated` and `turn-item.updated` with the status and result.
- Comment: runs under the parent's lock so it never interleaves with a wake-policy change or a delivery on the same task.

**`dispatchRemoteDelegatedTaskStart` (12599):** the task must be a pending remote task with no result; emits `subagent.updated`, `node.updated`, `turn-item.updated` → `running`.

**`dispatchRemoteDelegatedTaskStop` (12679):** the task must be a finished remote task; `emitRemoteStopOwed`.

**`dispatchDelegatedTaskWakePolicy` (12746):**
- Rejects a task that is not app-owned, or an unchanged `completionWake`.
- Plans a delivery only for `always` + a terminal task + a live parent run (`hasLiveRun`). Comment: finalization already offered for ended parent runs.
- **Events:** `subagent.updated`; then, from the plan, `run.updated` (parent run) and `message.updated`. Returns the parent run id.
- Comment: holds the parent dispatch lock shared with finalization to serialize full-row writes.

**`dispatchCreatedThreadRecord` (12856):** rejects unless the parent node is the root of the parent run, both threads are in the same project, and `targetRunId` (if set) belongs to the target. Emits a `thread_created` turn item, id `derive.createdThreadTurnItem({ commandId })`.

**`dispatchSecretRequestRecord` (12960):**
- Reads `getRunCardRecords(threadId, runId, nodeId, "secret_request")`.
- Rejects a missing run; a new card not on the current root; an existing item that is not a `secret_request` or belongs to another run.
- `unchanged = existing && (existing.secretStatus !== "pending" || command.secretStatus === "pending")`; then the existing item is re-emitted as is.
- Status `waiting` / `completed` (`saved`) / `cancelled`. An update keeps the provider thread, provider turn, ordinal and `startedAt`.
- A change to `saved` on a snoozed thread emits `thread.unsnoozed`.

**`dispatchFeedbackRequestRecord` (13080):** title "Feedback for the T3 team"; a decided card, or a `pending` update to an existing card, is a silent return; a missing run is a rejection; a new card must be on the root; `sent` gives `completed`, otherwise `cancelled`; carries `preview` and an optional `conversationTrace`.

**`dispatchHandoffRequestRecord` (13172):** like feedback, title "Move this thread"; an answered card plus a `declined` command is a rejection ("already answered"), any other late update a silent return; `accepted` gives `completed`; carries `environmentId`, `label`, `projectId`, `continuationPrompt`, `acceptedEnvironmentId`, `acceptedLabel`.

## 3. State machines

**Run status:**
- Creation: `queued` (queue path), `starting` (start), `preparing` (`defer_start`).
- A steering restart sets `running` back to `starting` with the same run id.
- Statuses referenced: `running`, `waiting`, `completed`, `failed`, `interrupted`, `cancelled`, `rolled_back`.
- Two predicates: `isActiveRun` (CommandPolicy.ts:156) includes `waiting`; `isLiveRun` (1048) excludes it. Comment there: waiting runs only drain post-terminal output.

**Queue fields on a run:** `queueHeld`, `explicitQueue`, `queuePosition` (null when started; falls back to `ordinal`), `steerWhenReadyRunId`.

**Run attempt:** `pending` at creation (reason `initial` or `steering_restart`); `superseded` on restart.

**Root node:** `pending` at creation; `interrupted` on restart.

**Provider turn:** this range reads `running`, `completed` and `pending` only.

**Steers:**
1. An active steer sends `provider-turn.steer` carrying `steerFollowUpAfterRunOrdinal`.
2. If the turn declines it, the steer comes back as `message.dispatch` with `steerFollowUpOfRunId`, and it must be `queue_after_active` (8582).
3. It is queued at the computed slot (~9669–9689); the existing turn item flips to `queued_turn`.

A parked steer (`steerWhenReadyRunId`) is a queued run aimed at a run that has no running turn yet. Turn-item `inputIntent` values: `turn_start`, `steer`, `promoted_queued_to_steer`, `queued_turn`.

**Runtime requests:** only `status === "pending"` is read; it blocks manual and usage-limit continuations.

**Cards (secret, feedback, handoff):** `pending` (item status `waiting`) moves to `saved` / `sent` / `accepted` (item `completed`), or to `cancelled` / `declined` (item `cancelled`). They never reopen.

**Context transfer:** `pending` → `resolved_portable` → `consumed`; or `superseded`. `provider_handoff` and `subagent_spawn` transfers are created already `consumed`.

**Subagent task:** `pending`, `idle` or `running`, then terminal. `remoteChild.stoppedThere` (`false` = stop owed; `true` = stopped there) and `stopCount` (incremented each time a stop is owed).

## 4. Entanglement with optional features

| Feature | Lines | Can a core-only port omit it? |
|---|---|---|
| Delegation in the steer path | 7107 and 7186 (`notificationTasks` reads `projection.subagents`), 7219 (`steerCarriesSelection` keyed on `delegatedCompletion`/`notification`), 7658 (`acceptDelegatedCompletionDelivery` in restart) | Yes, when those fields are absent. |
| Delegation in `dispatchMessage` | 8028 `continuedTaskId`, 8306–8345, 8415–8420, 8558–8562, 8585 (`dispatchProviderThread` prefers the delegated parent's provider thread), 7987 (idle-compaction busy check), `recordSubagentFollowup` at 17508 | Yes; each is guarded by optional command fields. |
| Forks and merge-back | 8623 and 8680 (queue path rejects pending merge-back), 9039–9094, most of 9553–10593 | Yes. **But** a provider-instance switch also goes through the complex path (condition at 9160–9163). |
| Linked environments | `refuseMovedThread` in the core `message.dispatch` case (18990); handoff update and remote handlers | Yes; treat `handoff` as absent. |
| Scheduled tasks | 7243, 8063, 8636, 8660, 9040, 9144 | Yes; read them as "absent". |
| Guest sharing | Only at the call site (18991–19002) | Yes. |
| Goals, notifications, background results | 8146–8156, 8260–8289, 8290–8305, 8401–8451 | Notifications are server or provider wakes; can be omitted for plain chat. |
| Usage limits | 7900–7942 | Core-adjacent; decide whether it is in scope. |
| Source plans, output schema | 8466–8514, 8234–8256 | Separable. |
| Worktree setup | 8590–8616, 8655, 8829 | Needed only if worktrees are in scope. |
| Legacy (v1) import | 9099–9103, 9191, 9952 | Needed only if v1 imports are in scope. |

**The real coupling: model and mode changes.** "Model and mode changes" in core scope pulls in two pieces of machinery:
- In the steer restart (~8074–8240): `providerSwitchService`, `contextHandoffService.prepareProviderHandoff`, and `provider_handoff` transfers.
- In the start path: provider-switch summaries and session detach (10025–10079, ~10769–11394).

If the core supports switching provider instance, it needs the complex start path minus forks. If it only switches models within one instance, it still needs `planSelectionTransition`, whose outcomes include `apply_on_next_turn`, `create_with_handoff`, `restart_session` and `reject`.

## 5. Invariants and traps

**Ids and string conventions:**
- Effect ids are deterministic: `effect:${commandId}:provider-turn.start:${runId}`, `effect:${commandId}:provider-turn.steer:${providerTurnId}`, `effect:${commandId}:provider-turn.restart:${providerTurnId}`, `effect:${commandId}:provider-session.detach:${sessionId}`.
- The delegated child send reuses the parent command's `commandId`; effect ids stay unique only because they end in the run id.
- Provider threads created before a native id exists use `nativeThreadId` `pending:${runId}` or `pending:${runId}:attempt:${n}`.
- Signal turn items use `context-handoff:${handoffId}` and `workspace-preparation:${runId}`.
- Model selections are deduplicated by the key `${instanceId}\0${model}`.
- Turn-item ordinals are inconsistent across paths:
  - complex start: `ordinal*100`, handoff item `ordinal*100-1` (11153, 11213);
  - simple start: `nextTurnItemOrdinal` (10282);
  - restart: handoff item at `steeringOrdinal`, message at `+1`.

**Run and queue rules:**
- A restart keeps the run id and swaps `userMessageId`, attempt and root. Cards and secrets must tolerate an old root (12981, 13119, 13213).
- `stopReachedRun` reads committed interrupt requests; the run keeps showing `running` until the provider stops. It is checked at about ten places. Missing any of them lets a steer reach an agent that will never read it.
- Ordering rules: the agent auto-send barrier (8999); held-queue release only from web or mobile user sends; provider wakes skip the hold unless Stop was reached (~9646).
- "Too late to steer" falls back to a new turn instead of an error (8164 comment).
- Model selection for queued runs follows the queue tail (~9502). Notifications and delegated completions steer with the target run's selection, not the picker's (9406).

**Projection handling:**
- `applyToProjection` folds just-emitted events into the local projection (8824, 8860, 8886, 8946). A port must see its own pending writes in the same way.
- `getProjectionWithPendingEvents` takes `keepRunIds`/`keepMessageId` and the `omitOlderCompletedRuns` optimisation. A provider switch forces a full reload (8625).

**I/O inside decisions** (contrary to "decisions are pure"):
- Live session registry: `providerSessions.get` at 7043 and 8439.
- Adapter `getCapabilities` and `planSelectionTransition`.
- `providerSwitchService.plan`.
- `checkpointService.prepareRootRunScope`, which runs during the decision, with a `process.cwd()` fallback (9628, ~10175, 11034).
- `worktreeSetupTracker.workspaceIsHeld`.
- `sessionHasBackgroundWork`.
- The `DispatchModeLimit` context service.
- Extra store reads: `getMessagesById`, `getMessageCount`, `getThreadRecords`, `getPlan`, `hasRunInterruptRequest`, `getThreadShell`.

**Other checks:**
- The no-op pattern (emit an unchanged `thread.metadata-updated`) exists so retried automatic deliveries get an accepted receipt and stop retrying.
- `lastVisitedAt` is set 1ms in the past on purpose, so a completion in the same millisecond still shows as unread.
- The remote and wake-policy handlers depend on the parent thread's dispatch lock (comments at 11448 and 11753). `mayStartSubagentFollowup`'s comment (1028–1029) says dispatch takes the parent's lock for follow-ups because intake writes the parent.
- In the restart path, events are emitted before the null-`activeAttemptId` rejection (8488). In the start path, the selection event is emitted before the `freshContext` rejection (9978–10013). Both rely on the event Ref being discarded on failure; a port that writes events eagerly would break here.

## 6. Corrections to the first pass

- **`dispatchMessage` is more than one command's handler.** It spans 8550–11573 (about 3,000 lines). It is also called for `thread.create`'s initial message (18655), `thread.metadata.update` continuations (18964), answers (~13941), and delegated child spawns (11808). `dispatchSteerIntoRun` is shared with promote-to-steer (14377).
- **Delegation is spread thinly through core paths**, not just concentrated in its own handlers. In core scope you can mostly treat it as "field absent", except the coupling through the `subagents` projection in `notificationTasks`.
- **Model changes are not isolated from handoff machinery.** Restart and provider switch need `ContextHandoffService`, `ProviderSwitchService` and context transfers.
- **"Restart" in core scope means two things:** a new attempt on the same run (`provider-turn.restart`), or queue + stop on providers that cannot interrupt-restart (9212). The second goes through `stopRunForQueuedCommand`, which is outside this range.
- **Not every refusal is an error.** Several stale or invalid automatic sends are accepted as no-ops.
- **One more I/O point** beyond the known list: checkpoint-scope preparation runs during the decision, with a `process.cwd()` fallback.
- **Effect kinds emitted in this range:** `provider-turn.start`, `provider-turn.steer`, `provider-turn.restart`, `provider-session.detach`, and the thread title generation effect (`pendingThreadTitleGenerationEffect`).

## Coverage statement

Read in full, line by line: apps/server/src/orchestration-v2/Orchestrator.ts lines ~7675–13267.

Read only as far as needed to understand calls:
- Orchestrator.ts: 1022–1067, 1248–1299, 1807–1845, 7164–7236, 7589–7674, ~15667–15699, 16888–16910 plus the return statements of `stopRunForQueuedCommand`, 17262–17275, 17455–17512, and the `cancelUnsettledEffects` references.
- apps/server/src/orchestration-v2/CommandPolicy.ts: ~68–310.
- apps/server/src/orchestration-v2/ThreadManagementService.ts: 647–657.

Not read: the bodies of `stopRunForQueuedCommand`, `acceptDelegatedCompletionDelivery`, `planDelegatedCompletionDelivery`, `delegatedCompletionPlanEvents`, `notificationTasks`, `isStaleQuestionWake`, the `ContextHandoffService`, `ProviderSwitchService` and `CheckpointService` methods, `commandPolicy.decideSteeringExecution`/`decideForkExecution`/`ensure*`, and the `idAllocator` derivation formats. Behaviour attributed to them above comes from call sites and comments only.
