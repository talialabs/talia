> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 31/59 (52%) of cited lines unchanged, 30% churn in cited files ([drift table](drift.md)). Not yet corrected.

# Orchestration pipeline: commands, events, projections, outbox
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07
- Scope: `apps/server/src/orchestration-v2/` core (excluding `Adapters/`, `testkit/`): Orchestrator.ts 1–1793 (declaration map), 1794–2213 and 17224–19151 (full), the rest mapped and sampled; EventSink.ts, EffectOutbox.ts, EffectWorker.ts, ProviderCommitBatch.ts, ProviderEventIngestor.ts, ThreadCommandExecutor.ts, EventStore.ts, CommandReceiptStore.ts, assistantStreaming.ts (full); ProjectionStore.ts 1088–1397, 2775–3761; RunExecutionService.ts 1180–2139; ProviderRuntimeRecoveryService.ts 176–505, 1100–1269; ProviderTurnStartService.ts 674–873; runtimeLayer.ts 360–488; LiveStreamBudget.ts 39–208; ThreadLiveEventCoalescer.ts 1–80; plus `packages/shared/src/KeyedLock.ts` (full), `apps/server/src/serverRuntimeStartup.ts` 75–125 and 432–581, `apps/server/src/ws.ts` 2662–2702, `apps/server/src/orchestration-v2/ThreadMessageIntake.ts` 131–176, `packages/provider-core/src/server/IdAllocator.ts` 255–352, and `packages/contracts/src/orchestrationV2.ts` (event union 2340–2516, projection 2518–2544, shell 2554–2958, commands 3642–4505, WS methods 4509–4660, effect-adjacent types).
- Pass: first pass (parts of Orchestrator.ts were later read line by line; see notes 02–04)

All paths below are relative to the upstream repo root. Unless a path is given, `file:line` refers to `apps/server/src/orchestration-v2/`. Claims marked **(inferred)** were not verified by reading the code.

## Coverage statement

- **Read fully:** EventSink.ts (1,388 lines), EffectOutbox.ts (873), EffectWorker.ts (1,176), ProviderCommitBatch.ts (524), ProviderEventIngestor.ts (939), ThreadCommandExecutor.ts, EventStore.ts (156), CommandReceiptStore.ts (202, non-import parts), assistantStreaming.ts (163), `packages/shared/src/KeyedLock.ts`.
- **Read partially:**
  - Orchestrator.ts (19,151 lines): 1794–2213 and 17224–19151 in full; the rest mapped by top-level and inner declarations and sampled (2690–2720, 3600–3645, case labels of 4713–6348).
  - ProjectionStore.ts (12,290): 1088–1397 (fold helpers, `applyToProjection`), 2775–3761 (SQL `apply`); declarations mapped elsewhere.
  - RunExecutionService.ts (2,444): 1180–2139 plus declaration map.
  - ProviderRuntimeRecoveryService.ts (1,269): 176–505 and 1100–1269 plus comment map.
  - ProviderTurnStartService.ts (3,077): 674–873 plus declaration map.
  - runtimeLayer.ts (488): 360–488 plus layer-provide map.
  - LiveStreamBudget.ts (387): 39–208 plus comment map.
  - ThreadLiveEventCoalescer.ts (259): 1–80.
  - ShellStream.ts (1,220), ThreadStream.ts (618), CommandPolicy.ts (471): declaration and comment maps only.
  - `apps/server/src/serverRuntimeStartup.ts`: 75–125, 432–581. `apps/server/src/ws.ts`: 2662–2702. ThreadMessageIntake.ts: 131–176.
  - `packages/contracts/src/orchestrationV2.ts` (5,431): event union, projection, shell, shell stream items, command unions, WS methods.
  - `packages/provider-core/src/server/IdAllocator.ts`: 255–352.
- **Not read at all:** ProviderSessionManager.ts (4,229; public API names only), ThreadManagementService.ts (2,196; API map and the `dispatch` line only), ThreadLaunchService.ts, ThreadSettlementService.ts (imports only), ShellChangeLog.ts, `packages/contracts/src/orchestrationV2ShellWire.ts`, `packages/contracts/src/orchestrationV2IdTable.ts`, `apps/server/src/persistence/OrchestrationEventStore.ts`, ProjectionMaintenance.ts, CheckpointService.ts (only `prepareRootRunScope` signature at 170–177, 1245–1255).

Background docs read: `docs/internals/00_glossary.md`, `01_architecture.md`, `02_effect-services.md`.

## Summary

- **Pipeline.** WS `dispatchCommand` → startup command gate → `ThreadMessageIntake.dispatchCommand` → `ThreadManagementService.dispatch` → `OrchestratorV2.dispatch` (`dispatchWithReceipt`, Orchestrator.ts:18163). That takes per-thread locks, checks the receipt and runs `dispatchOnce` (17234), a big `switch` that reads projections from SQLite (and sometimes probes live sessions, the filesystem or adapters) and collects events into a `Ref`. `EventSink.commitCommand` (EventSink.ts:809) writes, in one SQLite transaction, the receipt, appended events, synchronous projection upserts, outbox rows and outbox cancellations. After commit it publishes to an in-memory PubSub, under a global publish lane.
- **Not everything goes through commands.** Provider events, queue promotion, run start/finalize and recovery write straight to `EventSink.write*` without a receipt, mostly through optimistic guards evaluated inside the transaction (`writeIfRunCurrent`, `writeIfProviderThreadOwner`, `writeIf*Unchanged`). Direct-write call sites (grep count of `eventSink.write*` / `writeSystemEvents(`, non-test): Orchestrator.ts 14, ProviderTurnStartService.ts 10, RunExecutionService.ts 7, ProviderSessionManager.ts 7, ProviderEventIngestor.ts 2, CheckpointRollbackService.ts 1, ProviderRuntimeRecoveryService.ts 1, ThreadLaunchService.ts 1.
- **Projections** are per-entity SQLite tables (upsert by id, `payload_json` plus indexed columns). The event log is not a rebuild source. The fold exists twice: in-memory `applyToProjection` (ProjectionStore.ts:1194) and SQL `apply` (ProjectionStore.ts:2780). Their "keep recorded fields" rules are duplicated by hand.
- **Outbox:** 18 effect kinds, one FIFO lane per thread enforced in SQL (a pending or running effect blocks later effects on its thread; title generation runs on its own lane). 4 worker fibers, exponential retry up to 5 attempts. On restart the 7 process-bound kinds are cancelled ("retired") and running rows of the 11 replay-safe kinds are requeued.
- **Orchestrator.ts is one closure.** `makeOrchestrator` spans 1794–19125 with roughly 120 inner handlers and helpers. The largest are `dispatchMessage` (~2.8k lines) and `dispatchThreadMutation` (~1.6k). Delegation/subagent/completion-delivery logic is roughly 20–25% of the file (estimate from line ranges; inside-handler share inferred). The file also hosts event-stream reactors.

## How it works: the pipeline

### 1. Transport and gate

- `apps/server/src/ws.ts:2662`: handler for `ORCHESTRATION_V2_WS_METHODS.dispatchCommand` annotates the span, then `startup.enqueueCommand(...)`. `prepared-run.retry` goes to `threadLaunch.retryPreparation(command)`; everything else to `ThreadMessageIntake.dispatchCommand(ThreadManagementService.withCreationProvenance(command, { createdBy: "user", creationSource: command.creationSource ?? "web" }), { managesProviders })`. Result is mapped to `{ sequence }`; analytics are skipped when `result.replayed`.
- `apps/server/src/serverRuntimeStartup.ts:103` `makeCommandGate`: an unbounded `Queue` of commands plus a `commandReadinessState` Ref (`"pending" | "ready" | ServerRuntimeStartupError`). Ready → run directly; failed → return the error; pending → enqueue with a Deferred.
- ThreadMessageIntake.ts:131 `dispatchCommand`: attaches guest attachments for `message.dispatch`, handles sign-out text for `queued-run.edit` from senders without provider-manage scope, claims per-question attachments for `runtime-request.respond` (`AttachmentClaims.claimPendingAttachments`), then calls `ThreadManagementService`.
- ThreadManagementService.ts:841 `dispatch`: `ensureCommandTranscripts(command)` (708, not read), then `assertDispatchTargetEnabled(command)` (786), then `orchestrator.dispatch(command)`. `assertDispatchTargetEnabled` finds the provider instance a command would use and refuses one that is off for the thread's project, through `assertProviderInstanceEnabled` (647): no check when the command id already has a receipt; otherwise `resolveProjectProviderInstanceEnabled` (`packages/contracts/src/settings.ts:2101`) on the current settings, and `ThreadManagementProviderInstanceDisabledError` ("Provider instance "X" is disabled for project P.") when it is off. The commands and where the instance comes from: `message.dispatch`, its `modelSelection` or else the thread's; `thread.metadata.update` with a `continuation`, the thread's; `delegated_task.request`, its `modelSelection`, with the parent thread's project; `prepared-run.release`, the run's `providerInstanceId` (no run, no check). The thread is read before the receipt is looked up. `prepared-run.retry` never gets here (transport, above); `ThreadLaunchService.ts:1522` makes the same check on its own path. (Added while building talia's dispatch; lines 647-666 and 786-845 read.)

### 2. Lock selection: `dispatchWithReceipt` (Orchestrator.ts:18163–18246)

- Before locks: for `thread.fork`/`thread.merge_back` with `sourcePoint.type === "latest_stable"`, `awaitLatestRunCapture(sourceThreadId)`; for `message.dispatch` with `start_immediately`/`queue_after_active`, `awaitLaunchWorktree(threadId)`.
- Always `threadDispatch.withLock(commandThreadId(command), dispatchWithReceiptEffect(command))`.
- Extra locks:
  - `thread.create` with `importedNativeThread`: outer `nativeImportLocks.withLock(nativeImportProviderThreadId(...))` (the shared provider id cannot be serialised by app-thread locks).
  - `thread.fork` with distinct source/target: the source thread's lock, unless source missing, target exists, or side-chat fork from a side chat (would invert lock order; dispatch rejects those).
  - `thread.delete`/`archive`/`unarchive`: lock the thread, compute `liveDeletionCascadeIds` (2126) or `liveSideChatIds` (2098), then nest cascade locks with `reduceRight` so ancestors lock first; delete additionally wraps everything in `threadDispatch.withDeletionLock` (global `Semaphore(1)`, ThreadCommandExecutor.ts; "take it before any thread lock").
  - `message.dispatch` (or `thread.metadata.update` carrying a continuation): outer `messageIntake.withLock(threadId)` taken before the lineage read so order is kept; plus `withSubagentParentLock` (18154) when `mayStartSubagentFollowup`.
  - `runtime-request.respond`: `withSubagentParentLock`.
- `dispatchWithReceiptEffect` (18141): for `thread.stop`, makes the dispatch `Effect.uninterruptible` and, unless replayed, calls `worktreeSetupTracker.stopWorkspaceRetries(threadId)` before releasing the lock.
- KeyedLock (`packages/shared/src/KeyedLock.ts`): map of key → `{ semaphore(1), users }` in a Ref; `withLock` = `acquireUseRelease`; entry deleted when users reach 0. Comment: "Not reentrant: taking a key while already holding it deadlocks." `makeRunner` forks each effect into a FiberSet with `startImmediately: true` so it queues on the key's FIFO semaphore before `run` returns.

### 3. Receipt and pre-work: `dispatchCommandWithReceipt` (Orchestrator.ts:17847–18138)

1. `commandReceipts.getByCommandId`; if present → `replayCommandReceipt` (17795):
   - `status === "rejected"` → `OrchestratorCommandPreviouslyRejectedError`.
   - `receipt.threadId !== commandThreadId(command)` → `OrchestratorCommandIdConflictError`.
   - Otherwise collect `eventSink.readByCommandId` and return `{ sequence: receipt.resultSequence, storedEvents, replayed: true }`. For `queue.resume`/`queued-run.start` it also re-runs `startNextQueuedRun(..., { userStarted: true })`.
2. Recheck `DispatchModeLimit` against `projectionStore.getThreadShell` (`refuseAboveDispatchModeLimit`).
3. For `message.dispatch` without `restartContinuationOfRunId`/`steerFollowUpOfRunId` and mode `start_immediately`/`queue_after_active`/`defer_start`: `requeueUnreadSteers(threadId)` then `startNextQueuedRun(threadId, { latestRunEnded: true })` so the send waits behind the queue.
4. `dispatchOnce(command, cascadeIds, pendingRestartStop)`, tapped with `refuseAboveRuntimeModeCeiling(command, planned.events)`, then `filterOrFail(events.length > 0 || whitelist)`. Whitelisted no-event types (17906–17923): pending restart stop, unobserved acknowledgement, `thread.background-work.settle`, `thread.visit`, `thread.pull-request-watch.checks-reopen`, `thread.interrupt.unresponsive`, `thread.stop`, `run.interrupt` with `allowAlreadySettled`, `subagent.stop`, `thread.guest-share.close`, `thread.delete` with `onlyIfUnused`. Otherwise error "Command produced no domain events."
5. On failure (17931–17987): `OrchestratorThreadAboveModeLimitError` and `OrchestratorRuntimeModeAboveCeilingError` are re-raised **without** a stored rejection ("a recorded rejection would block the retry"); a ceiling cause nested inside other errors is unwrapped (`runtimePolicyCeilingCause`, 369). Everything else → `eventSink.commitRejectedCommand` with `userFacingDispatchErrorMessage(cause) ?? cause.message`. For `queued-run.edit` a rejection is surfaced as `OrchestratorCommandRejectedError`.
6. Empty plan (no events, no effects, no cancelled task) (17990–18032): insert an accepted receipt with `resultSequence = latestSequence({threadId})` ("A settle that ended nothing still records its receipt: a replayed Stop effect then finds it"); if not inserted, replay the existing receipt.
7. Otherwise `eventSink.commitCommand({ commandId, threadId, commandType, acceptedAt: lastEvent.occurredAt ?? now, events (+ cancelledTask subagent.updated), effects, cancelUnsettledEffects?, updateDelegatedCompletionOnlyRunId? })`.
8. After commit: rejected receipt → `PreviouslyRejected`; receipt for another thread → `CommandIdConflict` ("A concurrent command with this id for another thread can commit first").
9. Post-commit follow-ups, still under the locks (18089–18131):
   - `queue.resume`, `queued-run.start`, or `thread.runtime-mode.set` when a managed ceiling exists → `startNextQueuedRun`.
   - `notification.delivery.accept`, or message/promote-to-steer whose stored events contain a `subagent.updated` with `completionDelivery.state === "claimed"` → `offerDelegatedCompletionDeliveries(threadId)`.
   - `delegated_task.wake-policy`, `delegated_task.remote.complete`, unobserved acknowledgement → `offerDelegatedCompletionDeliveries(parentThreadId)`.
   - steer follow-up messages, and `thread.handoff.update` with `expected === "pending"` and a null/failed handoff → `startNextQueuedRun(..., { latestRunEnded: true })`.
10. Returns `{ sequence, storedEvents, replayed? }` (`withCommandMetrics` wrapper).

### 4. Decide: `dispatchOnce` (Orchestrator.ts:17234–17793)

- Creates `events` and `effects` Refs; handlers append through `emit(events, command)` (1950), which calls `makeEvent` (1932) → `idAllocator.allocate.event({ threadId, commandId })`.
- Returns `{ events, effects, cancelUnsettledEffects?, updateDelegatedCompletionOnlyRunId? }`.
- Routing (selected):
  - `thread.create` → `dispatchThreadCreate` (4346) then, if `initialMessage`, `dispatchMessage` in the same commit ("A later command for the first message would leave the new thread committed with no run", 914).
  - `thread.auto-settle` → rechecks `settledOverride` and `updatedAt > snapshotAt`, refuses while a queued run may still start within `QUEUED_TURN_START_GRACE_MS` (2 minutes, 857), then `dispatchThreadMutation` as `thread.settle`.
  - `thread.delete` → `planThreadDeletion` for the thread and each cascade id (`${commandId}:cascade:${threadId}`), with `cancelUnsettledEffects: ["provider-runtime.continue", "thread-title.generate", "provider-turn.start", "provider-turn.restart"]`, reason "Thread deleted."; `onlyIfUnused` returns no events if runs or messages exist.
  - `thread.archive`/`unarchive` → mutation plus side-chat cascades (`${commandId}:side-chat:${threadId}`); archive skips side chats with running delegated tasks.
  - ~23 thread metadata types → `dispatchThreadMutation` (4713).
  - `message.dispatch` → `refuseNativeSubagentMessage`, `refuseMovedThread`, optional guest-send, `dispatchMessage` (7797), `recordSubagentFollowup`.
  - `run.interrupt` → `dispatchRunInterrupt` (15130) or `markStoppedRun` for a pending restart stop; with `holdQueue`, best-effort `cancelIdleOrphans` on a copied Ref (dropped on failure) and a `delegated-tasks.stop` effect.
  - `queued-run.start`/`queue.resume` are handled inline (17582–17701): refuse inactive threads, usage-limit holds, disabled instances, pending worktree setup; emit `run.updated` with `queueHeld: false` for each queued run, or a `thread.metadata-updated` no-op event if none.
  - Others route to named handlers (see the structural map below). `default` → `dispatchUnsupported`.
- Reads go through `readCommandProjection` (1989): a filtered `getThreadRecords` for runs, attempts, nodes, subagents, providerSessions, providerThreads, providerTurns, runtimeRequests, messages, turnItems, checkpointScopes, contextTransfers with `turnItemTypes: ["user_message","error"]`, `messageRoles: ["user"]`, `omitSettledLeafNodes`, `omitSettledSubagents`, `omitSettledSubagentRecords`, `contextTransferStatuses: ["pending"]`; checkpoints, plans, contextHandoffs, visibleTurnItems are returned empty. Then `holdRunAwaitingCapture` (2039) rewrites the latest started run to `status: "waiting", completedAt: null` while its turn-end capture is unsettled.
- `getProjectionWithPendingEvents` (2145) folds the command's own pending events with `applyToProjection`, starting from `emptyProjection` if the command created the thread.
- `writeSystemEvents` (2191) writes events through `eventSink.writeWithEffects` with ids from `makeSystemEvent` (no command id, no receipt). Used by queue machinery (e.g. 2746, 2759, 2843, 3055, 3462).

### 5. Commit: `EventSink` (EventSink.ts)

- `commitThenPublish` (1118): outside a provider batch and outside an existing transaction, waits at `coordinator.barrier(…, threadIds)` for queued provider snapshots of the touched threads, then `commitThenPublishNow`. Inside a provider batch it runs the transaction inline and pushes the publish step onto `batch.publish`. `projectedThreadIds` (86) adds `payload.appThreadId` for `provider-thread.updated`.
- `commitCommandEffect` (809), inside the transaction:
  1. `commandReceipts.insertIfAbsent({ resultSequence: 0, status: "accepted" })`; if it exists, return the existing result with `committed: false`.
  2. For `thread.fork`: if a `thread.created` has `forkedFrom.type === "run"` and the source is missing or deleted, upsert a rejected receipt "Cannot fork a missing or deleted thread." (planning does not lock the source).
  3. `normalizeEvents` (411): `turn-item.updated` → `turnItemPositions.normalize(payload, runOrdinal, moveToEnd)`; `provider-turn.updated` from `claudeAgent` → `projectionStore.carryProviderTurnContextUsage`; sequential.
  4. `eventStore.append({ commandId, events })` assigns sequences.
  5. If no stored events but effects exist, the receipt sequence is `latestSequence({threadId})` ("A Stop that changes nothing can still queue the stop of its delegated tasks"); no events and no effects is a defect.
  6. `applyStoredEvents` (466): `projectionStore.apply` per event, `concurrency: 1`; records `orchestration_v2_projection_metadata` (`projection_name 'thread-projections'`, `schema_version` = `ORCHESTRATION_V2_PROJECTION_SCHEMA_VERSION` = 2, `last_sequence`), deferred to batch end inside a provider batch; prepares run outcomes.
  7. `effectOutbox.enqueue(effects)`.
  8. `commandReceipts.upsert({ resultSequence: lastSequence })`.
  9. `effectOutbox.cancelUnsettled({ threadId, effectTypes, reason })`.
- After commit: `signalCancellations`, `notifyAvailable(effects.length)`, `publishStoredEvents`.
- `writeEffect` (504): same without a receipt; supports `onlyIf`, `unlessNativeThreadOwned` (SQL check on `json_extract(payload_json,'$.nativeThreadRef.nativeId')` in `orchestration_v2_projection_provider_threads`), `updateDelegatedCompletionOnly` (rebuilds each `run.updated` from the stored row with only `delegatedCompletion` replaced), `guardPendingUserInputCancellations` (`guardUserInputCancellations`, 367: drops cancellation events for user-input requests that are no longer pending in the same provider turn, or that answer by message), `moveTurnItemToEnd`.
- Conditional writers:
  - `writeIfRunCurrent` (566): requires `orchestration_v2_projection_runs.status === expectedStatus` and `$.activeAttemptId === activeAttemptId`; optional `unlessInterruptRequested { requestId, resultId }` refuses while the request turn item exists without its result item.
  - `writeIfProviderThreadOwner` (645): requires the run's `activeAttemptId` and the provider thread's `last_run_ordinal === expectedLastRunOrdinal`.
  - `writeIfProviderThreadUnchanged` / `writeIfTurnItemUnchanged` / `writeIfSubagentUnchanged` (733–791): compare stored `payload_json` to the encoded expected row (`writeIfStoredPayloadMatches`, 706).
- `commitRejectedCommandEffect` (920): own transaction, `insertIfAbsent` rejected receipt with `resultSequence = latestSequence({threadId})`.
- Project commands: `commitProjectCommand` (991) and `commitRejectedProjectCommand` (1009) use the same receipt table with `aggregateKind: "project"`; when `beforeCommit` is given, a global `beforeCommitLane` `Semaphore(1)` serialises it ("Project locks don't serialize one command id sent for two projects"). A command id used by a thread command is refused for a project command.

### 6. Publish (EventSink.ts:325–363)

- `publishLane = Semaphore(1)`. `commitThenPublishNow` takes the lane inside the transaction just before commit (uninterruptibly), and releases it after publish. Whole step under `uninterruptibleMask`. Comments: "Serialize commit and publish; reordered publication makes clients drop earlier sequences." and "Once it commits, every subscriber must hear about it before this writer can exit. Otherwise a failed child run can leave its parent's task running."
- `publishStoredEvents`: `runOutcomes.record(outcomes)` (recorded before publication "so an interrupted publish cannot lose a committed outcome"), then `eventStore.publishCommitted(events)`, then `PubSub.publishAll` to the global unbounded `liveEvents` and to each per-type PubSub in `liveEventsByType` (created lazily on first typed subscription).

### 7. Subscribers: `EventSink.stream` (EventSink.ts:1065)

- Options: `threadId`, `afterSequence`, `eventType`, `throughSequence` (finite replay only), `bounded`.
- Unbounded (internal workers; "internal workers must not drop their subscription under load"): subscribe to the PubSub, read `highWater = latestSequence()`, emit `catchUp(afterSequence → highWater)` in pages of 256 (1030), then the live tail filtered by `sequence > max(highWater, afterSequence)`.
- Bounded (RPC): `replayAndBufferProjectedLiveEvents` (LiveStreamBudget.ts:333), which subscribes and starts draining before reading the high-water mark, and maps through `projectStoredEventForWire`.
- `makeLiveStreamBudget` (LiveStreamBudget.ts:39): `LIVE_STREAM_MAX_ITEMS = 1_000`, `LIVE_STREAM_MAX_SERIALIZED_BYTES = 8 MiB` per subscriber; delivered items stay charged until the next pull (RPC ACK); overflow fails with `LiveStreamBufferError("The live event buffer is full. Resume from the last received sequence.")`. Serialized sizes are cached in a `WeakMap` per shared event object.
- `bufferLatestLiveStream` (LiveStreamBudget.ts:244) coalesces queued full states (used by the shell stream).

### 8. In-process reactors (Orchestrator.ts:18443–18596)

- `terminalEventsAfterSequence = eventSink.latestSequence()` at construction; all reactors start there ("Projections already contain historical terminals").
- `threadReactions = KeyedLock.makeRunner<ThreadId>()`: one thread's reactions run in event order; a busy thread does not delay others.
- `run.updated` stream (18476): filters out commands whose id starts with `command:runtime-reconcile:` (except held queued delegated runs), keeps delegated runs in queued/starting/waiting and all completed/interrupted/failed/cancelled/rolled_back → `handleRunUpdate` (18359):
  - If terminal but awaiting capture → `reactAfterFailedCapture` (18450): `FiberMap` keyed by run id (`onlyIfMissing`) awaits `effectOutbox.awaitSettled("effect:checkpoint.capture:${runId}")` and re-runs the handler only if the capture failed.
  - Else: failed restart continuation → `retryContinuationStart`; `finalizeDelegatedCompletionDelivery`; under the thread lock: `releaseUnattendedHolds` (completed), `requeueUnreadSteers`, `startNextQueuedRun({ endedRunId, failedRunId? })` (after a capture failure only if still the latest started run).
  - Always `updateDelegatedParentTask` (18328): sync to the parent under the parent's lock, never nested with the child's lock; on failure retries in a `FiberSet` with `parentTaskSyncRetry` (exponential from 1 s, 1087) after a 1 s delay.
- `provider-turn.updated` with status `running` (18503): under the thread lock, dispatch `queued-message.promote-to-steer` for queued runs whose `steerWhenReadyRunId` matches, command id `command:deferred-steer:${queued.id}:${run.id}:${turn.runAttemptId}`.
- `provider-thread.updated` merged with `subagent.updated` (18583): `settlesChildWork` (in-memory `holdingTaskIdsByProviderThread` map) → `updateDelegatedParentTask`.

## Structural map of Orchestrator.ts

| Lines | Content |
|---|---|
| 1–242 | imports |
| 243–434 | error classes (`OrchestratorDispatchError`, `ThreadAlreadyExists`, `CommandRejected`, `Projection`, `DomainEventStream`, `ProviderAdapter`, `SubagentThreadReadOnly`, `ThreadMoved`, `ThreadAboveModeLimit`, `ProviderSelectionBusy`, `RuntimeModeAboveCeiling`, `CommandPreviouslyRejected`, `CommandIdConflict`), `OrchestratorV2Error` union |
| 436–635 | `DispatchCommand`, `OrchestratorV2DispatchResult`, `OrchestratorV2Shape`, service tag |
| 636–1793 | pure helpers: `nextRunOrdinal` (ordinals can skip), `commandThreadId` (703), `threadCreateInitialMessage` (916), `mayStartSubagentFollowup` (938), `isLiveRun` (956), PR watch helpers (964–1349), `queuedRunCancellationEvents` (1353), delegated child controls (1438–1493), provider thread/turn lookup, context transfer helpers (1521–1620), `conversationProviderThread` (1622), `sessionsReleasedByFreshContext` (1701), `FRESH_CONTEXT_DETACH_REASON` |
| 1794–2213 | construction: service dependencies, `messageIntake`/`nativeImportLocks` KeyedLocks, managed runtime-mode ceiling (read once), goal command checks, `mapDispatchError`, `providerSessionIdFor`, `makeEvent`/`emit`, `sessionHasBackgroundWork` (1962), `readCommandProjection`, `holdRunAwaitingCapture`, `getProjectionWithPendingEvents`, `makeSystemEvent`/`writeSystemEvents` |
| 2202–2500 | delegated completion delivery helpers (`offerDelegatedCompletionDelivery` 2294, `acceptDelegatedCompletionDelivery` 2386) |
| 2483–3645 | queue machinery: `emitQueuedRunCancellation`, `failQueuedRunStart` (2498), stale question wakes (2624–2702), `startNextQueuedRunOnce` (2703–3637, ~930 lines), `startNextQueuedRun` (3637: runs twice if a wake was left unheld) |
| 3644–3978 | continuation retry, `releaseUnattendedHolds` (3700), capture awaits (3749–3804), `requeueUnreadSteers` (3805), `resumeQueuedRuns` (3946) |
| 3978–4345 | delegated completion resolution and cohort disposal |
| 4346–4712 | `dispatchThreadCreate`, `dispatchThreadVisit`, `dispatchPullRequestWatchSync`, guest share (4620–4712) |
| 4713–6348 | `dispatchThreadMutation` (~1,630 lines): guards, then two `switch`es over ~30 thread metadata command types (case labels at 5405–5994 and 6044–6092) |
| 6348–6929 | `dispatchProviderSessionDetach`, `dispatchThreadProjectAdoptFolder`, mode-limit refusals, `dispatchThreadFork` (6526), `dispatchThreadMergeBack` (6659), input limits, `dismissPendingSecretRequests` |
| 6929–7797 | `dispatchSteerIntoRun` (~870) |
| 7797–10638 | `dispatchMessage` (~2,840): largest handler |
| 10638–12520 | delegated tasks (local `dispatchDelegatedTaskRequest` 10653, remote 11298–11753), `recordSubagentFollowup`, link-origin/handoff, `dispatchCreatedThreadRecord`, card records (secret 11974, feedback 12094, handoff 12186, link 12287), `closePendingLinkRequests` |
| 12520–13709 | runtime request respond (12520–12942), delivery fail, user-input dismiss, promote-to-steer (13038), queue reorder/cancel/edit, run output submit |
| 13709–14128 | `loadProjectionForCommand`, prepared-run (workspace preparation) commands |
| 14128–15941 | stop/interrupt machinery: `endNativeSubagentTrees`, `settleBackgroundWork`, `settleInterruptedRun` (14347), `markStoppedRun`, `holdStoppedThread`, unresponsive interrupt, background-work settle, `dispatchSubagentStop`, `dispatchRunInterrupt` (15130–15612, ~480), `cancelIdleOrphans`, `stopRunForQueuedCommand`, `dispatchThreadStop` (15817) |
| 15941–16243 | checkpoint rollback and rollback fail |
| 16243–17224 | restart continuations, delegated completion planning/finalization, `finalizeAppOwnedSubagentTask` (16555), `finalizeAppOwnedSubagent` (16893), `finalizeDelegatedCompletionDelivery` (17017), notification acceptance |
| 17224–17795 | `dispatchUnsupported`, `dispatchOnce` router |
| 17795–18306 | `replayCommandReceipt`, `dispatchCommandWithReceipt`, `dispatchWithReceiptEffect`, `withSubagentParentLock`, `dispatchWithReceipt`, `interruptRunFollowingRestart` |
| 18308–18860 | reactors, `recoverDelegatedTasks` (18598), `delegatedTaskResultPending`, `recoverDelegatedTask`, `cancelDelegatedTask` (18790) |
| 18861–19125 | service object: mostly read pass-throughs to ProjectionStore; `streamStoredEvents`, `streamStoredEventsFrom` (bounded), `streamDomainEvents` (starts at latest, no replay) |
| 19127–19151 | `layer`, providing `ThreadCommandExecutor.layer` and `WorktreeSetupTracker.layer` ("Layers memoize by reference, so this is the tracker ThreadLaunchService holds workspaces in") |

The delegation-related ranges alone (2202–2500, 3978–4345, 10638–12520, 16243–17224, part of 18308–18860) total about 3,900 lines; with delegation code inside `dispatchMessage` and stop handlers the share is about 20–25% (estimate). Grep counts of collaborator calls across the closure: `providerAdapters.get` 13, `providerSessions.find` 5, `providerSessions.get` 4, `projects.get` 4, `worktreeSetupTracker.workspaceIsHeld` 3, `checkpointService.prepareRootRunScope` 2, `fileSystem.stat` 1, `continuationRequests.offer` 1. There are 448 comment lines.

## Data model

### Thread projection

`OrchestrationV2ThreadProjection` (`packages/contracts/src/orchestrationV2.ts:2518`): `thread` (AppThread); arrays `runs`, `attempts`, `nodes`, `subagents`, `providerSessions`, `providerThreads`, `providerTurns`, `runtimeRequests`, `messages`, `plans`, `turnItems`, `checkpointScopes`, `checkpoints`, `contextHandoffs`, `contextTransfers`; `visibleTurnItems` (`OrchestrationV2ProjectedTurnItem`: `position`, `visibility: "local" | "inherited" | "synthetic"`, `sourceThreadId`, `sourceItemId`, `item`); `updatedAt`.

Event envelope (`OrchestrationV2EventBase`, contracts 2348): `id`, `threadId`, optional `runId`, `nodeId`, `driver`, `providerInstanceId`, `rawEventId`, `occurredAt`. Stored event (2954): `{ sequence, commandId | null, event }`.

### Storage

One table per record type, each upsert by id with indexed columns plus `payload_json` (ProjectionStore.ts:2780–3761):

- `orchestration_v2_projection_threads` (thread_id, project_id, title, default_provider, provider_instance_id, runtime_mode, interaction_mode, active_provider_thread_id, created_at, updated_at, archived_at, deleted_at, payload_json, `fork_run_ids_json`)
- `_runs` (run_id, thread_id, ordinal, provider, provider_instance_id, provider_thread_id, status, requested_at, completed_at)
- `_run_attempts`, `_nodes`, `_subagents` (incl. `completion_delivery_state`), `_provider_sessions`, `_provider_session_bindings`, `_provider_threads` (incl. first/last_run_ordinal), `_provider_turns`, `_runtime_requests`, `_messages`, `_plans`, `_turn_items` (incl. ordinal, type, status, `inline_work_output`), `_checkpoint_scopes`, `_checkpoints`, `_context_handoffs`, `_context_transfers`
- `orchestration_v2_projection_metadata`, `pending_settle_scripts`, `orchestration_v2_effect_outbox`

### In-memory fold vs SQL apply

- `applyToProjection` (ProjectionStore.ts:1194): full-payload replace for thread events (most bump `thread.updatedAt`/`updatedAt` to `occurredAt`; `active-reordered`, `tags-updated`, `tool-overrides-updated`, `pull-request-synced`, `issue-synced` take `payload.updatedAt`; `visited`/`marked-unread` don't bump); `upsertById` for record events; `provider-session.detached` removes; `provider-thread.updated` sets `thread.activeProviderThreadId` unless a queued placeholder, and `attributePendingBackgroundTasks` (1102: tasks without `runId` keep the run they first appeared under); `provider-turn.updated` keeps prior `tokenUsage` if absent; `run.*` uses `preserveRunRecordedFields` (1134: keep `delegatedCompletion`, `restartCancelledBackgroundWork`, `explicitQueue` if absent; always keep existing `output`); `subagent.updated` uses `preserveCompletionDelivery`; `run`, `run-attempt` and `turn-item` updates recompute `visibleTurnItems` (`withLocalVisibleTurnItems`); `checkpoint.rollback-requested` is a no-op.
- SQL `apply` (2780) mirrors these, with one exception: for `provider-session.detached` it deletes only the row in `orchestration_v2_projection_provider_session_bindings` for that session and thread (3228–3235). The session row stays, and projection reads select sessions through the bindings table (for example 5192, 5200). The in-memory fold removes the session from `providerSessions` instead (1316). Other differences and additions:
  - `thread.pull-request-link-updated` and `thread.visit-recorded` are rewritten into `thread.pull-request-synced`/`thread.visited` by reading the stored thread.
  - `thread.settled` with `settledOverride === "settled"`, a worktree and `settledAt` inserts into `pending_settle_scripts` unless the stored thread already has that `settledAt`.
  - `thread.created` with `forkedFrom.type === "run"` computes `fork_run_ids_json` from source runs up to the fork run's ordinal, excluding `rolled_back`.
  - `run.*` payload uses `keepRecordedRunField` for `$.delegatedCompletion`, `$.restartCancelledBackgroundWork`, `$.explicitQueue` and `keepRecordedRunOutput`.
  - `run.background-work-cancelled` and `run.output-submitted` `json_set` only their field ("a concurrent lifecycle write is never regressed").
  - `subagent.updated` preserves `completionDelivery` and `completion_delivery_state` with COALESCE/`json_set`.
  - `provider-thread.updated` re-attributes background tasks from the stored row and rewrites the app thread row's `active_provider_thread_id`/`updatedAt`.
  - `node.updated` caches the payload in `batch.nodeReads`.
  - Every non-thread event bumps the thread's `updated_at` to `occurredAt` via `writeThreadTouches` (1073), deferred to batch end inside a provider batch; a thread-rewriting event first flushes a deferred touch for that thread.
  - Invalidates cached `timelineIndexes` for the thread.

### Shell (sidebar)

- `OrchestrationV2ThreadShell` (contracts 2581–2677), about 70 fields:
  - Identity, settings and workspace: creation fields, id, projectId, title, providerInstanceId, modelSelection, runtimeMode, interactionMode, branch, worktreePath, lineage, forkedFrom, activeProviderThreadId, historyOrigin, linkOrigin, delegatedFrom, workflowRun, handoff.
  - PRs and issues: linkedPullRequest, pullRequests, branchPullRequest, issues.
  - Run activity: latestRunId and its requested/started/completed/stopRequested/backgroundWake flags, activeRunId, activityRunStartedAt, activityRunStatus (preparing/starting/running/waiting), blockedOnThreadWait, `status` (`"idle"` or run status).
  - Errors and requests: lastError, lastErrorClass, lastErrorCode, usageLimitResetAt, pendingRuntimeRequest (`{id, kind, createdAt, blocking?, userOnly?}`), pendingGuestMessageCount.
  - Messages and counts: latestVisibleMessage (`{id, role, text, updatedAt}`), latestUserMessageAt, latestUserAuthoredMessageAt, hasActionableProposedPlan, pendingBackgroundTasks, runningSubagentCount, providerInstanceHistory, goal, itemCount, visibleItemCount.
  - Timestamps and organisation: createdAt, updatedAt, archivedAt, settledOverride, settledAt, unsettledAt, snoozedUntil, snoozedAt, limitRecovery, pinnedAt, autoSettleDisabledAt, pinOrderKey, activeOrderKey, activeOrderAt, tags, toolOverrides, lastVisitedAt, opens.
  - Title regeneration and deletion: titleRegeneration, lastTitleRegeneration, deletedAt, messageCount (archived snapshot only).
- Snapshot (2827–2839): `{ schemaVersion, snapshotSequence, threads, archivedThreads, projects, olderSettled? { before, asOfSequence, counts[{projectId,count}] } }`. HTTP variant adds `projectIdentities`, compact markers.
- Shell stream items (2874–2929): `synchronized { throughSequence? }`, `snapshot-required`, `cursor`, `snapshot`, `project.updated`, `project.removed`, `thread.updated { location: active|archive }`, `thread.patched { patch }`, `thread.removed`.
- The shell is computed, not stored: SQL row selection (ProjectionStore.ts ~10396–11700, not read) plus `threadShellFromProjection` (2037) / `shellFromState` (2465). ShellStream.ts constants: `SHELL_RESUME_MAX_GAP = 1_000` events, `SHELL_REPLAY_PAYLOAD_BUDGET_BYTES = 8 MiB`, `NEWEST_SETTLED_KEPT = 25`, `UNCHANGED_THREAD_SHELL_RESEND_MS = 5_000`, `MAX_SHELL_PATCH_FIELDS = 12`, `MAX_TRACKED_SHELL_THREADS = 2_048`; `diffThreadShell` (885) produces patches. That the stream re-reads a thread's shell per relevant event is inferred from function names and comments ("Shell updates refetch an aggregate", 624).
- ThreadStream.ts constants: `THREAD_RESUME_MAX_REPLAY_EVENTS = 128`, `THREAD_RESUME_MAX_REPLAY_ENCODED_BYTES = 1 MiB`, raw payload cap 1 MiB, `LIVE_TEXT_DELTA_MEMORY = 32`; `withLiveTextDeltas` (608) replaces append-only streaming text/reasoning/plan updates with `text-delta` items per subscriber.

### Not purely event-derived

Thread touches, `pending_settle_scripts`, `fork_run_ids_json`, the provider-thread → app-thread rewrite, field preservation, and maintenance purges (`thread-content.purge` → `ProjectionMaintenance.purgeDeletedThread`, not read). The event log retains only a bounded window, so projections cannot be rebuilt from it (from `docs/internals/01_architecture.md`; pruning code not verified).

## Command and event inventory

### Commands: 81 on the wire

59 public (`OrchestrationV2Command`, contracts 3642–4192) plus 22 internal server-only (`OrchestrationV2InternalCommand`, 4195–4505). `OrchestrationV2ServerCommand` is their union.

- **Core for a one-agent chat (~27):** thread.create, thread.delete, thread.archive, thread.unarchive, thread.metadata.update, message.dispatch (dispatchMode: `defer_start`, `steer_active {targetRunId}`, `restart_active {targetRunId}`, `queue_after_active`, `start_immediately`), run.interrupt, thread.stop, runtime-request.respond, thread.user-input.dismiss, queued-run.start/cancel/edit/reorder, queue.resume, queued-message.promote-to-steer, thread.runtime-mode.set, thread.interaction-mode.set, thread.model-selection.set, thread.visit, thread.mark-unread, thread.title.regeneration.complete, provider-session.detach, checkpoint.rollback; internal checkpoint.rollback.fail, runtime-request.delivery.fail, thread.interrupt.unresponsive, thread.background-work.settle.
- **Workspace/launch:** prepared-run.release/progress/fail/retry; internal thread.workspace.move, thread.project.adopt-folder.
- **Sidebar organisation:** thread.settle, unsettle, auto-settle, auto-settle.set, snooze, unsnooze, pin, unpin, pin.reorder, active.reorder, tag.set, tool-overrides.set.
- **Pull requests/issues (10):** thread.pull-request.link/unlink/watch/sync, thread.pull-request-link.sync, issue.link/unlink; internal thread.pull-request-watch.checks-reopen/sync.
- **Guest sharing (5):** public thread.guest-share.close, thread.guest-message.dismiss; internal thread.guest-share.open/redeem, thread.guest-message.submit.
- **Subagents/delegation (~12):** subagent.stop, delegated_task.request, delegated_task.wake-policy, delegated_task.completion-delivery.acknowledge/dispose, notification.delivery.accept, thread.created.record; internal delegated_task.remote.request/start/complete/stop, run.output.submit (workflows).
- **Forks:** thread.fork, thread.merge_back. **Provider switch:** provider.switch.
- **Linked environments:** internal thread.handoff.update, thread.link-origin.adopt.
- **Cards:** internal secret_request.record, feedback_request.record, handoff_request.record, link_request.record.

### Domain events: 50 types (contracts 2359–2515)

- **Thread (27):** `thread.created`; 24 full-payload mutations (`archived`, `unarchived`, `deleted`, `settled`, `unsettled`, `snoozed`, `unsnoozed`, `pinned`, `auto-settle-set`, `unpinned`, `pin-reordered`, `active-reordered`, `tags-updated`, `tool-overrides-updated`, `visited`, `marked-unread`, `metadata-updated`, `pull-request-synced`, `issue-synced`, `runtime-mode-updated`, `interaction-mode-updated`, `model-selection-updated`, `provider-switched`, `guest-share-updated`); `thread.pull-request-link-updated`; `thread.visit-recorded`.
- **Run/execution (12):** `run.created`, `run.updated`, `run.background-work-cancelled`, `run.output-submitted`, `run-attempt.created`, `run-attempt.updated`, `node.updated`, `subagent.updated`, `provider-session.attached`, `provider-session.updated`, `provider-session.detached`, `provider-thread.updated`.
- **Content (5):** `provider-turn.updated`, `runtime-request.updated`, `message.updated`, `turn-item.updated`, `plan.updated`.
- **Checkpoint (3):** `checkpoint-scope.created`, `checkpoint.captured`, `checkpoint.rollback-requested`.
- **Context (3):** `context-handoff.updated`, `context-transfer.created`, `context-transfer.updated`.
- Core: about 30 (thread lifecycle and modes, run/attempt/node, session, provider thread/turn, request, message, turn-item, plan, checkpoint). Optional: subagent, context transfers, guest/PR/issue/settle/pin/tag events, run output, background-work-cancelled.
- Every payload is a **full entity snapshot**, not a delta.

### Other enumerations

- **Outbox effect kinds (18, EffectOutbox.ts:36–147):**
  - Replay-safe after process loss (11, `REPLAY_SAFE_EFFECT_TYPES_AFTER_PROCESS_LOSS`, 150): provider-runtime.continue, provider-session.detach, provider-thread.rollback, checkpoint.capture, scheduled-tasks.cleanup, terminal.cleanup, preview.cleanup, attachment.cleanup, thread-content.purge, thread-title.generate, delegated-tasks.stop.
  - Process-bound (7, `PROCESS_BOUND_EFFECT_TYPES`, 164): provider-session.apply-model-selection, provider-session.apply-thread-title, provider-turn.start, provider-turn.interrupt, provider-turn.steer, provider-turn.restart, runtime-request.respond.
- **Provider adapter event kinds handled by the ingestor (17, ProviderEventIngestor.ts:471–760):** app_thread.created, thread_model_selection.updated, provider_session.updated, provider_thread.updated, provider_turn.updated, node.updated, subagent.updated, message.updated, turn_item.updated, runtime_request.updated, plan.updated, steer.updated, background_work.updated (no events), background_work.lost / command_output.delta / prompt_suggestion.updated (handled by the session manager before ingestion), turn.terminal.
- **WS methods (23, contracts 4509):** orchestration.dispatchCommand, getTurnDiff, getFullThreadDiff, searchThreads, searchThread, searchThreadStream, getArchivedShellSnapshot, getThreadFamily, getThreadTitles, getThreadLinkMetadata, getWorktreeThreadIds, getOlderSettledThreads, getThreadProjection, getWorkflowScript, getNativeChildWork, stopWorkflow, forceStopThread, getTurnItem, launchThread, subscribeShell, subscribeThread, subscribeCommandOutput, subscribePromptSuggestion. `dispatchCommand` returns `{ sequence }`.

## Outbox and effect worker

### Row and status

`orchestration_v2_effect_outbox`: effect_id, command_id, thread_id, effect_type, payload_json, status (`pending | running | succeeded | failed | cancelled`), attempt_count, available_at, lease_owner, created_at, updated_at, completed_at, last_error. `enqueue` inserts with `ON CONFLICT(effect_id) DO NOTHING` and does not notify ("EventSink owns the corresponding post-commit notification"). In-memory wakeups: `Queue.dropping<void>(64)` `available`; per-effect `cancellationSignals` and `settledSignals` Deferreds.

### Claim and lanes (EffectOutbox.ts:356–422, 648–700)

- `claimNext` updates the first candidate ordered by `available_at, created_at, effect_id` to `running`, `attempt_count + 1`, `lease_owner = workerId`.
- A candidate is claimable when `available_at <= now`, `status = 'pending'`, and no row on the same thread is `running` or is an earlier (`rowid`) `pending` row, with these carve-outs:
  - `thread-title.generate` only conflicts with other title rows, and other types never conflict with title rows (two lanes per thread).
  - A `provider-thread.rollback` with `restoreFiles = 0` does not wait for a `checkpoint.capture`.
  - A `provider-turn.interrupt` does not wait for a `provider-turn.steer` (a provider can hold a steer for minutes; Stop must not wait).
  - Optional `excludeRestartContinuations` ignores pending `provider-runtime.continue` rows.
  - Optional `maxRunningTitleGenerations` global cap.
- Comment: "Retry backoff must block later effects so turns cannot race a pending rollback."
- An undecodable row is failed immediately ("Left running, an unreadable row would block every later effect on its thread").
- `succeed`/`retry`/`fail` only update when `status = 'running' AND lease_owner = workerId`. `retry` sets `available_at = now + delayMs`.
- `awaitSettled(effectId)` registers the Deferred before reading ("so a settle right after it still resolves").
- `pruneSettled`: deletes succeeded/cancelled rows older than `SETTLED_EFFECT_RETENTION` (7 days) in batches of 500, keeping `provider-runtime.continue` rows whose recovery run is still live; runs hourly (`layerPruneWorker`). Failed rows are retained ("to keep deleted-thread worktrees").

### Worker (EffectWorker.ts)

- `workerId` default `orchestration-v2:${process.pid}`; `maxAttempts` default 5.
- `runOnce` (946): claim; arm the cancellation Deferred; record queue-wait metric; recheck durable `cancelled` ("Arm cancellation before rereading durable state"); `executor.execute(effect, { willRetry: attemptCount < maxAttempts })` raced with cancellation.
- On success: `succeed`; failure to settle → `recoverPostSuccessSettlement`: requeue replay-safe kinds, terminalise (fail) process-bound kinds.
- On failure:
  - Non-retryable `provider-turn.interrupt` → `succeed`. Detection is a regex over the pretty-printed error (`isNonRetryableProviderTurnControlFailure`, 56): "is not active", "hard teardown is already in progress", "treating as already interrupted", "treating as already stopped". Deliberately not applied to `provider-turn.restart`.
  - `attemptCount >= maxAttempts` and (not `ownsStartingRun` or `cannotSettleRun`) → `fail`. `ownsStartingRun` = provider-turn.start, provider-turn.restart, provider-session.detach with `handoffRunId`.
  - Otherwise `retry` with `delayMs = min(30_000, 100 * 2^(attemptCount-1))`.
- Settlement retries `LockTimeoutError` every 100 ms (`retryWhileLocked`).
- `delegated-tasks.stop` has `DELEGATED_TASKS_STOP_TIMEOUT` = 30 s; nothing else has a timeout.
- Daemon (`runDaemonWithOptions`, 1099): `DEFAULT_EFFECT_WORKER_CONCURRENCY = 4` loops; `maxRunningTitleGenerations = concurrency - 1`; each `runOnce` is forked and joined with `EFFECT_WORKER_SLOT_WAIT` = 30 s; after that the slot claims other work while the execution keeps its running row. Idle: sleep until `nextClaimableAt` (min `DEFAULT_EFFECT_WORKER_LIVENESS_POLL_INTERVAL_MS` = 30 s, floor 25 ms) raced with `awaitWork`; after a failed claim sleep ≤1 s.
- Comment: "A running effect blocks later work on its thread and its lease is never reclaimed in-process."

### Executor (EffectWorker.ts:163–766)

- `provider-runtime.continue` → `continueRestartedRun`; on final failure `recoverDelegatedTask(threadId, { sourceRunId })`.
- `provider-session.detach` → `providerSessions.detach`; with `handoffRunId`, only while that run is `starting`, and on failure `failStartingRun` ("The previous provider did not release this conversation…").
- `apply-model-selection` / `apply-thread-title` → `providerTurnControl`.
- `provider-turn.start` → `providerTurnStart.start({ threadId, runId, willRetry })`; on the last attempt `failStartingRun` when the error identifies attempt and root node.
- `provider-turn.interrupt` → `providerTurnControl.interrupt`; unresponsive (root) → dispatch `thread.interrupt.unresponsive` (`${effect.id}:unresponsive`); else dispatch `thread.background-work.settle` (`${effect.id}:background-work-settled`).
- `provider-turn.steer` → `steer`; on success with a delegated-completion message dispatch `notification.delivery.accept` (`command:mailbox-accepted:${effect.id}`); on `turnCompleted`/`steerDeclined` re-dispatch the message as `message.dispatch` (`command:steer-follow-up:${effect.id}`, same message id, `queue_after_active` or `start_immediately`).
- `provider-turn.restart` → `interruptAndAwaitTerminal`, optional detach (replace or detach transition), then start.
- `runtime-request.respond` → on final failure dispatch `runtime-request.delivery.fail` (`${effect.commandId}:delivery-failed`).
- `provider-thread.rollback` → `checkpointRollback.execute`; on final failure dispatch `checkpoint.rollback.fail` (`${effect.commandId}:rollback-failed`).
- `checkpoint.capture` → `runFinalization.finalize` then `recoverDelegatedTask(threadId, { completedRunId })`.
- Cleanups → `ResourceCleanupService`; `attachment.cleanup` with `skipReferenced` filters attachment ids still referenced (including live forks).
- `thread-content.purge` → `projectionMaintenance.purgeDeletedThread`; `thread-title.generate` → `threadTitleRegeneration.execute`; `delegated-tasks.stop` → `threads.stopDelegatedTasks`.

## Concurrency and recovery

### Serialised per thread

- Dispatch KeyedLock (FIFO, not re-entrant, not deadlock-aware).
- `messageIntake` KeyedLock.
- Outbox lanes (main and title).
- Reactor runner.
- Provider-stream job queues per stream.

Lock order is convention only: parent before child, source before fork, ancestors before descendants, deletion lock before any thread lock. `handleRunUpdate` takes parent and child locks sequentially, never nested (18364: "The keyed semaphores are neither reentrant nor deadlock-aware").

### Global

- EventSink `publishLane` (one commit-and-publish at a time).
- The single SQLite writer.
- `withDeletionLock`.
- `beforeCommitLane`.
- The ProviderCommitBatch worker loop.
- Startup command gate.

### Provider commit batching (ProviderCommitBatch.ts)

- Batchable "snapshot" events are adapter events `node.updated`, `message.updated`, `turn_item.updated`, `plan.updated`, keyed `${type}:${entity.id}`.
- Constants:
  - `MAX_EVENTS = 64` per batch.
  - `MAX_BYTES = 1 MiB` per batch.
  - `MAX_HOLD_NANOS = 100 ms`: cut a shared transaction while another write waits, if the waiting write needs none of the remaining units.
  - `STARVATION_MILLIS = 30_000`: promote a waiting stream to main-thread tier.
  - `MAX_QUEUED = 256` (`4 * MAX_EVENTS`): global backlog semaphore that backpressures stream readers.
  - `T3CODE_PROVIDER_COMMIT_BATCHING` config, default true.
- `coalesce` (122): an earlier snapshot of an entity is dropped when a later one of the same entity follows in the same stream with no first appearance of another entity between them. Dropped jobs are settled with the survivor's outcome and never persisted.
- `rank` (282): tier 0 viewed thread (`ThreadViewers.isViewed`), 1 main thread or unknown, 2 delegated; then streams finishing a control first; then least recently served.
- Each job runs in a savepoint (`isolate` = nested `sql.withTransaction`) within one shared transaction (`withProviderBatch`, EventSink.ts:1139). On a savepoint failure the batch's publish list, event count, projected sequence and thread touches are rolled back. The whole batch retries `LockTimeoutError` up to 2 times only if the body has not started ("Normalization mutates run-local state").
- A failing job marks its stream inactive (`owner.active = false`); later jobs of that stream are cancelled.
- `consume` (431): non-snapshot events (controls), failures and EOF wait for the stream's earlier snapshots; `after` (stop check) runs after controls; `Stream.buffer({ capacity: MAX_EVENTS })` between read and reply.
- `barrier` (402): waits for pending jobs of the given threads; skipped on the batch worker fiber itself.

### Startup order (`apps/server/src/serverRuntimeStartup.ts:444–448`)

1. `legacyV1ThreadImporter.reconcileShells`.
2. `providerRuntimeRecovery.recover` = `reconcile("startup")`.
3. `orchestrator.recoverDelegatedTasks` (18598): subagent-results, delegated-completions, unread-steers recovery thread sets; concurrency 8.
4. Start the effect daemon (with the agent-awareness relay).
5. Auto-bootstrap.

### Recovery `reconcile` (ProviderRuntimeRecoveryService.ts:1112)

Per thread in `getRecoveryThreadIds("runtime")`, groups of 1 at startup or 32 at shutdown (grouped writes use `withProviderBatch`):

- `rewindUnacceptedRuns` (203): runs `running`, or `starting` with `startedAt`, whose attempts have no provider turn (also checks ended turns) are treated as `starting` with `startedAt: null` ("A run is marked running before its provider accepts the prompt").
- `waiting` runs with a pending or running `checkpoint.capture` (command id `command:effect:checkpoint.capture:${runId}`) are left alone; other non-terminal runs are terminalised.
- Pending live user-input questions with a card become answerable by message; message-mode requests stay; other pending requests close; app-owned delegated task rows stay open ("the child settles them").
- Background work is recorded as cancelled.
- Unstarted runs of user-authored prompts stay in the held queue. Unattended prompts (scheduled or MCP-created, not notifications or delegated completions) are resent when `continueThreadsAfterServerUpdate` is on: effect `effect:restart-resend:${runId}:${commandId}`, command id `command:restart-resend:${runId}`, at most `MAX_RESENDS = 3` attempts.
- Command id: `command:runtime-reconcile:${trigger}:${threadId}:${isoNow}`. Detail text: "Cancelled because the server restarted/shut down before the provider work completed."

Then `outbox.reconcileAfterProcessLoss` (EffectOutbox.ts:614) runs once:

- **Retired on recovery:** every `pending` or `running` row of the 7 process-bound kinds is set to `cancelled` with last_error "Cancelled because the server process ended before the effect completed."
- `running` rows of the 11 replay-safe kinds are set back to `pending` ("Requeued after the previous server process ended.").

Resend effects are written after this drain ("A crash before this write leaves the run unstarted, so the next recovery sends it again").

### Shutdown (`apps/server/src/serverRuntimeStartup.ts:471–497`)

Interrupt the worker fiber, run `prepareForShutdown`, then `providerSessions.shutdown`, then `reconcile("shutdown")`.

`prepareForShutdown` (ProviderRuntimeRecoveryService.ts:1199) writes `provider-runtime.continue` effects `effect:restart-continuation:${runId}` (command `command:restart-prepare:${runId}`, `processLossCount: 0`) for threads with `continueThreadsAfterServerUpdate`, concurrency 2.

## Idempotency

- Receipt rows `{ commandId, aggregateKind: thread|project, aggregateId, commandType, acceptedAt, resultSequence, status: accepted|rejected, error }` (CommandReceiptStore.ts), keyed by `commandId` across both aggregates.
- Reserved in-transaction via `insertIfAbsent` with sequence 0, then upserted. `getByCommandId` returns None for project receipts and vice versa.
- Replay returns the stored events (`readByCommandId`). Rejections are replayed as errors except mode-limit/ceiling refusals, which are never stored.
- Server-derived command ids, all deterministic:
  - `command:steer-follow-up:${effectId}`
  - `${effectId}:unresponsive`
  - `${effectId}:background-work-settled`
  - `command:mailbox-accepted:${effectId}`
  - `${effect.commandId}:delivery-failed`
  - `${effect.commandId}:rollback-failed`
  - `command:deferred-steer:${queuedRunId}:${runId}:${attemptId}`
  - `${commandId}:cascade:${threadId}`
  - `${commandId}:side-chat:${threadId}`
  - `command:restart-prepare:${runId}`, `command:restart-resend:${runId}`
  - system id `command:system:delegated-completion-delivery` (1905)
- Effect ids:
  - `effect:checkpoint.capture:${runId}`, `effect:restart-continuation:${runId}`
  - `effect:${commandId}:provider-session.detach:${sessionId}`
  - `effect:${commandId}:provider-turn.start:${runId}:${randomEventId}`: random on purpose, "A restart can return this run to the queue after its previous start effect was cancelled" (Orchestrator.ts:3624).
- Effects with no events still write an accepted receipt.

## Provider events → domain events

- RunExecutionService.ts:1257 subscribes to `session.subscribeEvents` (or `session.events`), merged with an `idle_flush` tick queue (`Queue.dropping(1)`, `haltStrategy: "left"`), and feeds `eventSink.consumeProviderEvents(source, process, after, canBatch, { threadId, delegated })` (2036).
- Per event:
  1. `routeEvent` → `routeProviderEvent` (407; ownership of threads, turns, child threads).
  2. `ingestEvent` (1924) → `assistantStreaming.filter`.
  3. `ingestDelivered` (1810) → `providerEventIngestor.ingestNormalized`.
  4. `trackChildLifecycle` (1509), `scheduleIdleFlush`.
- The first root provider turn of an attempt is ingested under `threadCommands.withLock(threadId)` together with `shouldStartProviderTurn()`; if Stop won, the turn is interrupted (1957: "Stop either saw the turn or already settled the run").
- Root `provider_thread.updated` writes use `writeIfRunCurrent` (expected `running`) before the root terminal and `writeIfProviderThreadOwner` after it; an empty result sets `providerThreadOwnerLost`.
- `turn.terminal` → `finalizeRootRun` → `writeFinalRunEvents` gated by `writeIfRunCurrent` (`unlessInterruptRequested` when the terminal was rewritten). A workspace handoff tries `completed` first.
- A stream ending without a root terminal is an error ("Provider event stream ended without a root terminal."); interrupt-only causes leave the run to restart recovery.
- `shouldStopProviderEventIngestion` (1693) keeps the stream open while child turns, subagents, background turn items or reported background work remain.
- `ProviderEventIngestor.normalize` (467) reads projections:
  - `app_thread.created` → `thread.created` or `thread.metadata-updated`, under the new thread's lock; also rechecks the worktree branch via git.
  - `node.updated` is skipped if `isNodeStored` ("Adapters send an unchanged node again with each text delta").
  - `plan.updated` todo lists get step durations (`withPlanStepDurations`, 90).
  - `steer.updated` updates the user-message turn item status (id from `idAllocator.derive.userTurnItem({ messageId })`).
  - Terminal `provider_turn.updated` / `turn.terminal` dismiss native user inputs (`dismissNativeUserInputs`, 299).
  - `provider_thread.updated` with `retainedNativeTurnIds` → `rollBackRewoundRuns` (395: marks off-branch runs and root nodes `rolled_back`, their ready checkpoints `stale`).
  - Failed `turn.terminal` adds a provider failure turn item (OOM rewrite "Killed: out of memory."/`oom_kill`; usage-limit `resetAt` from the hub fallback).
  - `subagent.updated` may also sync a native subagent's child-thread model selection under the child's lock.
  - Usage-limit failure triggers `refreshUsage`; completed-turn analytics are deduplicated in a 4,096-entry set.
- Writes retry `LockTimeoutError` twice (`retryLockTimeout`, 79). Turn items go through `boundFileChangeForStorage(stripUnservedToolOutputImageBytes(...))`.
- Event ids from the ingestor are `idAllocator.allocate.event({ threadId, providerSessionId })`.

### Streaming text: three coalescing layers

1. **Before persistence**, `makeAssistantStreamingFilter` (assistantStreaming.ts):
   - Applies to assistant `message.updated` and `assistant_message`/`reasoning` turn items with `streaming: true`; running assistant-message nodes are dropped.
   - Mode `"turn"`: hold until non-streaming. Paragraph mode: deliver text up to a Markdown boundary (`readyBoundary`), at most every 400 ms; a held snapshot is flushed whole after `ASSISTANT_IDLE_FLUSH_MS = 800` ms idle.
   - Delivered text never shrinks unless the provider rewrites (non-prefix).
   - The first held snapshot of a turn item still reserves its position (`turnItemPositions.allocate`).
   - Persisted values are whole-text snapshots.
2. **In the commit batcher:** superseded snapshots of the same entity are dropped (see above).
3. **On the wire per subscriber:**
   - ThreadLiveEventCoalescer: `COALESCE_WINDOW` 50 ms, `MAX_PENDING_UPDATES` 512. Coalesces streaming assistant messages and running turn items of types assistant_message, reasoning, command_execution, file_change, file_search, web_search, dynamic_tool, keeping each survivor at its original position.
   - ThreadStream `withLiveTextDeltas` converts appends to `text-delta`.

The replay harness (`testkit/ProviderReplayHarness.ts:358`, outside this scope) sets `responseStreamingMode: "turn"`.

### Ids

`IdAllocator.allocate.event` (IdAllocator.ts:340–352) = `event` + optional `thread`, `<threadId>`, `command`, `<commandId>`, `provider-session`, `<providerSessionId>` parts, in that order, + a random UUIDv4 (`randomId`, 261). Derived ids exist for provider sessions (`provider-session:provider-instance:<id>:shared` for multi-thread sessions), runtime-request turn items, user turn items, and others. `joinId` (199–202) joins the prefix and the parts with `:` and passes each part through `encodeURIComponent`, so an id nested inside another id is encoded again (`:` becomes `%3A`, then `%253A`). Example from the answer key: `event:thread:<enc thread>:provider-session:<enc session>:<uuid>`.

## Effect-library semantics to reproduce

- **Layer memoization by reference carries correctness:**
  - EventSink must share the worker's EffectOutbox instance ("enqueue wakeups are in-memory", EventSink.ts:1371).
  - The Orchestrator layer and ThreadLaunchService share one WorktreeSetupTracker (Orchestrator.ts:19149).
  - `runtimeLayer.ts` builds many `*Provided` layers that reuse `layerStores`/`layerEventSink`.
  - In Rust these need explicit singletons.
- **Interruption semantics:**
  - `uninterruptibleMask` around commit and publish.
  - `Effect.uninterruptible` for Stop.
  - Interrupt-only causes are treated differently from failures everywhere (shutdown leaves runs for recovery).
  - `raceFirst` for cancellation and slot waits; `Effect.interruptible` restored inside settlement retries.
- **`Context.Reference` as ambient state:** `CurrentProviderBatch`, `ProviderBatchProjectionState`, `CurrentWorker` change how `write`, `apply` and `barrier` behave. Pass them explicitly in Rust.
- **Primitives in use:** PubSub (unbounded, per type), Queue (sliding(1), dropping(1/64), unbounded), Deferred, Semaphore, FiberSet, FiberMap (`onlyIfMissing`), `forkScoped`/`forkIn` lifetimes, `Stream.merge` with `haltStrategy`, `Stream.buffer`, pull-based RPC delivery with ACK budgets, `Schedule.exponential`/`spaced`.
- **Schema:** forward-compatible unions (`ForwardCompatibleUnion` for projected turn items), JSON codecs for stored payloads (old rows must keep decoding), `Schema.toEquivalence` for diffs and dedupe, compact wire codecs (`withCompactShellWire`, id tables; not read).
- **SQL:** `sql.withTransaction` nests as savepoints; `LockTimeoutError` retry only before the body starts; `NodeSqliteClient.readOnly` for reads.
- **Clock:** `DateTime.now`/`Clock` throughout. No STM in the core path. I did not check whether tests use TestClock.

## Traps and invariants

- **Persisted events are nondeterministic,** so compare final projections, not event sequences. Streaming snapshots depend on wall-clock throttling and batch composition; event ids are random UUIDs; `occurredAt` is `DateTime.now`.
- **Decisions are not I/O-free** despite the docs:
  - `sessionHasBackgroundWork` probes the live provider process (1962; a failed probe counts as busy). Used at 3039, 5237, 9142.
  - `fileSystem.stat(cwd)` at 5115.
  - `adapter.getCapabilities()` and `checkpointService.prepareRootRunScope` (3250, 7490, 8755, 9251).
  - `serverSettings.getSettings` at 2817.
- **Duplicated fold:** `applyToProjection` and SQL `apply` must stay identical, including preservation rules. The thread `updated_at` touch differs subtly (in-memory bumps the thread for all `base` events; SQL bumps via touches for non-thread events).
- **The `waiting` overlay** exists only at command read time. Readers treat a missing checkpoint as pending.
- **Ordering assumptions:**
  - Subscribe before reading the high-water mark.
  - Publish in sequence order.
  - Barrier on provider batches before any non-batch commit, scoped to touched threads.
  - First root turn stored under the thread lock.
  - Reactors start at the boot sequence.
  - The run reactor filters `command:runtime-reconcile:` by string prefix.
  - The queue start happens before a new send.
- **String matching carries semantics:** regex over error text for non-retryable interrupts; command-id prefixes.
- **Hung effects:** a running effect blocks its thread until restart; leases are never reclaimed in-process.
- **Deadlock risk:** non-re-entrant locks; many comments warn about lock order.
- **Comments recording past bugs:**
  - "reordered publication makes clients drop earlier sequences"
  - "Otherwise a failed child run can leave its parent's task running"
  - "A later command for the first message would leave the new thread committed with no run"
  - "Only these reactions tell a parent about its child before a restart; a dropped one leaves its task running" (18327)
  - The Stop-versus-terminal races gated in `writeIfRunCurrent`.

## What a Rust port of this area needs

Rough sizes in Rust lines (inferred). Suggested order:

1. Event store, receipts, outbox schema, and EventSink with conditional writes, transaction-scoped publish lane, PubSub replay-then-live (~2–3k).
2. Projection store `apply` (~2k) plus the reads the core uses: `getThreadRecords` filters, turn-start context, recovery projection, shell computation (~5–8k).
3. Core decide handlers (~8–12k for core types): create, message dispatch (start, queue, steer, restart), interrupt and stop, queue management, request respond, modes, rollback, queue promotion, run-end reactor.
4. Effect worker plus core effects: turn start, interrupt, steer, respond, checkpoint capture, detach (~3k); RunExecution, ingestion and streaming filter, with batching off at first (~4k).
5. Recovery and reconcile (~1.5k).
6. Shell and thread streams with budgets (~3k).
7. Optional features last: delegation and subagents, forks and handoffs, PRs, guest sharing, workflows.

## Open questions

- How `apps/server/src/persistence/OrchestrationEventStore.ts` assigns sequences, whether project and agent events share one sequence (`latestApplicationSequence` suggests so; inferred), and the retention/pruning rules.
- Which ThreadManagementService, ThreadLaunchService and ThreadSettlementService paths dispatch commands versus writing directly (not read).
- Whether the replay harness disables batching and pins Random or the clock (only `responseStreamingMode: "turn"` is confirmed).
- ProviderSessionManager's 7 direct writes (session lifecycle, lost background work; not read).
- The exact SQL for shell derivation and visible-turn-item rules (ProjectionStore.ts ~2037–2570 and ~10396–11700; not read).
