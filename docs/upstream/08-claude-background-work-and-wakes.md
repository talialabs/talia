> Read at upstream `5c94125b`, corrected against `e6cb4d2b65` (the pin). Line numbers are the pin's, except in section 10; `~` marks a range whose content changed.

# Claude adapter lines ~6554–12653: background work, wakes, subagents, text streams, steering
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07
- Scope: apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts lines ~6554–12653 (now `ClaudeAdapter.ts`), claudeWorkflowProgress.ts and ProviderTextDeltaCoalescer.ts, read line by line
- Pass: second pass; corrected against e6cb4d2b65 on 2026-12-21

## Changed since 5c94125b

The design below (roster, wake buffer, latch, continuations, subagent projection) is unchanged. `ClaudeAdapterV2.ts` is now `ClaudeAdapter.ts`, and `makeClaudeAdapterV2` is `makeClaudeAdapter`. The differences:

- **Session cron jobs are background work.** The Stop hook's `session_crons` become pending tasks `claude-session-cron:<id>` (kind `command`, "Scheduled job (<schedule>)", 4523). They keep the session alive and are cleared like a scheduled wakeup (§2.4).
- **`needsUserAction`.** `awaitBackgroundTasks` takes it and marks the awaited tasks (18047–18105). Owed wake tasks drop it.
- **`awaitBackgroundTasks` says why nothing matched**: `unmatchedKind` `"finished"` or `"never_listed"`, from a history of up to 256 listed task ids.
- **Held notices are per task**, `{providerTurnId, task, runId}` with the notice's `run_id`. A task-notification result releases only the notice whose run it names in `origin.runId`; an empty one releases it too (§3.3).
- **A finished background subagent stays owed** until its continuation starts: it is published as a `background_task` while the latch is pending, and the roster is re-emitted when the wake is offered and when the continuation starts (§2.3).
- **Forked skills** also settle from the Skill tool result `{status:"forked", agentId, result}` (14092–14111).
- **Workflows**: a member Claude reports as `stopped` is `cancelled`; T3's Stop is tracked as `{requestedAt, failedBefore, accepted}`; running members' transcripts are polled every second (9379).
- **Steering** moves foreground work to the background after the offer (§6).
- **Text** of an abandoned API attempt is withdrawn (§5.2); tool calls start from stream events.
- **`hasPendingBackgroundWork`** also counts cron jobs and held notices for any thread.

## How to use this note

This note describes how T3's Claude adapter tracks work that outlives a turn: background shells, Monitors, scheduled wakeups, subagents and workflows. It also covers the "wake" machinery that turns Claude's self-started turns into continuation turns, the streaming of assistant and thinking text, and steering. It is written for an engineer reimplementing the adapter in Rust.

Conventions:

- A bare line number such as `9254` means `apps/server/src/orchestration-v2/Adapters/ClaudeAdapter.ts:9521`.
- Other files are named with paths relative to the upstream repo root.
- "Native thread" means a Claude Code session id. "Frame" means one SDK JSON message from the `claude` CLI stream.

Background from the first pass, not re-verified here:

- T3 drives Claude through `@anthropic-ai/claude-agent-sdk` `query()`, which spawns `claude --output-format stream-json --verbose --input-format stream-json` followed by the session's flags. The full command line and every message are in [note 20](20-claude-cli-wire.md).
- `makeClaudeAdapter` spans 6554–18415, and `openSession` starts at 6859.
- After this range come the frame handler (~12646–14538), the prompt-echo gate (14540–14797), callbacks (~14798–15323), `openQuery` (15545–16177), `startTurn` (16178–16748), `interrupt` (16750–16841) and `steer` (16843–17028).
- The interface the adapter implements is `packages/provider-core/src/server/ProviderAdapter.ts`.

Checked later against real CLI traffic (note 20, sections 6.6 to 6.8, CLI 2.1.337). Nothing in this note was contradicted. What the captures add:

- A turn the CLI starts by itself after background work has no `command_lifecycle` frames. Its `system/init` and `system/status` carry no `user_message_uuids`, and its `result` has `origin: {kind: "task-notification", producer: "session-task", runId?}` and no `user_message_uuid`.
- A background shell's end is announced by `task_updated`, `task_notification` and an empty `background_tasks_changed` before that turn. A Monitor event starts the turn with none of the three, and the `origin` then has no `runId`.
- `stop_task` on a background shell produced `task_updated {status:"killed"}`, `task_notification {status:"stopped"}` and an empty roster, and did not start a turn in the following 30 s.
- `background_tasks` on a running foreground tool produced the roster frame and `task_updated {patch:{is_backgrounded:true}}` before its own reply `{backgrounded:true}`; the tool's result ("Command was manually backgrounded by user …") came about 1 s later.
- A foreground shell command gets `task_started` only after about 3 s, so short commands have no task frames at all.
- All `task_*` frames now carry a `run_id`, which the recordings do not have.

---

## 1. Structural map

### 1.1 Adapter level (~6554–6858), shared by all sessions of one adapter instance

| Lines | Item | Purpose |
|---|---|---|
| 6557–6569 | `mcpSessions`, `gatewaySignInRequired` | MCP gateway sign-in checks; registers that T3 shows its own elicitation requests |
| ~6573–6595 | `loadModelCatalog`, `modelCatalog`, `claudeContextWindow` | Catalog is reloaded at each turn and steer (comment 6588); context window comes from the catalog, else from the window a result reported |
| 6581 | `reportedContextWindows` | Window reported by results, by API model id |
| 6583 | `modelLedgers` | A resumed session's result totals include earlier turns; this anchor outlives idle release |
| 6596–6598 | `continuationRequests` | **Defaults to `{ offer: () => Effect.void }`**. If it is not wired, wakes are silently dropped |
| 6609–6614 | `announcedBypassDowngrades`, `announcedAutoFallbacks`, `missingNativeThreads` | One-shot notices; native sessions reported gone on resume (adapter-wide, because an idle provider session closes before the user resends) |
| ~6630–6652 | `resolveSubagentPromptCacheTtl` | Env `CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL`, then resolved Claude settings |
| ~6654–6700 | `settingsFilesByPrecedence`, `readSettingsSnapshot` | Fresh settings each turn. Precedence: `--settings` > root local > cwd local > project > user > process env |
| ~6701–6811 | `resolveToolSearchOverride`, `resolveAutoCompactWindow` | Compaction off means no threshold. `CLAUDE_CODE_AUTO_COMPACT_WINDOW` beats the `autoCompactWindow` keys. Valid window is 100k–1M; per-model `modelSettings[model].autoCompactWindow`, where `"auto"` means none |
| 6813–6834 | `userInvocableSkills`, `runningTurnSkills` | Skills loaded at each turn start, so promotion checks need no disk I/O |
| — | (removed) | The MCP sign-in notices and their keys are gone |
| ~6847–6858 | `needsOwnTurn` | A steer naming a `/skill` needs its own turn, because Claude Code expands a skill only from a `/name` block in a turn of its own |

### 1.2 State cells in `openSession` (~6876–7552), grouped by what they track

**Turn and query core**

- `events` queue: 6876
- `activeTurn`: 6877
- `queryContext`, the live query: 6929
- `sdkMessageLock` (semaphore of 1): 6893
- `selectionApplyLock` and `awaitSelectionApply`: 6896–6897. A settled turn's model change applies in the background, and readers wait for it.
- `interruptedTurns`, `steeredTurns`: 6927–6928
- `providerRetries`: 7034
- `pendingRuntimeRequests`: 7037
- `mcpElicitationSessionGrants`: 7040
- `settledTurnByNativeThread`: 7101
- `openedNativeThreads` and `markOpenedNativeThread`: 7020–7021
- `reportedStartupPhase`: 7633

**Usage accounting**

- `resultLedgerUsage` (WeakMap) and `resultsReportingNewContextWindow` (WeakSet): 6931–6932. Wake buffers replay result frames, so ledger growth is measured once, on arrival.

**Permission policy**

- `bypassCache`: 6934. It is keyed by cwd, because a worktree handoff changes project settings within one session.
- `queryPolicyForTurn`: 6936
- `announceAutoFallback`: 6961. It emits a `system_notice` once per native session when auto mode was requested but the process did not open in auto mode.

**Per-native-session metadata**

- `pdfBudgets`: 7025
- `deliveredAppContext`: 7028. Digests of MCP app notes already in history; cleared on compaction and persisted in native metadata.
- `latestPlanByKind`: 7029
- `taskListsByNativeThread`: 7031 (Claude 5 task tools)
- `lastProviderThreadByNativeThread`: 7084
- `goalsByNativeThread`, `appliedSessionTitles`, `goalCheckedTurns`: 7087–7095
- `heldProposedPlansByToolUseId`: 7419
- `clearedNativeSessions`: 7422. Maps old to current id after `/clear` or a start-up retry.

**Background roster and wait tracking**

- `taskOutputTails`: 6878. Map from tool call item id to `{fiber, stop}`.
- `lastTurnRouteByNativeThread`: 7042. Maps native thread to `{threadId, providerThreadId}`, which is how a wake is routed with no active turn.
- `pendingBackgroundTasksByNativeThread`: 7048. The roster.
- `awaitedBackgroundTasksByNativeThread`: 7052. Survives roster replacement levels.
- `wakeEligibleBackgroundTasksByNativeThread`: 7063. Separate from the roster; survives empty levels; consumed when the first idle notification is buffered.
- `heldTurnNotificationsByNativeThread`: 7069. Notices that arrived during a turn after its last tool round.
- `opaqueBackgroundTaskReplayTombstonesByNativeThread`: 7081
- `lastKnownOpaqueTasks`: 7203, capped at 64
- `toolUseIdsByTaskId`: 7209, capped at 64
- `claudeMonitors`: 7210, holding `{calls, tasks}`
- `scheduleWakeupCalls`, `scheduledWakeupsByNativeThread`: 7240–7241
- `sessionCronsByNativeThread`: 7244. Cron jobs from the Stop hook.
- `userActionBackgroundTasksByNativeThread`: 7056. `listedBackgroundTaskIds`: 7207.
- `possibleEarlyWakeNativeThreads`: 7246
- `possibleScheduledWakeStarts` (WeakSet): 7248
- `monitorEventWakeStarts` (WeakSet): 7251

**Wake buffering and continuation**

- `bufferedResultArrivals`: 7142. A gateway's relative rate-limit reset counts from arrival, not replay.
- `bufferedWakeSources`: 7144. Maps each frame to the query that wrote it.
- `wakeBuffers`: 7145. Maps native thread to `{messages, detail}`.
- `wakeReportsByNativeThread`: 7153. Holds `{userTurns, reports}`; reports are retained for one user turn.
- `requestedContinuations`: 7406. The latch `{token, end, retired, monitorEvent}`.
- `absorbedWakes`: 7418

**Subagents and workflows**

- `workflowMemberStates`: 6899. Per-member status, attempt, transcript cursor and metadata, tool calls, flags and timestamps.
- `sessionSubagentsByTaskId`, `sessionSubagentTaskIdsByToolUseId`: 7097–7098
- `subagentToolCalls`: 7099
- `pendingSubagentLaunchesByToolUseId`: 7100
- `subagentStopOutcomes` (Deferreds): 7102
- `workflowStops` (was `workflowStopRequestedAt`): 7107. `{requestedAt, failedBefore, accepted}` per task.
- `appliedSubagentOutcomes` (WeakSet): 7123
- `forkedSkillToolUseIdsByTaskId`, `heldForkedSkillNotifications`, `forkedSkillTranscripts`: 7125–7129
- `pendingSubagentFramesByToolUseId`: 7138
- `backgroundedSubagentTaskIds`: 7160
- `nestedSubagentTaskIds`: 7162
- `followingSubagentEfforts`: 9955

**Text coalescers**

- `reasoningDeltas`: 10869
- `assistantDeltas`: 10963

### 1.3 Helpers (~7165–12644)

| Lines | Helper | Purpose |
|---|---|---|
| 6883 | `stopTaskOutputTail` | Signals the tail's stop Deferred and **awaits its fiber**, so the last output lands before the call settles |
| 7165–7201 | `recordWakeReport`, `startUserTurnForWakeReports`, `takeWakeReports`, `clearWakeReports` | Report bookkeeping, stamped with a per-thread user-turn counter |
| 7217 | `trackClaudeMonitorCalls` | Opens and closes Monitor tool calls not yet linked to a task |
| 7252–7305 | `trackClaudeScheduledWakeup` | ScheduleWakeup lifecycle (§2.4) |
| 7306 | `publishedPendingBackgroundTasks` | Roster plus the synthetic scheduled-wakeup task |
| 7326–7359 | `isClaudeMonitorTask`, `endClaudeMonitorTasks`, `hasRunningClaudeMonitor` | Monitor call-to-task linking |
| 7361 | `isClaudeMonitorEventWake` | The first wake in the buffer is a Monitor event: its init is tagged and its result is a task-notification result, or not yet known |
| 7372 | `claudeTaskOutcome` | Maps completed/stopped/failed to completed/cancelled/failed |
| 7375 | `opaqueTaskWakeReport` | Builds a report from the roster or `lastKnownOpaqueTasks`. Must run before the roster clears the task |
| 7433–7447 | `moveMapKey`, `moveRefMapKey` | Re-keying helpers |
| ~7449–7551 | `adoptNativeSessionId` | Re-keys the active and settled turn plus about 20 per-session maps to a new native id, chains `clearedNativeSessions`, and emits `provider_thread.updated` |
| 7556–7597 | `withAdapterNativeMetadata` | Overlays the attachment budget, delivered app context and applied title onto native metadata |
| ~7599–7626 | `emitProviderEvent` | For `provider_thread.updated`, rewrites a cleared native id and overlays metadata; then enqueues |
| ~7629–7653 | `nextTurnLaunches`, `reportStartupPhase`, `reportCliGone` | `provider_session.updated` with `startupPhase` |
| 7655 | `persistAttachmentBudget` | Re-emits the thread so the budget persists |
| ~7677–7778 | `emitContextUsage` | `provider_turn.updated` with token usage. Usage with input ≤ 0 is a placeholder and is skipped. Only `message_start` sets `requestedAt` |
| ~7782–7817 | `completeProviderRetry` | The next assistant frame proves recovery; completes the retry item |
| ~7821–7836 | `failExpiredProviderRetry` | The retry budget is silence since the latest attempt |
| ~7840–7866 | `failUnansweredRequest`, `clearUnansweredRequestWatch` | Fails with `claude_request_unanswered` after `PROVIDER_RETRY_BUDGET_MS` (10 minutes, `packages/provider-core/src/server/failure.ts:426`) of silence |
| ~7868–7900 | `failStalledTurn` | Skips if a user Stop is in flight. Otherwise sets `retryBudgetFailure`, calls `interruptTurn` (10 s timeout), and if still stalled closes the query itself (10 s), finalizes, ends subagent calls and resolves `closed` |
| 7902 | `rememberProviderThread` | Stores the enriched thread |
| ~7917 | `applySessionTitle` | `renameSession` with a 10 s timeout. On failure, forgets the applied title so the next turn retries |
| ~7940–8101 | Roster set helpers | Includes `isKnownOpaqueBackgroundTaskOnNativeThread` (roster, or eligible, or tombstoned), `consumeWakeEligibilityForBufferedNotification` (eligible becomes tombstone) and `releaseHeldTurnNotifications` |
| 8104 | `owedWakeTasksForNativeThread` | See §2.3 |
| ~8147–8191 | `emitProviderThreadRoster` | Publishes the roster (§2.3) |
| 8193 | `trackClaudeGoal` | Goal state; marks a turn goal-checked when a root non-synthetic assistant frame arrives while the goal is active |
| ~8231–8383 | `rememberOpaqueTasks`, `replacePendingBackgroundTasks`, `upsertPendingBackgroundTask`, `clearPendingBackgroundTask`, `clearPendingBackgroundTasksForNativeThread` | Roster mutation (§2.2) |
| 8385–8422 | `forgetAbsorbedWake`, `clearWakeStateForNativeThread`, `releaseContinuationLatch` | Wake state reset |
| 8426 | `markAbsorbedWake` | See §3.4 |
| ~8447–8541 | `resetBackgroundTaskStateForNativeThreadProcess` | See §2.5 |
| 8543 | `claudeSubagentIds` | Derived node, child-root, child-thread and turn-item ids from `task:${taskId}` |
| 8562 | `resolveItemOrdinal` | `providerTurnOrdinal * 100 + itemOrdinals.size + 1`, memoized per native item id |
| 8573 | `providerTurnPayload` | `nativeTurnRef` is `nativeMessageCursor ?? nativeTurnId` (weak) |
| ~8596–8802 | `buildToolCallArtifacts`, `emitToolCallArtifacts` | Node plus turn item: command_execution, file_change, web_search (WebFetch snippet fallback) or dynamic_tool; read and search titles |
| 8806 | `transcriptModel` | Model of a fork or unstreamed subagent, read from CLI storage |
| 8841 | `recoverResumedClaudeSubagent` | Resume frames reference the launch call but `task_started` names SendMessage; recovers the launch id from CLI storage and registers a completed placeholder |
| 8931 | `withWorkflowMemberThreadIds` | Member child thread is `${coordinatorChildThreadId}:agent:${index}` |
| 8945 | `emitSubagentConversationMessage` | `message.updated` plus `turn_item.updated` in a child thread |
| ~8993–9375 | `projectClaudeWorkflowMembers` | See §4.5 |
| 9409 | `confirmedSubagentOutcome` | Terminal status, `completedAt` and result |
| 9419 | `discardBufferedSubagentStarts` | Removes buffered `task_started`/`task_progress` frames for a task that come before its outcome |
| ~9443–9519 | `findSubagentTranscriptDir`, `readSubagentTranscriptMetadata`, `readSubagentTranscriptEffort` | Scans `<config>/projects/*/<session>/subagents/agent-<taskId>.jsonl`, because the folder name is a possibly hashed cwd |
| ~9521–9951 | `updateClaudeSubagentNode` | See §4.2 |
| 9956–10013 | `followSubagentTranscriptEffort` | See §4.4 |
| 10015–10139 | `emitClaudePlanProjection` | todo_list or proposed_plan. The previous plan of the same kind is marked `superseded`, unless it is a completed non-todo plan |
| ~10141–10240 | `resolveSubagentByToolUseId`, `findToolCall`, `toolCallsFor`, `ensureToolCallStarted` | Routing by `parentToolUseId`. Permission callbacks may start a call before the assistant frame supplies its presentation |
| ~10242–10320 | `startToolCall`, `subagentProjectionTarget`, `startSubagentToolCall` | Subagent calls go to the shared `subagentToolCalls` map with `runId: null` |
| ~10322 | `liveQueryForThread` | Fails with `ProviderAdapterSessionStoppedError` when there is no live query or the native id does not match |
| 10341 | `reportMcpStartupFailures` | `mcpServerStatus` (2 s timeout) after init and results; reports each server to the MCP session registry. No transcript notice any more |
| ~10377–10466 | `mcpAppQuery`, `mcpAppServerStatuses`, `captureClaudeMcpApp` | MCP app capture (20 s timeout); falls back to a plain tool row |
| 10468 | `settleToolCall` | Stops the tail, then emits the terminal status (cancelled, interrupted, failed or completed). A `user-rejected` denial on an interrupted turn counts as stopped |
| 10521 | `emitSubagentThinking` | Non-streaming reasoning items in the child thread |
| 10564 | `projectSubagentTranscriptLine` | Projects transcript tool uses, tool results, thinking and text into the child thread |
| 10628–10706 | `followForkedSkillTranscript` | See §4.4 |
| 10708–10855 | `buildApprovalRequestArtifacts`, `cancelWithdrawnRequest` | Approval and user-input request node, request and item. A withdrawn request (for example, answered by a PermissionRequest hook) is cancelled |
| ~10857–11029 | `ensureReasoningBlock`, `reasoningDeltas`, `publishAssistantArtifacts`, `assistantDeltas`, `cutOffStreamedText` | See §5 |
| 11031–11078 | `endToolCalls`, `endSubagentCallsOfClosedQuery` | Force-end open calls |
| ~11080–11289 | `emitSteerStatus`, `absorbHeldResult`, `markSteersAccepted` | See §6 |
| ~11291–11742 | `finalizeActiveTurn` | See §4.3, §5 and §6 |
| 11744 | `emitAssistantTextArtifacts` | Emits once per native item id |
| ~11763–11885 | `endSubagentsOfClosedQuery`, `endSubagentsOfReplacedQuery`, `finalizeActiveTurnAfterQueryExit` | Settlement after a process exit |
| 11887 | `applyWorkflowProgressWithoutTurn` | Workflow `task_progress` while idle |
| ~11936–12166 | `bufferWakeMessage` | See §3 |
| 12168–12224 | `offerWakeContinuation` | See §3 |
| ~12228–12362 | `retireOfferedWake`, `setRetiredLatch`, `replaceWakeBuffer`, `dropSettledSubagents` | See §3 |
| 12365–12389 | `offerBufferedWake`, `holdsBufferedWake` | See §3 |
| ~12392–12580 | `emitRosterUpdate`, `backgroundTaskLaunch`, `applyBackgroundTaskRosterMessage` | See §2 |
| 12582–12644 | `settledTurnForSubagentFrame` | Lets a settled turn claim an idle frame (§3.1) |

---

## 2. Background-work model

### 2.1 What a background task is

A background task is a Claude task whose type is "opaque" (`isClaudeNonSubagentTask` → `isClaudeOpaqueBackgroundTaskType`, 4441). Its published `kind` is `command`, `monitor`, `background_task` or `subagent` (switch at 7320–7329). Subagent tasks proper (Agent tool) are tracked separately (§4), but a background subagent can appear in the roster as kind `subagent` with a `childThreadId`.

### 2.2 How the roster is built (`applyBackgroundTaskRosterMessage`, 11970)

The roster is a Map from taskId to `OrchestrationV2PendingBackgroundTask`, one per native thread.

- **`system/background_tasks_changed`** (12448) carries the **full current level**.
  1. Monitor tasks of this thread that are no longer listed are ended (12463).
  2. `toolUseIds` is built from `toolUseIdsByTaskId`, plus the `nativeItemId` of live roster entries, because the bounded map may have evicted them (12467–12477).
  3. Each entry is parsed with `parseClaudeBackgroundTaskEntry` (4557; opaque types only). It is enriched with `backgroundTaskLaunch` (12415): for a command or Monitor launch it adds `command`, `itemId` and `sourceThreadId`, looking first in the active turn's calls and then in `subagentToolCalls`, because a background subagent keeps launching shells after the root settles.
  4. `replacePendingBackgroundTasks` (8257) does the replacement. An empty level deletes the roster. Each new task is merged over its previous entry. Tasks are remembered as opaque tasks and marked wake-eligible. The awaited set is pruned to listed tasks.
- **`task_started`** for a non-subagent task (12490):
  - It always records taskId → toolUseId, capped at 64, because "a foreground command can move to the background later."
  - If `is_backgrounded === false` it stops there.
  - Otherwise `upsertPendingBackgroundTask` (8302) adds it. A task becomes **awaited** when it newly becomes a Monitor, or when it is a command with no previous command that is a sleep timer (`isClaudeSleepTimer`, 2671). The task is remembered and marked wake-eligible.
- **`task_notification`** (12526):
  1. The Monitor task is ended and the taskId → toolUseId entry removed.
  2. If a turn is active, is still the current turn, and the task was wake-eligible, the task is captured from the roster or the last published thread.
  3. The task is cleared from the roster and the awaited set, and its eligibility is removed.
  4. The captured task goes into `heldTurnNotificationsByNativeThread[thread][taskId]` as `{providerTurnId, task, runId}`; `runId` is the frame's `run_id` when it has one.

If the roster changed, `emitRosterUpdate` (12392) publishes it. The status is `idle` with no active turn; otherwise `idle` is promoted to `active`.

### 2.3 How `pendingBackgroundTasks` and `pendingBackgroundWork` are published

`emitProviderThreadRoster` (8147) publishes:

- `pendingBackgroundTasks` = `publishedPendingBackgroundTasks` + `owedWakeTasks`.
  - The first part is the roster, with `awaited: true` on awaited tasks (`claudePendingBackgroundTasksFromRoster`, 4541), plus `CLAUDE_SCHEDULED_WAKEUP_TASK` (taskId `claude-scheduled-wakeup`, kind `background_task`, 4515) when a wakeup is pending.
  - Session cron jobs are appended after the wakeup task, and `needsUserAction: true` marks tasks awaited with it (`publishedPendingBackgroundTasks`, 7306–7327).
  - **Owed wake tasks** (`owedWakeTasksForNativeThread`, 7975) are tasks in the previously published thread's list or in held notifications that are no longer in the roster but are still "known opaque": eligible or tombstoned. They have finished, but Claude has not yet consumed their result. `needsUserAction` is dropped from them. While a continuation is offered and not retired, subagents with a buffered `task_notification` are added too, as `background_task` (8126–8143).
- `pendingBackgroundWork` = `owedWakeTasks.length > 0` (8189). It does **not** mean "roster non-empty."
- The current goal, if one is tracked.

Publishing happens:

- on every roster change (12392);
- inside `finalizeActiveTurn`, **before** `turn.terminal` ("so writeFinalRunEvents preserves it", 11593), with status `active` when the turn completed and `idle` otherwise;
- on retire (12279);
- on reset (8536).

### 2.4 ScheduleWakeup and Monitor wakes

ScheduleWakeup reports no background task, so its tool result is the only evidence (~7236–7305).

- The tool-use id is recorded. When the tool result arrives with exactly one result and `tool_use_result.scheduledFor > 0`, the time is stored. Otherwise it is cleared: `stop: true` reports 0, and "losing the hold early is recoverable, a hold that outlives its wakeup is not."
- The task is kept out of the roster on purpose: "a wakeup must not refuse a model or mode change."
- On a turn start (`system/init`):
  - if `now >= scheduledFor - 120 s` (`CLAUDE_SCHEDULED_WAKEUP_EARLY_FIRE_MARGIN_MS`, 4531), the init is tagged in `possibleScheduledWakeStarts`;
  - if `now >= scheduledFor`, the wakeup is cleared;
  - otherwise, if idle and inside the margin, the thread goes into `possibleEarlyWakeNativeThreads`.
- On a result for such a thread, the wakeup is cleared unless the result is a task-notification result. A task notification also starts a turn by itself.
- The margin exists because Claude Code jitters one-shot wakeups early, at most 60 s before the minute-rounded `scheduledFor` (comment 4529).

**Cron jobs.** The `Stop` hook callback replaces the thread's list from `session_crons` (15558–15564). A process reset, or a turn that clears the roster on Stop or exit, forgets it (8494, 11621–11624).

A Monitor event wakes Claude with a bare init and no `task_notification`. The only evidence is an init while a Monitor runs that no ScheduleWakeup explains (7249, 12112).

### 2.5 "Lost" work and process reset

`resetBackgroundTaskStateForNativeThreadProcess` (8447) runs when a live query opens ("SDK emits no initial roster") and when a query that is not the active turn's query exits.

- With `exitedUnexpectedly`, lost tasks are the roster plus owed tasks, minus tasks whose `task_notification` is buffered while a wake is requested, because "a requested one still delivers its buffer" (8478–8491). If the remembered thread has an `appThreadId`, it emits `background_work.lost`.
- It clears scheduled and early-wake state, held notices, the roster, the awaited set, eligibility and tombstones. It keeps tombstones whose notification is still buffered.
- If there was a roster, or a persisted one, it re-emits the roster.
- `finalizeActiveTurnAfterQueryExit` calls it with `exitedUnexpectedly: !interrupted` when the closed query's last turn is not the active turn (11860).

### 2.6 What happens to the roster at turn end (`finalizeActiveTurn`, 11593–11702)

- `processKeepsTasks`: the turn failed, the live query is still open and not stopping, and `liveQuery.lastTurn` is this turn. Background tasks outlive such a failed turn.
- Held notices: those of another turn are released. Those of this turn have their tasks marked wake-eligible again.
- If the turn did not complete and the process does not keep its tasks: held notices, the roster, the awaited set, eligibility and tombstones are cleared. The scheduled wakeup is cleared unless the turn failed on a live process (11619: "Stop cancels Claude's wakeup and an exited process loses it").
- The goal is marked complete only if it was checked this turn, the turn completed with terminal reason `completed` or none, the roster is empty, and the live process runs no goal-deferring work (11654–11671).
- `nativeConversationHeadRef` is cleared when the turn completed, or when a stopped turn wrote to the transcript.

### 2.7 Output tailing

- The tail is started in the frame handler (around 13726; outside this range, read for reference). It starts for a `local_bash` `task_started` with `is_backgrounded !== true` ("Older Claude Code builds omit the flag on foreground calls"), when a `taskOutputRoot` exists and the call is a `command_execution`.
- `tailClaudeTaskOutput` runs as a session-scoped fiber and emits `command_output.delta` with the derived item id.
- It is keyed by the tool call's item id. `stopTaskOutputTail` (6883) is called by `settleToolCall` (10490) and `endToolCalls` (11041), and waits for the tail's last read.

### 2.8 Keeping a session with pending work alive

This is outside the range; it was read for reference.

`liveProcessRunsBackgroundWork` (15321) is true when:

- the roster is non-empty, or
- a subagent is running, did not come from an earlier process, and has no buffered `task_notification`.

For the goal check, only subagents with no native task type or a goal-deferring task type count.

`openQuery` uses it:

- A process with background work is never replaced: `ClaudeBackgroundWorkBlocksQueryReplacementError` (15755–15764).
- A stale process (one that missed transcript messages) is kept when it holds work. Here "work" also includes a pending scheduled wakeup or `holdsBufferedWake` (~15640–15667).
- A folder-list-only policy change keeps the old policy key (~15616–15627).
- An updated CLI binary is adopted only without background work (15692–15700).

`hasPendingBackgroundWork` (17637–17670), which holds off idle release, is true for a scheduled wakeup, a cron job or a held notice on any thread, and then per thread.

---

## 3. Wake model

A **wake** is a root turn that Claude Code starts by itself while T3 has no active turn. Causes include a background task's notification, a Monitor event, a ScheduleWakeup, or a background subagent finishing. Its frames are buffered per native thread. Once there is evidence that Claude actually began a turn, orchestration is asked for a continuation turn, which replays the buffered frames as if they were live.

### 3.1 Entry: frames with no active turn

This is in the handler, 12657–12847.

- `prompt_suggestion` is offered only for the latest settled non-continuation turn while idle (12657).
- Monitor and ScheduleWakeup tracking runs before routing (12682–12684). A `task_started` with `spawn_depth > 1` is added to `nestedSubagentTaskIds` before routing (12686).
- An idle `rate_limit_event` is buffered (12711).
- Otherwise the context is `activeTurn ?? settledTurnForSubagentFrame(...)`. `settledTurnForSubagentFrame` (12582) returns the settled turn when either:
  - the frame is a user frame made entirely of tool results for calls that turn knows; or
  - the frame belongs to a still-running registered subagent (by `task_progress` task id or parent tool-use id), unless a buffered subagent `task_started` claims it (same task id, same parent, or a returned tool-use id), or a buffered start with no tool-use id exists while results are returned.
- With no context:
  - local-command echoes (4535: a replayed `<local-command-stdout>` user frame answering a control request such as `setModel`) and "conversation not found" results are dropped;
  - `applyWorkflowProgressWithoutTurn` runs;
  - a `task_notification` is **buffered first**, then applied to the roster, then (if the subagent is registered, a settled turn exists, and the outcome can be applied) settles that subagent with `nativeOutcome`;
  - any other frame is applied to the roster first, then buffered.

### 3.2 Classification (`bufferWakeMessage`, 11483–11580)

| Flag | Condition |
|---|---|
| `isPendingTaskNotification` | `task_notification`, not `owned_by_subagent`, and the task is wake-eligible |
| `isNestedSubagentNotification` | Notification for a task in `nestedSubagentTaskIds` |
| `isPendingSubagentNotification` | Notification for a registered running subagent, or one whose `task_started` is buffered |
| `isNewSubagentTaskStarted` | `task_started` of a subagent type |
| `isKnownSubagentTaskStarted` | `task_started` for a registered task id. If that task is terminal, it is **reopened in place**: status running, result null, new `resultNativeItemId` with `run_id`. `isResumedSubagentTaskStarted` is true when `runToolUseId` equals the frame's `tool_use_id` (a resume under its launch call) |
| `isWakeTurnStart` | `system/init` |
| other evidence | `assistant`, `user`, `result`, `rate_limit_event` |

An empty task-notification success result first releases the held notice of its run (not the active turn's) (11940–11949).

Anything else, including `stream_event` and `task_progress`, is **not buffered** (12045).

### 3.3 Buffering (12076–12140)

1. A report is recorded: opaque via `opaqueTaskWakeReport`; subagent with label from the registered title or the buffered start's description, outcome and `childThreadId`.
2. For a result, the arrival time is recorded. The source query is recorded for every frame.
3. A root frame (`isClaudeRootTurnFrame`, 4506: init, or a user/assistant/stream_event frame with null parent) clears `absorbedWakes`.
4. An init with no scheduled-wakeup tag while a Monitor runs is tagged as a Monitor-event start.
5. The frame is appended. `detail` becomes the notification `summary` if present, else the previous detail.
6. For a pending task notification, eligibility moves to a tombstone, so duplicates cannot re-buffer.
7. For a result that is not a lifecycle result, the latch's `end` is set if it is unset.

A **lifecycle result** (`isClaudeEmptyTaskNotificationSuccess`, 5501) has task-notification origin, is a success that is not an error, has `num_turns === 0`, empty result text and completed terminal status. "It can precede a wake's real turn and ends no turn."

### 3.4 Wake-begun evidence and the offer

The offer is made only on one of the following (12141–12161): "Open continuations only after root init, user, assistant, or result frames prove a wake began. Background child frames can stream while the root is idle."

- a pending subagent notification;
- a resumed-subagent `task_started`;
- a root `assistant` or `user` frame while any `task_notification` is buffered;
- `system/init`;
- any `result`.

After offering for a subagent notification with no active turn, the roster is re-emitted, "so a delegated task waits for the continuation's run" (12162–12165).

`offerWakeContinuation` (12168):

1. The route comes from `lastTurnRouteByNativeThread`. If it is missing, the adapter logs `orchestration-v2.claude-wake-turn-unroutable` and returns.
2. `monitorEvent` is true when there are no recorded reports and the buffer's first wake is a Monitor event. "A recorded report names finished work, which outranks Monitor progress."
3. It compares and sets the latch: if one exists, it does nothing. Otherwise it sets `{token: Symbol, end: first non-lifecycle result in buffer, retired: null, monitorEvent}`.
4. It takes the reports and builds `backgroundWorkNotification`: `[{kind: "monitor", outcome: "updated"}]` for a Monitor event, otherwise the reports.
5. It calls `continuationRequests.offer({threadId, providerThreadId, driver, detail, notification?, clearIfCurrent: retire, onRunEndedWithoutStarting: retire})`. `retire` runs `retireOfferedWake(nativeThreadId, token)` under `sdkMessageLock`.
   - The contract is in `packages/provider-core/src/server/ProviderContinuationRequests.ts:~16–38`.
   - `apps/server/src/orchestration-v2/ProviderContinuationService.ts` calls `clearIfCurrent` for archived or deleted threads (~165–178) and on other failure paths (251, ~303, 411).
   - It calls `onRunEndedWithoutStarting` when the dispatched run reaches a terminal status with `startedAt === null`, for example a cancelled queued run (~110–152).

### 3.5 Continuation turn start

This is in `startTurn`, 16555–16718.

Under `sdkMessageLock`:

1. The turn is attached and the latch deleted.
2. **Monitor split:** if `latch.monitorEvent` and `latch.end` is known, only frames up to `end` are drained when a later wake is held behind it (`leavesLaterWake`). That run carries the Monitor tag, "which starts no delegated follow-up."
3. `wakeAbsorbed` is the absorbed marker, or, behind a split, the split wake's end not being a result.
4. If nothing was drained: a resume returns; otherwise the turn finalizes as completed.
5. Non-result frames are replayed through `handleSdkMessage`, skipping frames no longer in the buffer, and each is removed from the buffer.
6. The last non-lifecycle result is replayed last ("to avoid rebuffering later frames"). It is skipped when the tail result is an empty success followed by a new init: "An empty turn's result must not settle a newer running turn." Then any later wake is offered.
7. With no result:
   - if the wake was absorbed, or an opaque tombstoned notification is present and the native wake never started, the turn finalizes as completed;
   - if the wake started on a different, now-gone query, it is settled here, because "the query that wrote this partial reply is gone and never sends its result."

### 3.6 User message arrives first: absorption

- `startUserTurnForWakeReports` runs on each user offer (16541). Reports are kept only if `turn >= current - 1` (7186), so a report lives for one user turn.
- `markAbsorbedWake` (8231; its caller is outside the range): "Claude runs one root turn at a time, so a user turn's result also ends a wake turn it folded in."
  - If the latch is retired, it is released.
  - Otherwise, if a root frame follows the last buffered result, the thread is marked absorbed and an unset `latch.end` is set to the last root frame.
  - The continuation then replays the frames and finalizes with no result.

### 3.7 Orchestration declines: `retireOfferedWake` (12228)

1. The native id is resolved through `clearedNativeSessions`. If the token does not match, it returns ("a stale request must not retire the newer wake").
2. The buffer is split at `end`, or at the last frame if `end` is unknown. Kept: `task_started` frames up to the split whose task was not notified and whose tool use did not settle, plus all later frames. "Starts of subagents still running stay because later child frames and notifications resolve their owner from them."
3. `replaceWakeBuffer` is a compare-and-set against the buffer that was read; it returns if the buffer changed. Reports for dropped tasks are removed too.
4. Retired tasks are cleared from the roster, eligibility and tombstones. Held notices are released unless they belong to the active turn. Monitors of retired tasks are ended. The roster is re-emitted.
5. If `end` is unknown, the latch is retired as **"opened"** when a root frame appears after the last lifecycle result, otherwise as **"unopened"**.
6. If `end` is known, the latch is released, the absorbed marker forgotten, and `offerBufferedWake` runs.

`holdsBufferedWake` (12371) is true when, after the last lifecycle result, there is a root frame, or when there is any non-lifecycle result, or a `task_notification` whose report is a subagent report.

### 3.8 State machine (per native thread)

States:

- **I**: idle, no latch.
- **O**: offered, `retired: null`.
- **RU**: retired "unopened".
- **RO**: retired "opened".
- **C**: continuation running; the latch is deleted when it starts.

| From | Event | To / action |
|---|---|---|
| I | Non-evidence frame | I; frame not buffered |
| I | Evidence frame without an offer trigger (for example an opaque notification only) | I; buffered |
| I | Offer trigger (§3.4) and a route exists | O; continuation offered |
| I | Offer trigger, no route | I; logged as unroutable, frames stay buffered |
| O | More frames | O; buffered; first real result sets `end` |
| O | Orchestration starts the continuation | C; drain, replay, finalize |
| O | User turn's result folds the wake in (`markAbsorbedWake`) | O, absorbed, `end` = last root frame; the next continuation replays and finalizes without a result |
| O | `clearIfCurrent` or `onRunEndedWithoutStarting`, `end` known | I; prefix dropped; `offerBufferedWake` may go straight back to O |
| O | Same, `end` unknown, root frame after the last lifecycle result | RO |
| O | Same, `end` unknown, no such frame | RU |
| RU | Pending task or subagent notification | I (latch released); the frame is then buffered and may offer |
| RU or RO | Lifecycle result | RU (root, result and rate frames otherwise dropped) |
| RU or RO | Real result | I; latch released, `offerBufferedWake` |
| RU or RO | Root frame | RO; `dropSettledSubagents` for tool uses it settles; frame dropped |
| RU or RO | `rate_limit_event` | Dropped |
| RO or RU | User turn result (`markAbsorbedWake`) | I; latch released |
| any | Process reset, or turn finalize with roster clear | Roster and eligibility cleared. `clearWakeStateForNativeThread` (8393) exists to clear buffers, reports, latch and absorbed marker; its callers are outside the range |

### 3.9 Limits and timeouts touching wakes

- **No size cap on `wakeBuffers`** was seen in this range.
- Reports are retained for one user turn.
- The scheduled-wakeup early-fire margin is 120 s.
- Caps: `lastKnownOpaqueTasks` 64; `toolUseIdsByTaskId` 64; pending subagent launches `PENDING_CLAUDE_SUBAGENT_CAP = 64` and frames `PENDING_CLAUDE_SUBAGENT_FRAME_CAP = 256` (6143–6144; the buffering logic is outside the range).

---

## 4. Subagents and workflows

### 4.1 Launch and routing

- `pendingSubagentLaunchesByToolUseId` (7100) holds Agent tool uses awaiting `task_started`. The 64-entry cap is applied in `rememberPendingClaudeSubagentLaunch` (6146).
- Frames whose parent is unknown are held in `pendingSubagentFramesByToolUseId` (7138). When `task_started` links tool use to task, they are released and replayed (`takeReleasableSubagentFrames`, 14540; outside the range).
- Child tool calls are routed by `parentToolUseId` through `resolveSubagentByToolUseId` (10141) into `subagentToolCalls`, under the child thread and child root node, with `runId: null`.

### 4.2 `updateClaudeSubagentNode` (~9521–9951)

- It looks up the subagent by context task id, then tool-use id, then the session registry. With `onlyIfRunningInRun`, only the registry is used, and the subagent must be running in that run.
- It does not create a subagent from a terminal update.
- "Only task_started may reopen a terminal task id on resume; late task_progress must not." A running update to a terminal task without `reopen` is ignored.
- `resumeToolUseId`: a reopen whose tool-use id differs from `runToolUseId` and carries a prompt is a SendMessage resume. It gets its own prompt item `task:<id>:prompt:<toolUseId>`.
- Workflow state is merged with `mergeClaudeWorkflowProgress`, and member thread ids are attached.
- **Effort.** "Unstated effort stays unknown until the transcript reports it: a custom agent definition may override the owner's." It is read from the transcript on the terminal transition, before settling ("a run stops consuming events once its subagents settle"). Workflows are excluded.
- The task record keeps `parentNodeId = owner?.task.id ?? rootNodeId`, which is how nesting forms. A reopen moves the task to the current run and turn.
- `confirmedOutcome` is set only by a native outcome or `processExited`.
- **Compare-and-set** on `sessionSubagentsByTaskId` (9733): "Ingestion can terminalize after lookup; reopen only that generation to preserve newer results."
- On a terminal status, the child's open tool calls are ended: `interrupted` for cancelled, otherwise `failed`.
- The child app thread is created once. On recovery it uses `createOnly`, because "Recovery cannot tell whether the child thread was already persisted." A workflow title is `Workflow · <name>`.
- Emission order:
  1. subagent `node.updated`, if the lifecycle changed;
  2. `subagent.updated` ("before child records so the resumed run can adopt the child thread");
  3. child `root_turn` node;
  4. prompt message, flagged `workflowScript` on first creation;
  5. `projectClaudeWorkflowMembers`, which aborts if the registry entry changed;
  6. subagent turn item;
  7. resolve the `subagentStopOutcomes` Deferred;
  8. result message, unless it is empty or equals the normalized `lastAssistantText` (9928).

### 4.3 Settlement on every terminal path

| Path | Lines | What happens |
|---|---|---|
| Native `task_notification`, idle | 12792–12833 | Discards buffered starts and settles with `nativeOutcome` when the outcome can be applied: a stop was awaited, or there is no buffered start and it is not a workflow |
| `finalizeActiveTurn`, not completed | 10930–10952 | For running workflows in this run: `stopTask` (15 s, forked, ignored) if the query is live, then cancelled or failed |
| `finalizeActiveTurn`, any status | 10953–10976 | Ends the turn's tool calls and subagent calls, except those of children still running. On completion, every running subagent counts as still running. Otherwise only those from another run while a query is live, and never subagents inherited from earlier processes |
| Process exit | 11829–11885 | Finalizes the active turn as interrupted or failed (`promptDropped` if the query left no session), or resets the roster. Then `endSubagentsOfClosedQuery`: each running subagent of this process takes the outcome of its latest buffered `task_notification`, else cancelled when interrupted, else failed, with `processExited` |
| Replaced query | 11811 | `endSubagentsOfReplacedQuery`: same, for the closing query's `handedOffSubagents` |
| Stall | 7756 | `failStalledTurn` closes the query and calls `endSubagentCallsOfClosedQuery` |
| Settled turn's calls after close | 10755 | `endSubagentCallsOfClosedQuery` ends every `subagentToolCalls` entry |

### 4.4 Transcript followers

- `followSubagentTranscriptEffort` (9956): for a running non-workflow subagent with no effort, a forked fiber polls every `CLAUDE_SUBAGENT_TRANSCRIPT_POLL` (1 s) until the first reply's message id appears. It gives up after `CLAUDE_SUBAGENT_TRANSCRIPT_LOCATE_ATTEMPTS` (14) failed locates, or when the subagent stops running in that run. It then updates the effort under `sdkMessageLock`.
- `readSubagentTranscriptEffort` (9500): if a completed subagent has no reply yet, it waits `WORKFLOW_MEMBER_TRANSCRIPT_FLUSH_MS` (500 ms) once.
- `followForkedSkillTranscript` (10628): "The stream withholds a fork's frames until it ends, so its transcript is shown while it runs."
  - It polls every 1 s (`CLAUDE_FORKED_SKILL_TRANSCRIPT_POLL`) or until `finish`.
  - Each batch is uninterruptible: "Stopping mid-line would leave a shown line unmarked and repeat it from the stream."
  - Shown uuids are recorded so stream frames that arrive later are skipped.
  - It tracks `lastAssistantText`, concatenating replies that share one message id.
  - On finish, if the turn has not ended, it waits 500 ms and drains again, because the fork's report "can land just after the task_notification."
  - A forked skill's `task_notification` is held until its frames are in (7124–7126).
- `transcriptModel` (8806) and `recoverResumedClaudeSubagent` (8841) query CLI storage through `queryRunner`.

### 4.5 Workflows

**`claudeWorkflowProgress.ts`**

- `CLAUDE_WORKFLOW_TASK_TYPE = "local_workflow"`.
- `hasClaudeWorkflowSnapshot` checks for a non-empty `workflow_progress`.
- Entries of type `workflow_phase` give `{index, title}`. Entries of type `workflow_agent` give agent state. Claude's `queued`, `start`, `done` and `error` map to queued, running, completed and failed, but **`start` without `startedAt` maps to queued**, because members only run once a concurrency slot sets `startedAt` (line 81). `completedAt` is `lastProgressAt`, and only for terminal states.
- Only valid non-negative safe integers are accepted. Timestamps must be ≤ 8.64e15 ms.
- `parseClaudeWorkflowRunHandles`: only the background-launch acknowledgement carries `runId`, `transcriptDir` and `scriptPath`.
- `mergeClaudeWorkflowProgress` returns undefined without workflow evidence, because ordinary subagents also emit usage. Per agent index:
  - a lower attempt is ignored;
  - a higher attempt is a restart and keeps only phase index and title;
  - a regression (terminal to a different state, or running to queued) keeps the prior state.
- Usage `total_tokens`, `tool_uses` and `duration_ms` fall back to previous values.

**`projectClaudeWorkflowMembers` (~8993–9375)**

- Each member is a child thread `${coordinatorChildThreadId}:agent:${index}` under the coordinator's child root.
- Queued or running members of a coordinator that is no longer running take the coordinator's status.
- A failed member after a Stop request shows as `cancelled`.
- An app thread is emitted on a new member or a changed label or model. A prompt message is emitted on a new prompt. Node, root node and subagent are emitted on change.
- Transcript reads:
  - settled members: up to 3 attempts while the coordinator runs, then one final read;
  - running members: always read live;
  - drain loops continue until a read is not truncated or does not advance ("A line longer than the cap can't advance; stop rather than spin");
  - a restart or a changed `agentId` resets the cursor to zero ("rereading from zero repeats only already shown items").
- If the coordinator is not running, a reply is still awaited, a result exists and the 500 ms flush window has not passed, it sleeps for the rest of the window and drains again.
- On settle, open calls are ended as interrupted. If no text was shown, it emits "Partial answer from workflow progress:\n\n<result>".
- Effort and speed from the transcript are written back onto the coordinator's workflow agents.

---

## 5. Text and thinking streams

### 5.1 `apps/server/src/orchestration-v2/Adapters/ProviderTextDeltaCoalescer.ts`

- The buffer key is `(turnId, itemId)`. The buffered text is the **accumulated full text**.
- `append`:
  - an empty delta is ignored;
  - under the lock, it appends and sets dirty;
  - if no flush is scheduled, it forks a sleep of `max(1, flushIntervalMs)` followed by `flushDirty`;
  - the whole step is uninterruptible, with only the sleep interruptible.
- `flushDirty` emits `{text: fullText, completed: false}` for dirty entries, clears dirty, and releases the schedule flag even if emission fails.
- `complete({finalText?, emitEmpty = true})`: the text is `finalText` if given, else the buffered text. It emits `completed: true` when `emitEmpty` is set or the text is non-empty, deletes the entry and returns the text. **The final text replaces the streamed text.**
- `flushTurn(turnId, discardItem?)` emits `completed: true` for every entry of the turn, dirty or not, and deletes them. A discarded item is emitted as `text: ""` with `discarded: true`.
- Emission happens before the map update, all under one lock.

### 5.2 Adapter use

- Both coalescers use **50 ms** (10870, 10964).
- `reasoningDeltas.emit` (10873) drops the update unless the active turn's `nativeTurnId` matches and the block exists and the text is non-empty. It writes `block.text` and emits a `reasoning` item, `streaming = !completed`, with status `interrupted` if `reasoning.cutOff`, else `completed` when complete.
- `assistantDeltas.emit` (10967) applies the same guards, adds the item to `emittedNativeItemIds`, and publishes node, message and turn item with status `running`, or the item's status when complete.
- `cutOffStreamedText` (11023) sets `cutOff`, flushes reasoning, resets it, marks every assistant stream item `interrupted`, and flushes assistant text. "Streamed text no snapshot will complete ends where the stream stopped."
- In `finalizeActiveTurn`, a completed turn uses `flushTurn` for both; anything else uses `cutOffStreamedText`.
- **Fallback text:** if no assistant item was emitted and `earlierFallbackText + fallbackText` is non-empty, one assistant message is emitted under `fallbackNativeItemId` (11409–11448). `absorbHeldResult` moves the current fallback text into the earlier part when a steer is accepted.
- `emitAssistantTextArtifacts` (11744) emits once per native item id.
- **Abandoned attempts.** `message_stop` marks the message; a later non-blank text delta or snapshot text of another message withdraws its unsnapshotted items: empty text, status `cancelled` (10986–11021). A `result` clears the marks.
- Subagent text and thinking are never streamed. They come from completed frames or transcript lines.

---

## 6. Steering

- **Moving work to the background** (`scheduleSteerBackgroundMoves`, 11130–11230): after the steer is offered, `backgroundTasks(toolUseId)` for running foreground Bash, PowerShell and Task calls and root subagents; 3 s grace, then every second for up to 15 s while the CLI answers false; not while a later call of the same assistant batch is unresolved. New tool uses and `task_started` frames reschedule it while steers are pending. A steer that would be requeued if unread reports `cancelled` and gets no "resend" notice.
- `emitSteerStatus` (11080) emits `steer.updated` with `pending`, `completed` or `cancelled`, and optionally `atPromptStart`.
- `markSteersAccepted` (11232):
  - "Completed alone is not proof of acceptance: Claude also completes prompts it never started." Accepted uuids are the lifecycle uuid when its state is `started`, or the echoed prompt uuids when the frame has no lifecycle.
  - For each pending steer matched: delete it, `absorbHeldResult`, and emit `completed`. `atPromptStart` is true unless the frame is a `result`, because "a result echo arrives after the reply, too late to use as its start position."
  - A lifecycle state of `cancelled`, `discarded` or `refused` drops the steer. "Its item stays pending, so the orchestrator sends it as the next turn once this run ends." App context is restored to `appContextBefore` and a delivered PDF reservation is refunded and persisted, because "the follow-up turn sends the same files and notes again." If no steers remain and a result is held, the turn finalizes as completed with that result.
- `absorbHeldResult` (11097): "A held result's usage joins the steered segments once another result settles the turn." It pushes the usage to `steeredSegmentUsage` and adds the ledger usage.
- In `finalizeActiveTurn` (11314–11340, ~11481–11522):
  - `steersClosed = true`.
  - Remaining steers become `completed` on a completed turn and `cancelled` otherwise, but are skipped (left pending) when the turn was not interrupted and the steer's `liveQuery` is not the current query. "A steer whose process exited stays pending: nothing can read it now, so the orchestrator sends it as the next turn."
  - On interrupt, a `system_notice` "Steer delivery not confirmed" is emitted per dropped steer, only when that query's `promptEchoMode` is `early` or `result_only`. "Only a CLI proven to echo prompt uuids can leave a steer unconfirmed."
- The relation to the echo gate is the shared uuid echo and lifecycle mechanism. The gate itself (14540–14797) was not read in this pass.

---

## 7. Caps and timeouts in this range

| Value | Where |
|---|---|
| Text coalescing 50 ms | 10599, 10693 |
| `renameSession` timeout 10 s | 7813 |
| `CLAUDE_STOP_CONFIRM_TIMEOUT_MS` 10 s (stop confirm and query close) | 492; used 7881, 7894, 16809 |
| `PROVIDER_RETRY_BUDGET_MS` 10 min (silence) | `packages/provider-core/src/server/failure.ts:426`; used 7742 |
| `mcpServerStatus` for the startup-failure report, 2 s | 10341 |
| MCP app capture 20 s | 1066; used 10457 |
| Workflow `stopTask` 15 s | 11373 |
| Transcript flush window 500 ms | 483 |
| Subagent transcript poll 1 s, 10 locate attempts | 486–487 |
| Forked skill transcript poll 1 s | 503 |
| Workflow member settled transcript reads: 3 | 9057 |
| Scheduled wakeup early-fire margin 120 s | 4531 |
| `announcedAutoFallbacks` cap 1000 | 6978 |
| `lastKnownOpaqueTasks` cap 64 | 8069 |
| `toolUseIdsByTaskId` cap 64 | `applyBackgroundTaskRosterMessage`, 12440 |
| Pending subagent launches 64 / frames 256 | 6143–6144 |
| Item ordinal block of 100 per provider turn | 8372 |
| Wake reports retained one user turn | 7129 |
| `wakeBuffers` size cap | none seen |

---

## 8. What a first Rust version can leave out (plain chat, tool calls, approvals)

| Piece | Can a v1 omit it? | Observable misbehaviour if omitted |
|---|---|---|
| Wake buffer, latch, continuations, reports (§3) | Mostly | A background shell, Monitor, ScheduleWakeup or background subagent that finishes after `result` makes Claude reply on its own, and that reply is lost. Worse, its frames attach to the next user turn, or an idle `result` settles a later turn early. **Minimum:** with no active turn, drop or quarantine all frames, and never let an idle `result` or init touch a later turn. Better: refuse `run_in_background`, Monitor and ScheduleWakeup. |
| Roster and `pendingBackgroundWork` (§2) | Yes, if background tools are refused | No "waiting" UI. Without `liveProcessRunsBackgroundWork`, idle release, a model change or a stale-process check can kill a running background shell or subagent, with no `background_work.lost` notice. |
| Output tailing | Yes | Foreground Bash output appears only when the call completes. |
| Subagents and workflows (§4) | Yes, as plain tool rows | Agent and Task calls show as one tool row with no child thread. **Must still** keep frames with non-null `parent_tool_use_id` out of the root's text and tool list, or subagent text and tools leak into the main reply. |
| Forked-skill transcripts, effort and model followers | Yes | Missing effort or model labels; a forked skill shows nothing until it ends. |
| MCP apps, MCP startup reports, goals, plans, auto-mode notices | Yes | Cosmetic, or missing notices. |
| ScheduleWakeup and Monitor tracking | Only with the wake machinery | Without it, those self-started turns are lost, as in the first row. |
| Steering (§6) | Yes, if orchestration queues the message as the next turn | Implemented halfway, a `result` arriving while a steer is pending is held until the steer is confirmed (11281), so a missing confirmation means **the turn never ends**. |
| Retry and silence watchdogs (~7821–7900) | **No** | A gateway that holds the request open leaves the **turn running forever**. |
| `finalizeActiveTurn` ordering | **No** | Order: flush or cut off text; end open tool calls (failed on completion, else the turn status); emit `provider_turn.updated`, then the thread, then `turn.terminal`; then clear `activeTurn`. Without it: stuck spinners, tool rows left running, duplicated or missing final text. |
| Text coalescer snapshot semantics | **No** if streaming | Emitting deltas where consumers expect full text gives truncated or duplicated text. Not letting the final text replace the streamed buffer leaves drift between stream and final message. |

---

## 9. Invariants and traps

1. **Finalize order.** The roster must be emitted before `turn.terminal` (11593). `activeTurn` is cleared only after the terminal events (11707).
2. **Idle notifications.** An idle `task_notification` must be buffered before the roster clears the task, because the wake report reads the roster (12791, 7374).
3. **Empty roster levels.** An empty `background_tasks_changed` level can precede the `task_notification` (7059). Wake eligibility is therefore separate from the roster, and `lastKnownOpaqueTasks` (7202) keeps attribution.
4. **Lifecycle results.** An empty task-notification `result` (5501) ends no turn. It must not set `latch.end`, settle a turn, or count as a wake result. The CLI can append such empty successes after a failure (16609).
5. **Mid-turn notices.** Claude folds a notice into a running turn only between tool rounds. One arriving after the last round produces a new wake turn after `result` (7066). Held notices are cleared at the next root tool-result frame (12864). When that turn ends, the held tasks become wake-eligible again.
6. **Monitor events** wake Claude with only an init (7249).
7. **ScheduleWakeup** fires up to 60 s early (4529). `stop: true` and failed calls clear the hold (7297).
8. **Control requests.** `setModel` and other control requests produce a replayed `<local-command-stdout>` user frame that is not a wake (4533). A `--resume` "conversation not found" result is never a wake (5491).
9. **Session id changes.** `/clear` or a start-up retry changes the native session id within one process. Every per-session map must be re-keyed (~7449–7551), and outgoing thread events rewritten (~7599).
10. **Cross-query replay.** A continuation can replay a wake written by a query that has since died. That query never sends its result. "Only the query that wrote it can finish it" (7143, 16663).
11. **Concurrency.** The wake-buffer compare-and-set exists because a process reset clears the buffer without `sdkMessageLock` (12304). Retire tokens stop a stale retire from clobbering a newer latch (12212). Continuation drain and replay run under `sdkMessageLock` so live frames cannot interleave (16555).
12. **Subagent quirks:**
    - subagent frames can precede their `task_started` (7137);
    - resumed `task_started` names SendMessage, not the launch call (8840);
    - workflow members are reported as failed after Stop (~7106);
    - only `task_started` may reopen a terminal task (9568);
    - nested completions never wake the root (7161).
13. **Forced settlement.** A stalled turn whose stop the CLI does not confirm must still be force-settled by closing the query (7886). Once the stop is sent, a later attempt or frame must not skip that settlement (7829, 7857).
14. **Retry-budget failures.** A turn stopped by the retry budget finalizes as `failed` with the retry's error, not `interrupted` (11308).
15. **Ordinals.** Item ordinals are `turnOrdinal * 100 + n` (8568). A turn with more than 99 items overlaps the next turn's range. Replicate it for parity or change it deliberately.
16. **Continuation wiring.** `continuationRequests` defaults to a no-op (6596). Wiring it is mandatory for wakes.
17. **Stale steers.** A steer belonging to a process that exited stays `pending` on purpose, so orchestration resends it (11327).

---

## 10. Coverage: exactly what was read

Line numbers in this section are 5c94125b's. For the correction, the diff of `ClaudeAdapter.ts` since then was read whole, and the changed helpers named above were read again at the pin.

**Read in full, line by line, in consecutive chunks:**

- `apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts` lines 6564–12182 (6564–7012, 7013–7492, 7493–7992, 7993–8492, 8493–8992, 8993–9492, 9493–9992, 9993–10492, 10493–10992, 10993–11492, 11493–11942, 11943–12182).
- `apps/server/src/orchestration-v2/Adapters/claudeWorkflowProgress.ts` lines 1–186.
- `apps/server/src/orchestration-v2/Adapters/ProviderTextDeltaCoalescer.ts` lines 1–164.

**Read partly, only to follow references:**

- `ClaudeAdapterV2.ts` 4600–4689, 5550–5589, 6165–6180, 12183–12382, 13095–13134, 13900–13929, 14668–14727, 14880–15019, 15720–15859.
- `packages/provider-core/src/server/ProviderContinuationRequests.ts` in full (1–59).
- `apps/server/src/orchestration-v2/ProviderContinuationService.ts` 80–169.
- Constants seen by grep: `ClaudeAdapterV2.ts` 455, 458–459, 464, 475, 1218, and `packages/provider-core/src/server/failure.ts:411`.

**Not read:**

- the rest of the frame handler (12383–13888 apart from the excerpts above);
- the prompt-echo gate (13890–14147 apart from 13900–13929);
- callbacks;
- the idle-release site around 16414, seen only in a grep;
- `startTurn` outside 15720–15859;
- `interrupt` and `steer`;
- helper modules such as `tailClaudeTaskOutput` and `readWorkflowAgentTranscript`.
