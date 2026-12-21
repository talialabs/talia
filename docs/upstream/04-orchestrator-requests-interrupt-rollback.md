> Read at upstream `5c94125b`, corrected against `e6cb4d2b65` (the pin). Line numbers are the pin's; `~` marks an approximate or changed range.

# Orchestrator.ts lines 1–1940 and 13080–18610: module helpers, runtime requests, queue edits, prepared runs, interrupt, stop, rollback
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07; corrected against `e6cb4d2b65` on 2026-12-21 (from the diffs of the functions below; unchanged passages were not reread)
- Scope: apps/server/src/orchestration-v2/Orchestrator.ts lines 1–1799 and 12085–17229, read line by line
- Pass: second pass

All line numbers refer to `apps/server/src/orchestration-v2/Orchestrator.ts` unless a different file is named. Contract types live in `packages/contracts/src/orchestrationV2.ts`.

## Changed since 5c94125b

**Permission requests and questions.**
- `acceptAlways` on an option with `scope: "project"` needs `CanRememberProjectApproval` (set by `ws.ts` for callers who may change settings), else "Changing project tool approvals requires permission to change settings."
- A **live** answer with replies and a stamped responder is now also recorded as a user message `async-answer:<requestId>` (no prompt is dispatched; same two events as approval feedback).
- Reply text shows option **labels** for chosen values (`formatQuestionReplyText`).
- A `message`-capability answer may carry `modelSelection` (used only when the thread has no preparing, starting, running, waiting or queued run), keeps the person's `creationSource`, and leaves a held queue held (`preserveQueueHold`).

**Interrupt and stop.**
- `settleInterruptedRun` now returns a cancellation of unsettled `provider-turn.steer` effects ("Run … was interrupted during steer delivery."), so interrupt path (c) and `thread.background-work.settle` carry `cancelUnsettledEffects` too.
- `thread.stop` marks an already ended run that awaits no restart continuation with event field `cleanup: true`, so the thread's activity time does not move.
- Stop's usage-limit recovery follows refused continuations back to the run that has the reset time; stopped PR watches get `stoppedAt`.

**Queue.**
- `queued-message.promote-to-steer` takes `unattended` (a scheduled task's promotion): it never skips, stops, reorders or restarts, and is refused unless `unattendedSteerAllowed`.
- `nextQueuedRun` skips pull-request watch wakes whose checks have not answered (`pullRequestWatchWakeAwaitsRead`).
- A queued steer window of 5 minutes (`QUEUED_TURN_STEER_WINDOW_MS`); see note 03.

**Rewind and others.**
- `checkpoint.rollback` also rejects an archived thread; so does `run.output.submit` (and a deleted one).
- Root provider threads another instance compacted past are not chosen (`retiredByCompaction`); a scheduled fresh session that launched a thread and was continued counts as its conversation.
- A `metadata.update.continuation` may be a handoff form (`resumeRunId`): server text, a `system` notification "Resumed thread".
- Checkpoint scopes resolve their cwd without workspace grants (`resolveCheckpointCwd`). `retryOfRunId` is gone.
- New error `OrchestratorSteerBlockedByQuestionError`; new command type `thread.group.set`.

## How to read this note

`makeOrchestrator` starts at line 1941 and is one closure that runs to roughly line 20960. Everything before 1794 is module-level code: imports, error types, the service interface, constants and pure helpers. The range 12094–17224 sits inside the closure. It holds:

- the handlers for agent-requested cards, runtime requests (approvals and questions), queue editing, prepared runs (workspace preparation), interrupt and stop, and checkpoint rollback;
- the delegated-task finalisation and completion-delivery machinery.

Handlers have the shape `(command, events: Ref<Array<DomainEvent>>, effects?: Ref<Array<PendingEffect>>)`. They append events with `emit(events, command)(event)` and append outbox effects with `Ref.update(effects, …)`. `dispatchOnce` (18617) collects both and hands them to the event sink for one commit.

The Rust port's first version is plain chat with one agent per thread. Section 4 says which branches that port can drop.

---

## 1. Structural map

### 1.1 Lines 1–1794 (module level)

**Imports (1–241).** Notable sources:
- `CommandPolicy.ts`: `isActiveRun`, `goalCommandStopsActiveRun`, `isNativeMaintenanceCommand`, `resolveMessageDispatch`, …
- `RestartBackgroundNote.ts`: `cancelledBeforeStart`, `delegatedTaskAwaitsWork`, `delegatedTaskResultRun`, `delegatedTaskRuns`, `runOutcome`, …
- `NotificationMailbox.ts`: `isBufferedProviderNotification`.
- `GuestShareDecider.ts`.
- `DispatchModeLimit.ts`: `DispatchModeLimit`, `exceededDispatchModeLimit`, `narrowToCeiling`.
- `ProjectionStore.ts`: `applyToProjection`, `emptyProjection`.
- `@t3tools/provider-core/server/subagentProjection`: `endOrphanedNativeSubagent`, `endRunlessRootTurns`, `subagentResultForRun`, `delegatedTaskProgress`, `delegatedTaskReportRuns`, `monitorUpdateRunIds`, `SUBAGENT_RESULT_TURN_ITEM_TYPES`.
- `@t3tools/shared/orchestrationV2PendingBackgroundWork`: `derivePendingBackgroundWork`, `pendingBackgroundTurnItems`.
- `@t3tools/shared/orchestrationV2ThreadError`: `latestExecutedRun`, `latestRootProviderFailure`, `usageLimitBlockedRun`, `runRanAfter`.

`isMessageQuestionAnswer` (277) accepts a trimmed non-empty string, or a non-empty array of trimmed non-empty strings.

**Error types (~295–492).** Each is a `Schema.TaggedError`.

| Line | Error | Fields | Notes |
|---|---|---|---|
| 295 | `OrchestratorDispatchError` | commandId, commandType, cause? | Generic rejection. Almost all handler rejections use it, with a string `cause`. |
| 308 | `OrchestratorThreadAlreadyExistsError` | commandId, threadId | "Use a new thread id." |
| 317 | `OrchestratorCommandRejectedError` | commandId, commandType, cause? | "rejected before commit" |
| 326 | `OrchestratorProjectionError` | threadId, cause? | Projection load failures. `isOrchestratorProjectionError` is at 290. |
| 340 | `OrchestratorDomainEventStreamError` | cause? | |
| 351 | `OrchestratorProviderAdapterError` | commandId, providerInstanceId, cause? | |
| 364 | `OrchestratorSubagentThreadReadOnlyError` | commandId, threadId | Provider-native subagent threads cannot take messages. |
| 374 | `OrchestratorThreadMovedError` | commandId, threadId, label, state: `departing`/`departed` | Linked-environment handoff. |
| 390 | `OrchestratorThreadAboveModeLimitError` | commandId, threadId, mode: `runtime`/`interaction`, runtimeMode, interactionMode | |
| 405 | `OrchestratorProviderSelectionBusyError` | commandId, threadId | "has an active turn" |
| 433 | `OrchestratorRuntimeModeAboveCeilingError` | commandId, threadId, refused: `mode`/`turn`, runtimeMode, maxRuntimeMode, organization | Message built by `managedRuntimeModeCeilingMessage`. |
| 450 | `OrchestratorCommandPreviouslyRejectedError` | commandId, commandType, detail | Receipt replay of a rejection. |
| 463 | `OrchestratorCommandIdConflictError` | commandId, commandType, receiptThreadId, commandThreadId | The same command id was reused on another thread. |

- `OrchestratorSteerBlockedByQuestionError` (415): commandId, threadId, requestIds.
- `OrchestratorV2Error` (477) is the union of all 14.
- `runtimePolicyCeilingCause` (427) unwraps nested `OrchestratorDispatchError.cause` chains to find a `RuntimePolicyAboveCeilingError`.

**Types.**
- `RunInterruptCommand` (495) is `run.interrupt` plus an internal-only `allowAlreadySettled?: true`.
- `DispatchCommand` (498) is the server command union with that variant swapped in. `holdQueue` is a further `run.interrupt` field that the handlers in this range use.
- `OrchestratorV2DispatchResult` (502) is `{ sequence, storedEvents, replayed? }`.
- `OrchestratorV2Shape` (~509–710) is the public service API:
  - recovery: `resumeQueuedRuns`, `recoverDelegatedTasks`, `recoverDelegatedTask`, `cancelDelegatedTask`, `delegatedTaskResultPending`;
  - restart continuations: `interruptRunFollowingRestart`, `restartContinuationPending`, `awaitRestartContinuation`;
  - dispatch: `dispatch`, `autoArmLimitRecovery`;
  - search: `searchThreadStream`, `searchThread`;
  - many read methods: history pages, timeline pages, counts, records, snapshots, shell snapshots, thread lists, titles, event streams;
  - misc: `getWorkspaceMoveBlocker`, `hasUnsettledCheckpointCapture`, `awaitActiveSteerDelivery`.
- `OrchestratorV2` (712) is the Context service tag `t3/orchestration-v2/Orchestrator/OrchestratorV2`.

**Constants that encode behaviour.**

| Line | Constant | Value / meaning |
|---|---|---|
| 936 | `WORKSPACE_PREPARATION_INPUT` | `"Preparing workspace"`. The workspace-preparation `command_execution` turn item is found by `input ===` this string. |
| 938 | `QUEUED_TURN_START_GRACE_MS` (exported) | `2 * 60 * 1000`: how long automatic settlement waits for a queued turn to start. |
| 939 | `RUNTIME_REQUEST_DELIVERY_FAILED_MESSAGE` | "T3 Code could not confirm that your answer reached the agent. If the run stays stuck, stop it and try again." |
| 1152 | `DELEGATED_RESULT_INLINE_BYTES` | 16,000 bytes. A budget shared by all task results inlined in one completion wake. |
| 1184 | `parentTaskSyncRetry` | Exponential schedule from 1s, each delay capped at 30s, for up to 1 hour. The comment says startup recovery settles whatever is still missed after that. |
| 1568 | `DELEGATED_CHILD_RUN_WINDOW` | 20 runs read by `getDelegatedChildControls`. |
| 1860 | `FRESH_CONTEXT_DETACH_REASON` | "Started a fresh session." |

**Pure helpers (with behaviour).**

- `nextRunOrdinal` (717): `max(run.ordinal) + 1`. Ordinals can skip values, because a queued run moves past newer runs when it starts.
- `wakeWorkStartedAt` (725–762): returns `{}` (a fresh `workStartedAt`) unless the trigger is one of:
  - a notification;
  - a delegated completion;
  - a restart continuation;
  - an agent/MCP message with a `senderThreadId` that is either auto-queued, or immediate from an app-owned subagent's child thread.

  In those cases it inherits `orchestrationV2RunWorkStartedAt` from the most recently started run, breaking ties by ordinal.
- `threadPullRequestLinksEqual` (764).
- `threadHasUnfinishedWork` (687, exported): true if any run is not completed, failed, cancelled, interrupted or rolled_back (queued counts as unfinished), or any runtime request is `pending`. It blocks moving a thread to another project.
- `commandThreadId` (~783–872): picks the thread whose lock and receipt a command uses.
  - Nearly all commands use `command.threadId`.
  - These use `command.parentThreadId`: `delegated_task.request`, `delegated_task.remote.{request,complete,start,stop}`, `delegated_task.wake-policy`, `delegated_task.completion-delivery.{acknowledge,dispose}`, `thread.created.record`.
  - `thread.fork` and `thread.merge_back` use `command.targetThreadId`.
  - `secret_request.record`, `link_request.record`, `feedback_request.record` and `handoff_request.record` use `threadId`.
- `decodeUserInputAnswers` (875): `Record<string, string | string[] | {answers: string[]}>`. The comment says to validate before resolving, because adapters may otherwise coerce unusable answers.
- `pendingThreadTitleGenerationEffect` (886): effect id `effect:${commandId}:thread-title.generate`, request `{type:"thread-title.generate", kind: initial{messageId} | regenerate}`.
- `hasTitleSetBeforeFirstMessage` (904): the title counts as chosen if `titleRenamed`. Otherwise all of these must hold:
  - not a fork;
  - not a side chat;
  - non-empty;
  - not `"New thread"`;
  - not a placeholder title;
  - not equal to the title seed.
- `delegatedTasksStopEffect` (920): id `effect:${commandId}:delegated-tasks.stop`, request `{type:"delegated-tasks.stop", reason?}`.
- `withoutPreparationResult` (942): strips `output`, `exitCode` and `outputIndicatesFailure` from the preparation item.
- `cancelledAppOwnedTask` (950): sets status `cancelled`, `completedAt` and `updatedAt` to now, and `completionDelivery` to `{state:"disposed", observedByRunId:null}`, so the parent agent never gets the result.
- `askedForLinkedMachine` (963): an older link card matches a new link if `requestedAccess` is equal and one of these holds:
  - `environmentId` matches;
  - the URL matches;
  - the normalised (trimmed, lower-cased) hint equals both the linked hint and the linked label.
- `metadataUpdateContinuation` (977): turns `thread.metadata.update.continuation` into an in-transaction `message.dispatch` with `queue_after_active`, `createdBy:"agent"`, `creationSource:"mcp"` (or the handoff form, see above). Comment: a workspace change detaches the session, which can settle the calling run at once, so queuing the follow-up in a later command would let a delegated task report before the follow-up exists.
- `threadCreateInitialMessage` (1008): turns `thread.create.initialMessage` into a same-command `message.dispatch`.
  - Dispatch mode is `start_immediately`, or `defer_start{workspaceStrategy}` when a workspace strategy is given.
  - Comment: a later command would leave the thread committed with no run, and clients would show it idle.
- `mayStartSubagentFollowup` (1030): returns false for scheduled tasks, restart continuations and compaction commands. Notifications qualify unless they are monitor `updated` outcomes. Otherwise it is true for user-created messages, MCP-created messages, and usage-limit continuations.
- `isLiveRun` (1048): `preparing | starting | running`. `waiting` is **not** live: "Waiting runs only drain post-terminal output; their agent turn is over and still needs a wake." `hasLiveRun` is at 960.
- PR-watch helpers (~1056–1481):
  - `withPullRequestWatch`: setting `watch: undefined` moves the old watch into `endedWatch`.
  - `syncedPullRequestWatch`: only the agent sets `until`; a push during a read drops `checksPending`.
  - `withUntil`, `withoutChecksAnswer`.
  - `foldDuplicatesInto` (exported): merges duplicate PR links created before key canonicalisation widened.
  - `legacyPullRequestLink`.
  - `pullRequestSnapshotEndsWatch`: `merged`, or `closed` synced at or after the watch started.
  - `monitorPullRequestStamps`, `isStalePullRequestWatchStamp`, `isStalePullRequestWatchWake`.
  - `currentPullRequestWatchWake`: rebuilds a multi-PR wake from the still-current stamps.
- `delegatedCompletionWakeDetail` (1155): one line per task: `Delegated task "{title}" [{status}] in child thread {id} (…{last 4 of task id})`. It inlines `task.result` while the shared 16,000-byte budget lasts; otherwise it appends "Use task_status with taskId … to read the result."
- `isTerminalDelegatedTaskStatus` (1191): completed, failed, cancelled, interrupted.
- `delegatedTaskTerminalStatus` (1200): maps a run status to a task status. `rolled_back` becomes `cancelled`. Non-terminal statuses (preparing, queued, starting, running, waiting) return null.
- `worktreeSetupPending` (1224): true when the thread has no `worktreePath` and some run is failed or interrupted with `startedAt === null` and `workspacePreparation.type === "worktree"`. A failed worktree setup keeps the queue held, so queued messages cannot start in the project checkout.
- `nextQueuedRun` (1238): the first run in `queuedRunsInDeliveryOrder` with `queueHeld !== true` that is not a PR watch wake awaiting its checks.
- `followsCurrentConversation` (1248): true for delegated completions, `followsThreadSelection === true`, and monitor notifications that are not buffered provider notifications. Such queued runs use the thread's **current** model selection.
- `queuedRunModelSelection` (1267): uses the thread's current model if the message follows the conversation, otherwise `run.modelSelection` frozen at queue time.
- `queueTailModelSelection` (1278): the selection the thread will be on after every queued run starts.
- `instanceDisabledForProject` (1291): a project override first, then the machine-level instance setting.
- `usageLimitHoldsQueue` (1310): takes the latest provider session for the instance and calls `usageLimitBlockedRun`.
  - It holds if the limited run is the latest executed run.
  - With `now` (automatic starts), it also holds while a reported `resetAt` is still in the future, even if another provider ran since.
  - An unknown reset is lifted.
- `queuedRunCancellationEvents` (1483): `run.updated` (cancelled, `queuePosition:null`, `completedAt`), then `run-attempt.updated` (cancelled) if the attempt and root exist, then `node.updated` (cancelled) if the root exists.
- `latestStartedRun` (1526): excludes queued runs and runs cancelled before start.
- `latestStableRun` (1535): the highest-ordinal completed run with a `checkpointId`.
- `runForSourcePoint` (1545): resolves `latest_stable | run | checkpoint` for fork and merge-back.
- `cancelCoversRun` (1581): the cancel covers the run if it is the same run, or if the cancelled run never could be a result (never started, or completed as a monitor acknowledgement) and the given run ran after it.
- `ranSince` (1597), `reportRunsRead` (1602): checks whether a windowed read of child runs is enough to walk back to a report.
- `providerThreadForRun` (1623).
- `providerTurnForRun` (1632): the latest provider turn for `run.activeAttemptId`, falling back to `attempt.providerTurnId`.
- `contextSourcePointForRun` (1651): `{threadId, runId, checkpointId?, providerThreadRef?, providerTurnRef?}`.
- Fork and merge transfer helpers (1673–1728):
  - `pendingForkTransferForThread`;
  - `forkTransferSupersededEvent`: `context-transfer.updated` with status `superseded`, error "Superseded by a fresh session." A pending fork transfer would otherwise bring the parent's context back into a fresh run;
  - `pendingMergeBackTransfersForThread`;
  - `latestContextTransfer`.
- `shouldPrepareLegacyImportHandoff` (1730): `historyOrigin === "v1_import"`, no native history, no completed run, and more than 0 legacy items.
- `appendContextHandoffId` (1744): a set-union append.
- `conversationProviderThread` (1752): the active provider thread, unless it was started by a scheduled fresh run or predates the context boundary. In that case it picks the root provider thread for this app thread with the highest `lastRunOrdinal` that is past the boundary and not scheduled-fresh, falling back to the active one. A first scheduled run whose session was later continued is not treated as scheduled-fresh.
- `dispatchProviderThread` (1807):
  - fresh context or a notification uses the active provider thread;
  - a delegated completion goes back to the parent run's provider thread if that thread does not predate the boundary;
  - otherwise it uses `conversationProviderThread`.
- `providerThreadPredatesBoundary` (1835): `boundary > 0` and (`firstRunOrdinal === null` or `firstRunOrdinal < boundary`).
- `sessionsReleasedByFreshContext` (1846): the active session if it is not stopped or errored and its provider does not support multiple provider threads per session.
- `uniqueSessions` (1862).
- `rootProviderThreadsForProvider` (1868): sorted by `lastRunOrdinal`, then by `updatedAt`, both descending; threads retired by compaction are excluded.
- `isHandoffSourceRun` (1893): completed, failed, interrupted, or cancelled after starting.
- `lastDeliveredRunForProviderThread` (1903).
- `DyingNativeSubagent` type (1918), `nativeSubagentRef` (1926).
- `hasRunningDelegatedTasks` (1933): an app-owned task with a child thread whose work is still active.

### 1.2 Lines 12094–17224 (inside `makeOrchestrator`)

| Lines | Function | Serves / role |
|---|---|---|
| 13080–13169 | `dispatchFeedbackRequestRecord` | `feedback_request.record` |
| 13172–13267 | `dispatchHandoffRequestRecord` | `handoff_request.record` |
| ~13273–13462 | `dispatchLinkRequestRecord` | `link_request.record` |
| 13469–13504 | `closePendingLinkRequests` | helper: cancels waiting link cards |
| ~13506–13976 | `dispatchRuntimeRequestRespond` | `runtime-request.respond` |
| 13983–14035 | `dispatchRuntimeRequestDeliveryFail` | `runtime-request.delivery.fail` |
| 14037–14076 | `dispatchThreadUserInputDismiss` | `thread.user-input.dismiss` |
| ~14078–14404 | `dispatchQueuedMessagePromoteToSteer` | `queued-message.promote-to-steer` |
| 14406–14490 | `dispatchQueuedRunReorder` | `queued-run.reorder` |
| 14492–14550 | `dispatchQueuedRunCancel` | `queued-run.cancel` |
| ~14552–14611 | `dispatchRunOutputSubmit` | `run.output.submit` |
| 14613–14774 | `dispatchQueuedRunEdit` | `queued-run.edit` |
| 14776 | `subagentCount` | helper |
| 14781 | `loadProjectionForCommand` | `getThreadRecords(commandThreadId(command), fields, filter)` |
| 14843–14886 | `preparedRunState` | prepared-run precondition helper |
| 14888–14924 | `dispatchPreparedRunProgress` | `prepared-run.progress` |
| ~14926–15015 | `dispatchPreparedRunRelease` | `prepared-run.release` |
| 15017–15112 | `dispatchPreparedRunFail` | `prepared-run.fail` |
| 15114–15241 | `dispatchPreparedRunRetry` | `prepared-run.retry` |
| 15245–15313 | `endNativeSubagentTrees` | helper |
| 15315–15434 | `settleBackgroundWork` | helper |
| 15436–15460 | `runInterruptReason` | helper |
| ~15464–15664 | `settleInterruptedRun` | helper |
| 15667–15671 | `stopReachedRun` | `projectionStore.hasRunInterruptRequest(threadId, runId)` |
| ~15673–15725 | `markStoppedRun` | helper |
| ~15727–15794 | `disposeStoppedCompletionCohort` | helper (delegation) |
| ~15796–15947 | `holdStoppedThread` | helper |
| 15949–15997 | `dispatchInterruptUnresponsive` | `thread.interrupt.unresponsive` |
| ~15999–16144 | `dispatchBackgroundWorkSettle` | `thread.background-work.settle` |
| 16146–16263 | `dispatchSubagentStop` | `subagent.stop` |
| ~16265–16746 | `dispatchRunInterrupt` | `run.interrupt` |
| ~16749–16792 | `writeAppOwnedTask` | helper (delegation) |
| 16794–16885 | `cancelIdleOrphans` | helper (delegation) |
| 16888–16955 | `stopRunForQueuedCommand` | helper |
| ~16957–17091 | `dispatchThreadStop` | `thread.stop` |
| ~17093–17359 | `dispatchCheckpointRollback` | `checkpoint.rollback` |
| 17361–17396 | `dispatchCheckpointRollbackFail` | `checkpoint.rollback.fail` |
| 17402–17412 | `appOwnedSubagentParentThreadId` | delegation |
| 17414–17421 | `getRestartContinuation`, `isPendingRestartContinuation`, `awaitsRestartContinuation` | outbox probe |
| ~17423–17466 | `childAwaitsRestartContinuation` | delegation |
| 17468–17647 | `planDelegatedCompletionDelivery` | delegation |
| ~17651–17704 | `releaseFinishedDelegateSessions` | delegation |
| ~17706–17755 | `readAllDelegatedChildControls`, `readDelegatedChildControls` | delegation |
| ~17761–18094 | `finalizeAppOwnedSubagentTask` | delegation |
| 18097–18103 | `progressAfterTurn` | delegation |
| ~18105–18228 | `finalizeAppOwnedSubagent` | delegation |
| ~18335–18514 | `finalizeDelegatedCompletionDelivery` | delegation |
| 18520–18549 | `readNotificationAcceptance` | helper |
| ~18551–18605 | `dispatchNotificationAccepted` | `notification.delivery.accept` |
| 18607 | `dispatchUnsupported` | fails with `OrchestratorDispatchError` and no cause |

Helpers called from this range but defined elsewhere (I located them by grep and did not read their bodies):

| Line | Helper |
|---|---|
| 1953 | `nextTurnItemOrdinal` |
| 2004 | `goalDriverFor` |
| 2018 | `ensureGoalCommandSupported` |
| 2045 | `mapDispatchError` |
| 2375 | `writeSystemEvents` |
| 2386 | `completionDeliveryRun` |
| 2478 | `offerDelegatedCompletionDelivery` |
| 2573 | `acceptDelegatedCompletionDelivery` |
| 2670 | `emitQueuedRunCancellation` |
| 4708 | `disposeDelegatedCompletionCohort` |
| 7164 | `turnStartedModes` (read) |
| 7175 | `limitForbidsParkedSteer` (read) |
| 7186 | `refuseAboveDispatchModeLimit` |
| 7608 | `ensureSteeringMessage` |
| 7636 | `dismissPendingSecretRequests` |
| 7675 | `dispatchSteerIntoRun` |
| 8536 | `refuseMovedThread` |
| 11858 | `recordSubagentFollowup` |

`turnStartedModes` (7164) returns the active attempt's `startedModes`, defaulting to `{runtimeMode:"full-access", interactionMode:"default"}`.

`limitForbidsParkedSteer` (7175) is true when the caller's `DispatchModeLimit`, narrowed to the runtime ceiling, would refuse a full-access/default turn. Its comment: a parked steer is delivered later by the server, without the caller's limit, into a turn whose modes are not recorded yet, so only a caller allowed any turn may park or rewrite one.

---

## 2. Handlers in detail

### 2.1 Agent-requested cards: feedback, handoff, link (~13080–13462)

All three are internal commands that upsert one turn item ("card") on a run.

**Common rules for feedback (13080) and handoff (13172).**
- Reads `getThreadRecords(threadId, ["runs","nodes","turnItems","attempts","providerTurns"], {turnItemTypes:[<card type>], messageRoles:[]})`.
- Rejects when the existing item with `command.turnItemId` has a different type or a different `runId` ("is not a feedback report of run …" / "is not a move request of run …").
- **Immutability.** If the existing card's status is no longer `pending`, the command returns silently ("A decided card stays decided, so a late close cannot reopen or relabel it"). Exception: handoff with `handoffStatus === "declined"` on an answered card fails with "This request to move the thread was already answered." (13206).
- An existing card plus a `pending` command is a silent no-op.
- Rejects when the run does not exist.
- **Only a new card** must have `run.rootNodeId === command.nodeId`. A steering restart can replace the root before the user answers, and the answer must still close the card (13119, 13213).
- Emits one `turn-item.updated`:
  - keeps the existing `nodeId`, `providerThreadId`, `providerTurnId`, `ordinal` and `startedAt`;
  - a new card gets `providerTurnForRun(...)?.id ?? null` and `nextTurnItemOrdinal`;
  - status: pending → `waiting`; feedback `sent` / handoff `accepted` → `completed`; otherwise `cancelled`;
  - `completedAt` is null while pending.
- Titles: feedback "Feedback for the T3 team"; handoff "Move this thread".
- Feedback payload: `preview`, optional `conversationTrace` ("An answered card keeps only what was sent"), `feedbackStatus`.
- Handoff payload: optional `environmentId`, `label`, `projectId`, `continuationPrompt`, `acceptedEnvironmentId`, `acceptedLabel`, plus `handoffStatus`.

**`link_request.record` (~13273–13462).** The pairing code never passes through orchestration.
- Reads `projectionStore.getRunCardRecords(threadId, runId, nodeId, "link_request")`.
- Rejects when:
  - the run is not found;
  - the existing item is not a link_request;
  - the existing item belongs to another run;
  - the card is new and the node is not the run's root;
  - the card is new and the run is not `isActiveRun`, or Stop already reached it (`stopReachedRun`): "Run … is not active."
- `unchanged`: the card exists and is either already decided, or the command is `pending`. A request is answered once, and a retry finds its card as it was asked; either way the card is recorded unchanged.
- The new item is the command fields minus `type`, `commandId`, `turnItemId`, `answeringTurnItemIds` and `wake`.
  - It keeps the existing node, provider thread and provider turn on update.
  - Status: pending → `waiting`, `linked` → `completed`, `failed` → `failed`, otherwise `cancelled`.
  - Title: `label ?? url ?? "Link an environment"`.
- If `linked`, the card changed, and the thread is snoozed: emit `thread.unsnoozed` (snoozedUntil and snoozedAt set to null).
- Emits the card's `turn-item.updated`.
- If `linked` and the card changed: older pending link cards (lower ordinal, not in `answeringTurnItemIds`) that `askedForLinkedMachine` get `status:"cancelled", linkStatus:"cancelled"`. They end without waking anyone, because the agent hears about this link.
- **Wake.** If `wake` is set, the card changed, and the thread is neither archived nor deleted, it calls `dispatchMessage` **inline in the same transaction** with `{messageId: wake.messageId, text, notification, attachments:[], dispatchMode:{type:"queue_after_active"}, createdBy:"agent", creationSource:"server"}`.

**`closePendingLinkRequests` (13469).** Loads waiting `link_request` items and marks the pending ones cancelled. Nobody is woken. Called by `holdStoppedThread`. Its comment says stopping, settling or archiving all use it.

### 2.2 `runtime-request.respond` (~13506–13976): approvals and questions

Reads `projectionStore.getRuntimeResponseContext(threadId, requestId)` → `{request, node, item, session}`.

**Rejections, in order.**
1. Request not found.
2. `status !== "pending"`: "Runtime request … is {status}."
3. `responseCapability.type === "not_resumable"`: the capability's `reason` becomes the cause.
4. Feedback is present and any of these holds: capability not `live`, `!supportsFeedback`, `kind === "user_input"`, `decision !== "decline"`, or blank feedback. Cause: "Feedback requires a live approval that supports it and a decline decision."
5. With a live capability and a non-undefined `DispatchModeLimit`: `refuseAboveDispatchModeLimit` against `turnStartedModes` of the run owning the request node. The answer goes into the turn that asked, which keeps the modes it started with.
6. Live capability but no session row: "Provider session … was not found."
7. For `user_input`, answers are decoded with `decodeUserInputAnswers` and `{answers:[…]}` is flattened to an array.
7b. `acceptAlways` for a project-scoped option without `CanRememberProjectApproval`.
8. Live capability with a `user_input_request` card: any answer key that is not a question id is rejected with `No question has the id "…". Key each answer by a question id.` Adapters forward keys verbatim, so an unknown key would be silently lost.
9. **Message capability, not cancelled** (~13633–13714):
   - The card must be a `user_input_request` ("The question for this request was not found.").
   - `refuseMovedThread(command, thread.handoff)`.
   - `serverSettings.getSettings` (I/O): the provider (the answer's `modelSelection` instance, when used) must be enabled for the project ("The provider for this project is disabled.").
   - Every answer entry must be keyed to a question or be a valid answer ("Answer each question before sending.").
   - Per question:
     - an optional multiSelect answered with `[]` becomes `"{question}\nNone selected"`;
     - an unanswered question with no attachments is skipped if `required === false`, otherwise rejected;
     - attachments only gives `"{question}"`;
     - otherwise `"{question}\n{answer}"`, chosen values replaced by their option labels, joined by ', ' and trimmed.
   - No replies at all: "Enter an answer before sending."

`resolvedNodeStatus` is `cancelled` for decline or cancel, otherwise `completed`.

**Events, in order.**
1. If feedback, or a live answer with replies and a `command.createdBy`: `message.updated` with id **`approval-feedback:${requestId}`** (feedback: `createdBy:"user"`, `creationSource:"server"`) or **`async-answer:${requestId}`** (answer: the responder's `createdBy`/`creationSource`), role user. Then a `turn-item.updated` of type `user_message` with id `idAllocator.derive.userTurnItem({messageId})`, `inputIntent:"steer"`, ordinal from `getNextTurnItemOrdinal`. This records the reply for every client without dispatching a prompt to the parent agent.
2. `runtime-request.updated`: status `resolved`, `resolvedAt`, plus optional decision, feedback and answers. Carries the driver and instance from the session.
3. `node.updated` for the request node, with `resolvedNodeStatus` and `completedAt`.
4. The card's `turn-item.updated`. A `user_input_request` with answers gets `questionAnswer: {requestId, answers, attachmentsByQuestionId, questionTextById}`.

**Follow-up by capability.**
- **Message capability.** Cancelled → stop. Otherwise:
  - Dispatch mode defaults to `queue_after_active`.
  - Read `getRunningTurnContext`. If there is an active run, provider turn and session, **probe the live session** (`providerSessions.get`). If `capabilities.turns.supportsActiveSteering`, use `steer_active` targeting the active run.
  - Build `message.dispatch` with id **`async-answer:${requestId}`**: text is the replies joined with blank lines, attachments are all question attachments flattened, `createdBy:"user"`, `creationSource` = the person's client (else `server`), plus the answer's model when used.
  - Call `dispatchMessage(…, {preserveQueueHold: true})`, then `recordSubagentFollowup`.
- **No live session id** → done.
- **Live, `user_input`, completed:** emit `thread.unsnoozed` if the thread is snoozed.
- **Live:** enqueue effect `effect:${commandId}:runtime-request.respond:${requestId}`, request `{type:"runtime-request.respond", providerSessionId, requestId, decision?, feedback?, answers?}`.

### 2.3 `runtime-request.delivery.fail` (13983)

Respond resolves the request before delivery, and a failed delivery cannot tell whether the provider is still waiting. So the answer stays recorded and the timeline shows the failure.

- Deleted thread or missing node → no-op.
- Emits an `error` turn item with id **`turn-item:runtime-request-delivery-failure:${requestId}`**, title "Answer delivery not confirmed", failure `{class:"transport_error", message: RUNTIME_REQUEST_DELIVERY_FAILED_MESSAGE, code:null, retryable:null}`.

### 2.4 `thread.user-input.dismiss` (14037)

- The request must exist and be pending ("This question has already been answered.").
- It must be `kind === "user_input"` with capability `message` ("This question needs an answer. Answer it or stop the turn.").
- Then it calls respond with `decision:"cancel"`.

### 2.5 `queued-message.promote-to-steer` (~14078–14404)

Loads runs, nodes, attempts, messages, providerThreads, providerTurns, providerSessions, turnItems, runtimeRequests and subagents, filtered to `user_message` items, user messages, and `omitSettledLeafNodes`.

**Rejections.**
- The thread is archived or deleted.
- The run is not `queued`.
- The queued run is missing its root node, attempt or message.
- The message has a `delegatedCompletion` or `notification` ("Automatic completion deliveries cannot be promoted to Steer.").
- `unattended` and a goal command, a slash command or `!unattendedSteerAllowed(...)`, or later a command or own-turn message: "The current turn can't take this message as is, so it stays queued."

`unattendedSteerAllowed` (CommandPolicy.ts): the target is `running` with a running provider turn, its message is not maintenance, no pending request, no held queued run, the session steers without interrupting tools (and accepts attachments if any), and the model selection is unchanged.

**Setup.** `modelSelection = queuedRunModelSelection(...)`. A goal command is the message's `parseGoalCommand` result, but only when `goalDriverFor(instanceId)` is defined; a scheduled delivery steers on the thread's current pick, so /goal must suit that provider. `target` is the run named by `command.targetRunId`.

**Branches, in order.**
1. **The target's message is a compaction command** ("A compacting turn cannot take steering input"):
   - `ensureGoalCommandSupported` if it is a goal command;
   - emit `run.updated` with `queuePosition: 1`;
   - `stopRunForQueuedCommand` with `targetRunId` set only if the target is live and not yet stopped. Reason: "Skipped compaction to send a queued message".
2. `freshContext === true` → reject: "A message that starts a fresh session can't steer the current turn."
3. `outputSchema !== undefined` → reject: "A message that asks for a result can't steer the current turn."
4. **A command, or a message that needs its own turn.** `isCommand` is a goal command or `isSlashCommand`. `needsOwnTurn` applies only to a non-command with a live target: it is a **live adapter probe**, `adapter.needsOwnTurn?.({text, providerThreadId})`, and any error becomes false. "The agent would decline this steer and queue it again, so it runs next like a command."
   - `stops` holds when it is a goal command, the target is live, `goalCommandStopsActiveRun(goal, providerThread.goal?.status)` holds, the target message is not a native maintenance command, and the target is not yet stopped.
   - If the run would not stop the target and is already first among non-automatic queued runs → reject: "Commands can't be sent into a running turn; it will run next." or "Skills can't join a running turn; this message will run when the turn ends."
   - Otherwise emit `queuePosition: 1`, then `stopRunForQueuedCommand` with reason "Stopped to apply /goal".
5. **Park.** The target is `preparing` or `starting`, or `running` with no provider turn `running` for its active attempt, and the target is not stopped:
   - reject if `limitForbidsParkedSteer`: "The current turn is not running yet. Try again once it is.";
   - `ensureSteeringMessage`;
   - `adapter.getCapabilities()`;
   - `commandPolicy.decideSteeringExecution`;
   - emit `run.updated` with `steerWhenReadyRunId: target.id`.
6. **Steer now.** Emit the queued run, attempt and node as `cancelled` (`queuePosition:null`), then `dispatchSteerIntoRun` with:
   - `modelSelection`, `targetRunId`, `messageId`, text, attachments, optional context;
   - `createdBy`, `creationSource`;
   - optional `scheduledTaskId`, `senderThreadId`, `linkedSender`, `idleCompaction`;
   - `forceRestart:false`.

### 2.6 `queued-run.reorder` (14406)

- Rejects: the run is not queued; it is an automatic completion delivery ("cannot be reordered"); `beforeRunId` is an automatic run ("cannot be reordered ahead of automatic completion delivery"); `beforeRunId` is not queued.
- New order: `[...automaticRuns, ...withoutMoving[0..beforeIndex], moving, ...rest]`. `beforeRunId === null` means the end.
- Emits `run.updated` with `queuePosition = index + 1` only for rows whose position changed.

### 2.7 `queued-run.cancel` (14492)

Signature `(command, events, disposes: "wake" | "cohort" = "wake")`. The comment says settling disposes a cancelled wake's whole cohort, so a sibling's late result cannot unsettle it.

- Rejects if the run is not queued.
- If the message is a delegated completion: `disposeDelegatedCompletionCohort` with `disposition:"disposed"` and `cancelQueuedDelivery:false`. With `disposes === "wake"` it also passes `interruptedWakeTaskIds`.
- `emitQueuedRunCancellation`.
- A guest message: `guestShareAfterCancelledSend`, and `thread.guest-share-updated` if the share changed.

### 2.8 `run.output.submit` (14552)

- Rejects:
  - a deleted or archived thread;
  - the run has no `outputSchema` ("was not asked for a result");
  - the run is not active and does not owe output. It owes output when it is `completed` with `output === undefined`: a turn that completed without its result still owes it, and a later turn may give it;
  - `stopReachedRun`: "was stopped and takes no result". A stopped run stays active until its provider settles.
- Emits `run.output-submitted` with payload `{runId, output:{value, submittedAt: ISO}}`.

### 2.9 `queued-run.edit` (14613)

- Rejects:
  - blank text;
  - the run is not queued;
  - no message;
  - an automatic delivery ("cannot be edited");
  - a guest message ("A guest's message cannot be edited. Cancel it instead.");
  - `ensureGoalCommandSupported` fails;
  - `outputRequestProblem(outputSchema, {text, attachments})`.
- A `modelSelection` in the command updates the run's `modelSelection` and `providerInstanceId`, and removes `followsThreadSelection` from the message (pinning it).
- `steerWhenReadyRunId` is dropped if the new text is a slash command or `limitForbidsParkedSteer`.
- Emits `run.updated` (only if the run changed), `message.updated` (`withoutGuestAttribution`, new text, attachments and context), and the `user_message` turn item update.
- Dropped attachment ids produce effect `effect:${commandId}:attachment.cleanup` with `{type:"attachment.cleanup", attachmentIds, skipReferenced:true}`. Thread deletion only cleans files the thread still references.

### 2.10 Prepared runs (~14843–15241)

`preparedRunState` returns null unless all of these exist: the run, its active attempt, its root node, its provider thread, and the `command_execution` item for the run with `input === "Preparing workspace"`. The run status must be `preparing`, or `failed`/`interrupted` for `retry`. The rejection text is "Run … is not awaiting workspace preparation."

- **progress** (14888): retitles the item "Preparing worktree" (phase `worktree`) or "Starting setup script".
- **release** (14926):
  - `resolveCheckpointCwd(thread, modelSelection)` (runtime policy without workspace grants);
  - **`checkpointService.prepareRootRunScope({threadId, runId, rootNodeId, providerThreadId, cwd, createdAt})`**, with `cwd = policy.cwd ?? thread.worktreePath ?? process.cwd()`. This is I/O in the decision;
  - emits `checkpoint-scope.created`, `node.updated` (`checkpointScopeId`), the item `completed` ("Workspace ready", output "Workspace preparation completed.", exitCode 0), and `run.updated` with status `starting`;
  - enqueues **`effect:${commandId}:provider-turn.start:${runId}`** `{type:"provider-turn.start", runId}`.
- **fail** (15017): attempt → failed, node → failed, item → failed ("Workspace preparation failed", output = failure message, exitCode 1). Adds an `error` item with id `idAllocator.derive.turnItemFromProviderItem({driver, nativeItemId:"workspace-preparation-failure:${runId}"})` and failure code `ORCHESTRATION_V2_WORKSPACE_PREPARATION_FAILURE_CODE`. Then run → failed.
- **retry** (15114):
  - Rejects if `WorktreeSetupTracker.WorkspaceRetryStopped` ("Workspace preparation retry was stopped.").
  - Raises `OrchestratorThreadMovedError` if the handoff is departing or departed.
  - Eligibility. The run has `workspacePreparation`, and:
    - an interrupted run needs type `worktree`, `startedAt === null`, and the preparation item `interrupted`;
    - a failed run needs a failed `error` item with the preparation failure code.
  - The thread must not be archived or deleted. Otherwise: "has no workspace preparation to retry."
  - Rejects if another run `isActiveRun`.
  - Emits:
    - the failure item → `cancelled`;
    - for an interrupted run, `run_interrupt_request`/`run_interrupt_result` items → `cancelled`. Retry reuses the run, so an earlier Stop must stop applying to it;
    - the preparation item reset to `running` with its result fields stripped;
    - attempt → `pending`, node → `pending`, run → `preparing` (`completedAt:null`).
  - If this run is `latestExecutedRun`, every queued run with `queueHeld === true` gets `queueHeld:false`. A later run's hold stays.

### 2.11 Interrupt and stop helpers

**`endNativeSubagentTrees` (15245).** Breadth-first over dying native subagents:
- `endOrphanedNativeSubagent` (status `interrupted`);
- for provider-native subagents with an unseen child thread, load the child's runless pending, running or waiting items (missing thread → skip);
- `endRunlessRootTurns`;
- enqueue nested `subagent` items and native subagents with `runId === null`.

**`settleBackgroundWork` (15315)**, input `stoppedProviderThreadId` and `throughRunOrdinal`.
- For each `pendingBackgroundTurnItems` item with run ordinal ≤ `throughRunOrdinal`:
  - skip it if it is on another provider thread whose session is **live** (`providerSessions.get`, memoised per provider thread);
  - otherwise emit it as `interrupted`;
  - if it is a `subagent` item, run `endNativeSubagentTrees` ("A native subagent died with the process too").
- For each provider thread with `pendingBackgroundTasks`:
  - on the stopped thread, keep it if `stillReportsBackgroundWork`, which calls the live session's `hasPendingBackgroundWorkForThread`. **A probe failure counts as true.** A refused newer start can take ownership and reject the stopped turn's roster clear;
  - on another thread, keep it if its session is live;
  - otherwise emit `provider-thread.updated` with `pendingBackgroundTasks: []`, and status `active` → `idle` when `lastRunOrdinal ≤ throughRunOrdinal`.

**`runInterruptReason` (15436).** The latest `run_interrupt_request.message` for the run among pending events, else from the store (completed items).

**`settleInterruptedRun` (15464).** For when a successful Stop has no terminal event to ingest: the session or native turn already died, or its final write failed because storage filled.
- Preconditions: the attempt, run and root node exist; `run.activeAttemptId === attempt.id`; `run.status === "running"`; `attempt.status !== "pending"`. Otherwise no-op.
- Emits:
  - `provider-turn.updated` → `interrupted` if the turn is running;
  - `run-attempt.updated` → `interrupted` only if the attempt is `running`. An attempt that already ended keeps its status;
  - `provider-thread.updated` → `idle` if the thread is active and `lastRunOrdinal === run.ordinal`;
  - every streaming message of the run → `streaming:false`.
- `RunExecutionService.cascadeTerminalizeRunOwnedSubagents` with status `interrupted` over:
  - non-app-owned subagents of the run;
  - the run's nodes excluding app-owned task nodes;
  - assistant_message and reasoning items;
  - waiting `approval_request`/`user_input_request` cards loaded separately.
- Pending runtime requests on the run's nodes → `cancelled`, `resolvedAt`, `responseCapability: {type:"not_resumable", reason:"The run was interrupted."}`.
- The interrupt result item via `makeInterruptResultTurnItem`, with reason from `command.reason` (background-work.settle only) or `runInterruptReason`.
- `run.updated` → `interrupted`, with **`delegatedCompletion` removed**.
- If the root node has a `checkpointScopeId`: effect **`effect:checkpoint.capture:${runId}`**, commandId **`command:effect:checkpoint.capture:${runId}`**, `{type:"checkpoint.capture", runId, scopeId}`.

**`stopReachedRun` (15667).** "Late tool calls and restart continuations must not outlive Stop." True if any `run_interrupt_request` exists for the run.

**`markStoppedRun` (15673).** Skipped if the run has no root or provider thread, or a request item is already pending in `events` or stored. Otherwise emits a `run_interrupt_request` item with id `idAllocator.derive.runSignalTurnItem({runId, signal:"interrupt-request"})`, status `completed`, title "Interrupt requested", `message: command.reason ?? RUN_STOPPED_BY_USER_REASON`.

**`disposeStoppedCompletionCohort` (15727).**
- Loads the parent run from the projection or the store. No-op if it has no `delegatedCompletion` and no app-owned task.
- Loads the run's unsettled subagents, the delivery message, the wake run, and the wake's node and attempt if it is queued.
- Builds a projection from `emptyProjection` plus those, applies this thread's pending events with `applyToProjection`, and calls `disposeDelegatedCompletionCohort` with `disposition:"stopped"`. "Stop can clear an existing delivery or cancel its wake. It never reserves a new one."

**`holdStoppedThread` (15796).**
1. **Limit recovery.** If the latest executed run failed and its root failure is `usage_limit` with a finite `resetAt` that differs from the current recovery, recovery becomes `{runId, resetAt, autoResume:false, snooze:false}`. If the recovery changed or had `autoResume`, emit `thread.metadata-updated` with `limitRecovery: {...recovery, autoResume:false, requestId: commandId}`.
2. **Restart continuations.** For each run that is `cancelled`, or `failed` with `restartContinuationOfRunId`, and still `awaitsRestartContinuation` (outbox probe): `markStoppedRun`. A resumed queue can have a lower ordinal than a pending continuation source.
3. **Queued runs.** If the message is a buffered provider notification, call `dispatchQueuedRunCancel` inline. If it is already held, skip it. Otherwise emit `queueHeld:true`.
4. **Pull requests.** If any PR link has a watch, emit `thread.pull-request-synced` with every watch ended (`withPullRequestWatch(link, undefined)`).
5. **Cohorts.** Collect cohort run ids: the input list, runs with a `delegatedCompletion.delivery`, and runs of app-owned tasks whose delivery is not acknowledged, delivered or disposed. Then `disposeStoppedCompletionCohort` each, sequentially: "Each disposal reads the events the ones before it wrote."
6. `closePendingLinkRequests`.

### 2.12 `thread.interrupt.unresponsive` (15949)

- Finds the run whose active attempt owns the given provider turn. A settled run still counts, because Stop may have targeted its background work.
- No-op if a `run_interrupt_result` exists ("A provider that stopped late already wrote the result; it needs no Force stop"), if there is no request item, or if `unresponsiveAt` is already set.
- Otherwise emits the request item with `unresponsiveAt: now`.

### 2.13 `thread.background-work.settle` (15999)

Loads subagents, providerThreads, and open (pending, running, waiting) command_execution, dynamic_tool, subagent, assistant_message and reasoning items.

- **With `command.subagent`:**
  - no-op unless the subagent is `provider_native`, is pending, running or waiting, and did not start after `stoppedAt`;
  - `endOrphanedNativeSubagent` with the outcome's result, status and `completedAt`;
  - if it has a child thread, `endRunlessRootTurns` there (missing thread → skip).
- **Otherwise:**
  - provider turn → attempt → run, loaded via `stopRunIds` (attempt run plus runs of open items). No-op if anything is missing, or if the run is live on another attempt;
  - if the run is `running`: load its assistant messages, unsettled nodes and pending requests, then `settleInterruptedRun`;
  - if any other run is live → stop ("A new turn may have started since Stop; its work is not this Stop's");
  - otherwise load the subagent nodes and run `settleBackgroundWork` with `stoppedProviderThreadId = command.providerThreadId` and `throughRunOrdinal = stoppedRun.ordinal`.

### 2.14 `subagent.stop` (16146)

- **App-owned task with a child thread and `task.runId === command.runId`.**
  - Loads the child's runs (missing → null).
  - If the task is active and the child is bound to it (`forkedFrom.type === "node"` with `nodeId === task.id`, or a child run with `delegatedTaskId === task.id`), it is a no-op: bound runs keep their settlement path because results may still arrive, and the client's next child stop interrupts the run.
  - Otherwise `writeAppOwnedTask` with `cancelledAppOwnedTask` if active, or the unchanged task if already ended ("Rewrite ended tasks so clients with stale copies see them end").
- **Native task.** Requires `provider_native`, `driver === "claudeAgent"`, `nativeTaskRef.strength === "strong"`, a non-null `nativeId`, and a matching run. Otherwise: "The requested native subagent cannot be stopped on this run."
  - Not pending, running or waiting → no-op.
  - Needs the run's provider thread with a session, a provider turn on it, and a matching driver and instance ("has no owning provider session").
  - Emits `subagent.updated` (only `updatedAt` changes).
  - Effect `effect:${commandId}:subagent.stop:${subagentId}`: `{type:"provider-turn.interrupt", providerSessionId, providerThreadId, providerTurnId, subagent:{id, nativeTaskId}}`.

### 2.15 `run.interrupt` (~16265–16746)

**Loads.**
- Open command_execution, dynamic_tool, subagent, assistant_message and reasoning items.
- Runs, providerThreads, attempts, subagents and pending runtimeRequests, via `stopRunIds: [runId, ...runIds of open items]`. Still-open work can belong to an earlier run than the one Stop targets.
- The root node.

Rejects if the run, root node or provider thread is missing ("is not interruptible").

**Derived values.**
- `providerTurns`: loaded for the active attempt and all attempts of the run.
- `hasBackgroundWork`: the run is the latest non-queued run, and `derivePendingBackgroundWork(...)` is non-empty.
- `providerTurn`: the latest turn for the active attempt where the run is running, the turn is running, or there is background work. Otherwise, if there is background work, the latest provider turn on the provider thread (`latestProviderTurnOnly`). A failed start has no provider turn, but background work still belongs to the provider thread.
- `completionCohortRunId`: the run's message `delegatedCompletion.parentRunId`, or `run.id`.
- `stopRemainingWork()`:
  - `holdQueue === true` → `holdStoppedThread(cohortRunIds: [completionCohortRunId])`;
  - otherwise, for each id in `{completionCohortRunId, run.id}`, `disposeStoppedCompletionCohort`, passing `interruptedWakeTaskIds` for the wake's parent;
  - then, in both cases, `dismissPendingSecretRequests`.
- `interruptRequestItem`: id `runSignalTurnItem({runId, signal:"interrupt-request"})`, status `completed`, title "Interrupt requested", message `reason ?? RUN_STOPPED_BY_USER_REASON`, `providerTurnId` = the turn's id or null.
- `otherProviderInterrupts` (when `hasBackgroundWork || holdQueue`): for the pending background items, pick each **other** provider thread's latest background provider turn, by run ordinal. Native subagent items name the child thread but the parent turn, and interrupting the parent turn reaches the subagent. Each one is pushed only if its owner session is **live**: effect `effect:${commandId}:provider-turn.interrupt:${turnId}`.

**Four paths.**

- **(a) No provider turn, and the run is `preparing`, `starting` or `running`.**
  1. Reject if there is no active attempt ("has no active attempt to interrupt").
  2. Emit the request item, then the result item: id `runSignalTurnItem({signal:"interrupt-result"})`, `parentItemId` = the request, `ordinal` = request + 1, status `interrupted`, message "Run interrupted before provider start".
  3. A running preparation item → `interrupted` ("Workspace preparation interrupted", output = reason or "Interrupted before provider start").
  4. Attempt, node and run → `interrupted`.
  5. A superseded turn of this run that is still `running` (a pending restart; "Stop cancels a pending restart, so it must end the turn that restart could not stop") gets an interrupt effect if its session is live, deduplicated by id.
  6. `stopRemainingWork()`.
  7. Effects: the other interrupts, plus the checkpoint capture (same id format as `settleInterruptedRun`) if the root has a scope.
  8. **Return `{effectTypes:["provider-turn.start","provider-turn.restart"], reason:"Run … was interrupted before its provider turn started."}`.** `dispatchOnce` (18625) carries this as `cancelUnsettledEffects`, which cancels those pending outbox effects. A run stopped before its provider started also abandons that start.
- **(b) No provider turn otherwise.** If `allowAlreadySettled` is set and there is no background work, the run is not active, and it is not queued, return (Force stop picked a run that settled meanwhile). Otherwise reject: "is not interruptible".
- **(c) Provider turn, but no live session** (`providerSessions.get` returns none; errors become `OrchestratorProviderAdapterError`):
  - emit the request item;
  - `stopRemainingWork()`;
  - `settleInterruptedRun` for the turn's attempt's run (with nodes and messages loaded);
  - `settleBackgroundWork` with `throughRunOrdinal = run.ordinal`;
  - append `otherProviderInterrupts`;
  - return the steer-effect cancellation.
- **(d) Live session.**
  - Reject if the provider thread has no session id.
  - `commandPolicy.ensureInterrupt` against the **live** session capabilities.
  - Emit the request item.
  - `stopRemainingWork()`.
  - Effect `effect:${commandId}:provider-turn.interrupt:${turnId}` `{providerSessionId, providerThreadId, providerTurnId}` plus the others.
  - The run stays `running` until the provider reports; that transition is outside this range.

### 2.16 Delegation helpers used by Stop

- **`writeAppOwnedTask` (16749).** Emits `subagent.updated` with the task, `node.updated` with the task status and `completedAt`, and every `subagent` turn item for the task.
- **`cancelIdleOrphans` (16794).** For each app-owned, active task with a child thread, using the latest pending `subagent.updated` copy:
  - load the child (missing → skip);
  - skip unless the child's lineage parent is this thread with relationship `subagent`, and the child is **not** bound to the task;
  - the child is idle when it has no queued or active run, no active provider thread or pending background tasks, no pending requests, no open tool or subagent items, and no run awaiting a restart continuation;
  - an idle child's task is written as `cancelledAppOwnedTask`. "Stop can cancel an idle orphan without guessing which completed run owned its result."
- **`stopRunForQueuedCommand` (16888).** Renumbers the other non-automatic queued runs from position 2. Given a target, it runs `dispatchRunInterrupt` into **fresh Refs**.
  - On failure: log a warning, return undefined, and keep none of its events. The queued command then waits for the turn to end.
  - On success: merge the events and effects, and return the interrupt's value, which may carry `cancelUnsettledEffects`.

### 2.17 `thread.stop` (16957)

1. Load open command_execution, dynamic_tool and subagent items, plus runs, providerThreads and subagents via `stopRunIds`. A deleted thread → return.
2. `stopDelegatedTasks` enqueues `delegatedTasksStopEffect`, unless `stopDelegatedTasks === false` or there is no app-owned task with a child thread or `remoteChild`. It is appended **last**: queued after the interrupt, since a thread's effects run in order.
3. Target: the latest `preparing`/`starting`/`running` run, else the latest non-queued run if `derivePendingBackgroundWork` is non-empty.
4. With a target: `dispatchRunInterrupt({..., holdQueue:true, reason?})` into fresh Refs. On success: merge, `cancelIdleOrphans`, `stopDelegatedTasks`, and return the interrupt value. On failure: log a warning and fall through.
5. Fallback:
   - `markStoppedRun` on the target and on `latestExecutedRun` if that run is not live, so a late tool call from their agent starts nothing (a non-target run with no restart continuation pending gets `cleanup: true`);
   - with no target, find stale native subagents (`provider_native`, has a run, active, but no live `subagent` item; "Record and item are written together, so an active record without a live item lost its end") and run `endNativeSubagentTrees`;
   - `holdStoppedThread(cohortRunIds: [])`;
   - `cancelIdleOrphans`;
   - `stopDelegatedTasks`.

### 2.18 `checkpoint.rollback` (17093)

**Rejections, in order.**
1. The thread is deleted, or archived.
2. No active provider thread ("No active provider thread exists for rollback."), or it has no session.
3. `adapter.getCapabilities()` for the thread's model instance, then `commandPolicy.ensureRollback`.
4. The checkpoint is not found.
5. An **intermediate baseline** (`isIntermediateCheckpointBaseline`):
   - requires `restoreFiles === false` ("The preceding run has no file checkpoint. Rewind the conversation and keep file changes.");
   - `getCheckpointRollbackContext(...).rewindHandoff.delivery.status` must be `inline` ("The provider conversation cannot be restored to the start of this handoff.").
6. `targetOrdinal = appRunOrdinal ?? ordinalWithinScope`.
7. `taskFolderStore.findContaining(worktreePath)` (I/O), unless `restoreFiles === false` or there is no worktree. `restoresRepositories` means a task folder that is not itself a worktree, with some repository scope that has a `repositoryRewindCheckpoint` at the target ordinal.
8. The status must be `ready`, or `error` with `restoreFiles === false`, or `missing` with (`restoreFiles === false` or `restoresRepositories`). Otherwise: "is {status} and cannot be restored."
9. The scope must exist and must equal `command.scopeId`.
10. A repository scope (`typeof repositoryPath === "string"`) is rejected: "roll back to the thread's own checkpoint instead".
11. A file restore requires `isCheckpointRestoreIsolated(thread, scope, taskFolder, {projects, path, fileSystem, projections})` (filesystem I/O). Otherwise the cause is `SHARED_WORKSPACE_RESTORE_MESSAGE`.
12. A non-baseline with `targetOrdinal > 0` needs a run with that ordinal that is not rolled_back and has a provider turn, and that turn must be on the active provider thread.

**Emits.** `thread.metadata-updated` with `rollbackRequestId = commandId`, `rollbackFailure:null`, `rollbackUnrestored:null`. Then `checkpoint.rollback-requested` with `{scopeId, checkpointId, requestedAt}`.

**Effect.** `effect:${commandId}:provider-thread.rollback:${providerThreadId}:${checkpointId}` `{type:"provider-thread.rollback", restoreFiles?, providerThreadId, checkpointId, scopeId}`.

### 2.19 `checkpoint.rollback.fail` (17361)

A deleted thread is a no-op. The command must match `rollbackRequestId` ("is no longer the thread's current rollback"). Emits `thread.metadata-updated` with `rollbackFailure: {requestId, message}`.

### 2.20 Delegated-task finalisation and completion delivery (~17398–18605)

None of this is needed for core chat. It is summarised for when delegation is ported.

- **`appOwnedSubagentParentThreadId` (17402).** The child's parent when the relationship is `subagent` and `forkedFrom.type === "node"`. Lineage is immutable, so it is read without locks.
- **Restart continuations.** A continuation is pending when outbox effect `effect:restart-continuation:${runId}` has status `pending` or `running` (17414–17421). `childAwaitsRestartContinuation` checks the result run and every run after it, except `settledContinuationOf`.
- **`planDelegatedCompletionDelivery` (17468).**
  - A task already acknowledged, delivered or disposed → unchanged.
  - No parent run, an archived or deleted parent thread, or a cohort that is not `open` → task disposed.
  - A `settled_only` wake with a live parent run → unchanged. settled_only relies on a blocking wait that ends with the spawning turn.
  - An existing delivery:
    - a queued wake run for that message gets the task merged into its taskIds. The task becomes `claimed`, and the message text is rebuilt with `delegatedCompletionWakeDetail`;
    - a wake run in any other state leaves the task `pending`. The terminal-run listener reserves successor wakes, so racing siblings stay pending to avoid competing deliveries;
    - no wake run merges and offers.
  - No delivery: allocate a message id (message count + 1), set the generation to `nextGeneration ?? 1`, make the cohort `open` with `nextGeneration + 1`, mark the task `claimed`, and offer.
- **`releaseFinishedDelegateSessions` (17651).** Takes the **child lock** under the parent lock. If the progress is `result_available` and there are no pending background tasks, it dispatches `provider-session.detach` (commandId `command:system:delegated-task-release:${resultRunId}:${sessionId}`, reason "Delegated task finished.") for each child session that is not stopped or errored and does not support multiple provider threads per session. Errors are logged.
- **`readDelegatedChildControls` (17718).** Reads a window of 20 child runs and adds the messages of held queued runs. If the result run is older than the window floor, it rereads everything.
- **`finalizeAppOwnedSubagentTask` (17761).** The caller must hold the parent lock; wake-policy writes full rows. Steps:
  1. A non-terminal result run that equals `syncRunId` mirrors its status onto the task: queued+held → `idle`, queued → `pending`, waiting → `waiting`, else `running`. This is written via `writeSystemEvents`.
  2. Return early if the task still awaits work or a restart continuation.
  3. Compute the report runs and read the child's result messages and items (handling steered turns).
  4. Dedupe: an existing `subagent_result` context transfer for the run stops here.
  5. A completed run becomes `interrupted` when a cancel covers it, or when Stop interrupted a provider turn of a disposed task.
  6. Build the task update and the completion plan, and a `subagent_result` transfer (status `consumed`).
  7. `writeSystemEvents(..., {updateDelegatedCompletionOnly:true})`.
  8. Release sessions, and offer the delivery if planned.
- **`finalizeAppOwnedSubagent` (18105).** Finalises the open tasks of a child. For an interrupted, cancelled or cancel-covered result, it dismisses the child's pending message-capability questions that belong to the result run's restart chain, by dispatching `thread.user-input.dismiss` with commandId `command:system:delegated-task-question:${requestId}`.
- **`finalizeDelegatedCompletionDelivery` (18335).**
  - Applies only when the run's message is the cohort's current delivery (matching messageId and generation).
  - Claimed tasks → `delivered`, or back to `pending` if the delivery run was cancelled.
  - If the cohort is open, the thread is live, and terminal tasks are still pending, it reserves the next generation's delivery and offers it.
- **`notification.delivery.accept` (18551).** `readNotificationAcceptance` reads only the message, its parent run and the unsettled subagents; the reads are separate statements, relying on held locks. Then `acceptDelegatedCompletionDelivery`. If that returns no parent run id, it emits a `thread.metadata-updated` with the unchanged thread payload, so the command still commits an event.

---

## 3. State machines visible in this range

**Run.**
- `queued`:
  - `queuePosition` is renumbered by reorder, promote and `stopRunForQueuedCommand`;
  - `queueHeld` is set true by Stop (`holdStoppedThread`) and false by `prepared-run.retry`;
  - `steerWhenReadyRunId` is set by a parked promote and cleared by edit;
  - → `cancelled` through queued-run.cancel, a promote that steers now, or Stop's buffered-notification cancel.
- `preparing` → `starting` on `prepared-run.release` (plus the `provider-turn.start` effect).
- `preparing` → `failed` on `prepared-run.fail`.
- `failed`/`interrupted` → `preparing` on `prepared-run.retry`.
- `preparing`/`starting`/`running` with no provider turn → `interrupted` on interrupt path (a).
- `running` → `interrupted` via `settleInterruptedRun` (interrupt path c, or background-work.settle).
- `running` with a live session stays `running`; it gets a request item and an interrupt effect, and the terminal transition happens elsewhere.
- `waiting`: the agent turn is over and only post-terminal output is draining. It is not live.
- Terminal: `completed`, `failed`, `cancelled`, `interrupted`, `rolled_back`.

**Run attempt.** `failed`/`interrupted` → `pending` (retry). `running` → `interrupted` (`settleInterruptedRun`). → `failed` (prep fail). → `interrupted` (path a). → `cancelled` (queued cancel or promote).

**Provider turn.** `running` → `interrupted`, only in `settleInterruptedRun`.

**Provider thread.** `active` → `idle` when the run it last served settles. `pendingBackgroundTasks` → `[]` when the work is confirmed dead.

**Runtime request.**
- `pending` → `resolved` on respond, with decision, feedback and answers. The node goes to `completed`, or `cancelled` on decline or cancel.
- `pending` → `cancelled` with `responseCapability: not_resumable` when its run is interrupted (`settleInterruptedRun`) or the thread is archived.
- A delivery failure leaves it `resolved` and adds an `error` item.
- Response capability kinds:
  - `live`: has `providerSessionId` and `supportsFeedback`; the answer goes to the provider via the outbox;
  - `message`: the answer becomes a new user message, steering or queued;
  - `not_resumable`: carries a `reason`.

**Interrupt markers.** A `run_interrupt_request` item (status completed; may gain `unresponsiveAt`) and a `run_interrupt_result` item. `stopReachedRun` means a request item exists. It blocks new link cards, output submission and promote targets, and gates restart continuations.

**Cards** (feedback, handoff, link). `waiting` (pending) → `completed`, `cancelled`, or `failed` (link only). Once decided they never change.

**Delegated completion delivery** (per task). pending → claimed → delivered; claimed → pending when the delivery run was cancelled; or acknowledged; or disposed. The cohort on the parent run carries `disposition` (open, disposed, stopped), `nextGeneration`, and `delivery{generation, messageId, taskIds}`.

---

## 4. Optional features mixed into core paths

| Place | Feature | Can a core-only port omit it? |
|---|---|---|
| respond 12646 `refuseMovedThread`; retry 14022 ThreadMoved | linked environments | Yes |
| respond 12573, promote 13245, edit 13634 (`DispatchModeLimit`, `limitForbidsParkedSteer`) | managed runtime-mode ceiling | Yes, if no caller has a limit |
| respond 12902 `recordSubagentFollowup` | delegation | Yes |
| promote 13100, reorder 13369/13378, edit 13581 (refusals for automatic or notification runs) | delegation, monitors | Yes. Keep "automatic runs stay first" if notifications are kept |
| promote: scheduledTaskId, senderThreadId, linkedSender fields | scheduled tasks, agent mail | Yes |
| promote: `/goal` handling, `needsOwnTurn`, compaction skip | goals, skills, compaction | Partly. Slash commands and compaction may be needed for plain chat |
| queued-run.cancel 13464 cohort disposal; 13480 guest share | delegation, guest sharing | Yes |
| edit 13591 guest refusal, `withoutGuestAttribution` | guest sharing | Yes |
| run.interrupt 15212 `completionCohortRunId`; cohort disposal in `stopRemainingWork` | delegation | Yes. Keep `dismissPendingSecretRequests` if secret requests are kept |
| run.interrupt 15271–15324 interrupts across provider threads | native subagents, provider background tasks | Partly. Provider background tasks occur in plain chat too |
| `settleInterruptedRun` 14445 cascade | subagents | No. With no subagents the cascade still closes the run's nodes, assistant/reasoning items and waiting request cards; core needs that |
| `holdStoppedThread` limitRecovery (~15809–15852) | usage-limit recovery | Core-adjacent; it changes what Stop does |
| `holdStoppedThread`: buffered notification cancel, PR watches (15902), cohorts (15920), link cards (15946) | notifications, PRs, delegation, linked environments | Yes |
| thread.stop: `stopDelegatedTasks`, `cancelIdleOrphans`, `staleNative` | delegation, native subagents | Yes |
| rollback: task folders, repository scopes, intermediate baselines | task folders, multi-repo, handoff | Partly. The isolation check also guards plain shared workspaces |
| `wakeWorkStartedAt` (725), `dispatchProviderThread` (1807) | delegation, notifications | Yes |

---

## 5. Invariants and traps

1. **The preparation item is identified by the string `"Preparing workspace"`** (14871, 16518). It is an identity, not a label.
2. **The checkpoint capture effect id is per run**: `effect:checkpoint.capture:${runId}` with commandId `command:effect:checkpoint.capture:${runId}` (15647, 16614). It is not scoped to a command, so the interrupt paths deduplicate to one capture per run.
3. **Deterministic ids:**
   - messages `approval-feedback:${requestId}` and `async-answer:${requestId}`;
   - turn item `turn-item:runtime-request-delivery-failure:${requestId}`;
   - native item id `workspace-preparation-failure:${runId}`;
   - signal items via `idAllocator.derive.runSignalTurnItem({runId, signal:"interrupt-request"|"interrupt-result"})`;
   - outbox `effect:restart-continuation:${runId}`;
   - system commands `command:system:delegated-task-release:${runId}:${sessionId}` and `command:system:delegated-task-question:${requestId}`;
   - command-scoped effects `effect:${commandId}:runtime-request.respond:${requestId}`, `effect:${commandId}:attachment.cleanup`, `effect:${commandId}:provider-turn.start:${runId}`, `effect:${commandId}:provider-turn.interrupt:${turnId}`, `effect:${commandId}:subagent.stop:${subagentId}`, `effect:${commandId}:provider-thread.rollback:${ptId}:${checkpointId}`, `effect:${commandId}:delegated-tasks.stop`, `effect:${commandId}:thread-title.generate`.
4. **Nested dispatches use their own Refs** (16923, 17001). A failed interrupt may have written partial events, so they are discarded rather than merged.
5. **The interrupt request is written once.** `markStoppedRun` checks both the pending events and the store (15686).
6. **`delegatedCompletion` is stripped from a run when it is interrupted** (15632).
7. **A settle for a stale attempt is ignored**: a live run whose `activeAttemptId` differs (16099). "A new turn may have started since Stop."
8. **Card updates do not re-check the root node**, because steering restarts replace roots (13119, 13213, 13309).
9. **`dispatchMessage` runs inside other handlers**, in the same transaction: link wakes (13445), message-capability answers (~13941), and also `thread.create`/`metadata.update` follow-ups (977, 1008).
10. **Lock order is parent → child.** `releaseFinishedDelegateSessions` takes the child lock under the parent lock (17653). `finalizeAppOwnedSubagentTask` requires the parent lock (17757). Lineage reads need no lock (17398).
11. **`writeSystemEvents` bypasses the command receipt** (17819, 18087, ~18514), and can pass `updateDelegatedCompletionOnly`.
12. **A failed background-work probe counts as "work remains"** (15364).
13. **Validate answers before the adapter sees them.** Adapters coerce values or silently drop unknown keys (874, 13611).
14. **Queue positions.** Reorder numbers positions from 1 with automatic deliveries pinned first. `stopRunForQueuedCommand` numbers the others from 2, after the promoted run at 1.
15. **Retry must cancel earlier interrupt markers**, otherwise `stopReachedRun` would keep blocking the reused run (15188).
16. **Effect order matters.** `delegated-tasks.stop` is appended after the interrupt effects, because a thread's effects run in order (16975).
17. **Disposals run in sequence.** Each cohort disposal reads the events the earlier ones wrote (15936).
18. **Stop always forces `limitRecovery.autoResume:false`**, and stamps `requestId` with the Stop command id (15836).
19. **`waiting` is not live.** `isLiveRun` excludes it, so `settled_only` wakes and "another run is live" checks treat a waiting run as finished.

---

## 6. Corrections and additions to the first-pass summary

- **Decisions do live I/O, in more places than the first pass listed:**
  - `providerSessions.get` in respond (steering capability), interrupt (paths c and d, other provider threads, superseded turns) and `settleBackgroundWork`;
  - the session's `hasPendingBackgroundWorkForThread`;
  - `adapter.needsOwnTurn` and `adapter.getCapabilities`;
  - `checkpointService.prepareRootRunScope`, which creates a scope during `prepared-run.release`;
  - `taskFolderStore.findContaining` and `isCheckpointRestoreIsolated` (filesystem) in rollback;
  - `serverSettings.getSettings` in respond;
  - `effectOutbox.get` for restart continuations;
  - `WorktreeSetupTracker.WorkspaceRetryStopped`.
- **Handlers do more than append through `emit`:**
  - `run.interrupt` path (a) returns a value that `dispatchOnce` turns into `cancelUnsettledEffects` (18625), cancelling pending `provider-turn.start`/`provider-turn.restart` outbox rows (path (c) and background-work settle cancel `provider-turn.steer` rows the same way);
  - the delegation code writes through `writeSystemEvents`;
  - handlers dispatch nested commands (`dispatchWithReceiptEffect` at 16487, `dispatchWithReceipt` at 17000).
- **`run.interrupt` carries two flags** beyond the run. `holdQueue` is an optional field of the public command (contracts 4050); `allowAlreadySettled` is not in the command schema and exists only on the value internal callers pass. A second `run.interrupt` on a run that already ended is refused with `OrchestratorDispatchError` ("Failed to dispatch orchestration command run.interrupt (<commandId>)."), and the refusal is recorded in the receipt; `thread.stop` on a thread with nothing to stop is accepted and stores no events (both seen by running upstream's orchestrator, `crates/talia-core/tests/upstream/commands.mjs --stop`). A user Stop is `thread.stop`, which adds the queue hold, limit-recovery disarm, link-card closing, PR-watch ending and orphan cancellation on top of `run.interrupt`.
- **The module-level region is not just types.** About 60 helpers encode behaviour: command-to-thread routing (`commandThreadId`), model-selection inheritance for queued runs, provider-thread choice across context boundaries, usage-limit holds, and the limits and timeouts tabled in section 1.1.
- **Delegation weight.** In this range, delegation and completion-delivery code runs from about 16239 to 17222 (roughly 1,000 lines), plus branches threaded through Stop, cancel and respond. That is consistent with the first pass's 20–25% estimate.

---

## Coverage

**Read in full, in consecutive chunks:**
(At `5c94125b`. At the pin only the diffs of the functions were read.)
- `apps/server/src/orchestration-v2/Orchestrator.ts` lines **1–1799**
- **12085–17229**
- **17234–17263** (to see how the interrupt return value is consumed)
- **6453–6474** (`turnStartedModes`, `limitForbidsParkedSteer`)

**Not read:** the bodies of helpers outside these ranges that this range calls. Their line numbers were found by grep only (listed in section 1.2). No other part of the file was read.
