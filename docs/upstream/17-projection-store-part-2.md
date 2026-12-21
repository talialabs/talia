> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 132/184 (71%) of cited lines unchanged, 40% churn in cited files ([drift table](drift.md)). Not yet corrected.

# ProjectionStore.ts lines 6384–12290: reads, the shell snapshot and paging
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07
- Scope: `apps/server/src/orchestration-v2/ProjectionStore.ts` lines 6384–12290 (end of file), read line by line
- Pass: second pass

All line numbers refer to `apps/server/src/orchestration-v2/ProjectionStore.ts` unless another file is named. Table names drop the `orchestration_v2_projection_` prefix (`runs` means `orchestration_v2_projection_runs`). Contract types are in `packages/contracts/src/orchestrationV2.ts`.

The assigned range was 6200–12290. `getRecoveryThreadIds` starts at 6174 and ends at 6382, so it belongs to note 16. This note starts at `getUnreadableThreadIds` (6384).

**What is not here.** This range contains no projection writes. `apply` (the SQL fold, 2780–3761), `readCanonicalProjection` (4647) and `readProjection` (5821), which build the wire thread projection, are all in note 16's range. The only write-adjacent pieces here are `isNodeStored` (7295), `carryProviderTurnContextUsage` (8422, run by `EventSink` before writing) and the timeline cache that `apply` clears (section 7). How each event type changes each table is therefore not covered by this note; see note 16 and note 01. What this range does hold is everything the server reads back: the shell snapshot that the verifier compares, the context reads that command decisions use, and history paging.

**Tags.** Each section is marked **[replay core]** when the 8 recorded commands (`thread.create`, `message.dispatch`, `run.interrupt`, `runtime-request.respond`, `checkpoint.rollback`, `queued-run.cancel`, `thread.model-selection.set`, `thread.fork`) or the verifier's final read depend on it, and **[later]** otherwise. Callers were found by grepping `apps/server/src` outside tests (section 1); the tag says which commands a caller serves only where the caller's name makes that plain. Where it does not, the tag says so.

## Contents

1. Structural map
2. What the verifier reads from this range
3. The shell snapshot, field by field
4. Thread projection and snapshot reads
5. Context reads used by command decisions
6. Recovery, settlement and other background reads
7. Timeline index, its cache, and history and timeline paging
8. Small reads, counts and lists
9. Differences between the SQL shell and the in-memory shell
10. Transactions, connections and timing
11. Literal constants
12. Corrections and additions to other notes
13. Exactly what was read

---

## 1. Structural map

"Callers" lists non-test files under `apps/server/src` that call the method (grep for `.method(`). All service methods are wrapped by `readOnReader` (12205), see section 10.

| Lines | Function | Callers | Tag |
|---|---|---|---|
| 6384–6543 | `getUnreadableThreadIds` | none outside tests | later |
| 6545–6663 | `getTurnStartContext` | ProviderTurnStartService | replay core |
| 6665–6692 | `getTurnStartHistory` | ProviderTurnStartService | replay core (provider switch) |
| 6694–6753 | `getProviderSwitchHistory` | Orchestrator | replay core (`thread.model-selection.set` across providers) |
| 6755–6800 | `getInheritedBackgroundTurnItems` | ProviderTurnStartService | replay core |
| 6802–6811 | `getThreadProjection` | Orchestrator (and the verifier) | replay core |
| 6813–7156 | `getRuntimeRecoveryProjection` | ProviderRuntimeRecoveryService | later (restart recovery) |
| 7158–7179 | `selectThread`, `getThread`, `findThread` | many | replay core |
| 7181–7191 | `hasProviderThread` | | replay core |
| 7193–7204 | `requireThread`, `controlReadError` | internal | |
| 7206–7245 | `getPendingNativeUserInputs` | ProviderEventIngestor | replay core |
| 7247–7258 | `getPlan` | ProviderEventIngestor, Orchestrator | replay core (plan fixtures) |
| 7260–7276 | `hasUnpairedRunInterruptRequest` | ProviderTurnStartService, RunExecutionService | replay core (`run.interrupt`) |
| 7278–7293 | `hasRunInterruptRequest` | Orchestrator | replay core (`run.interrupt`) |
| 7295–7310 | `isNodeStored` | ProviderEventIngestor | replay core |
| 7312–7326 | `getRuntimeRequest` | Orchestrator, RuntimeRequestService, EventSink, DelegatedTaskQuestionReactor | replay core (`runtime-request.respond`) |
| 7328–7381 | `getProviderControlContext` | Orchestrator, ProviderSessionManager, CheckpointRollbackService, ProviderTurnControlService | replay core |
| 7383–7416 | `getRunningTurnContext` | Orchestrator, ProviderTurnControlService | replay core (`run.interrupt`) |
| 7418–7457 | `getThreadProviderContext` | Orchestrator, CheckpointRestoreSafety | replay core (`thread.model-selection.set`) |
| 7459–7503 | `getRuntimeResponseContext` | Orchestrator | replay core (`runtime-request.respond`) |
| 7505–7552 | `getCheckpointContext` | Orchestrator, CheckpointRollbackService, CheckpointRestoreSafety, ThreadManagementService, CheckpointDiffQuery | replay core (`checkpoint.rollback`) |
| 7554–7615 | `getCheckpointRefresh` | RunFinalizationService | replay core |
| 7617–7709 | `getCheckpointCaptureContext` | CheckpointCaptureService | replay core |
| 7711–7881 | `getCheckpointRollbackContext` | Orchestrator, CheckpointRollbackService | replay core (`checkpoint.rollback`) |
| 7883–7899 | `getRunMessage` | Orchestrator, CheckpointRollbackService | replay core |
| 7901–7976 | `getDelegatedChildControls` | Orchestrator | later (delegation) |
| 7978–7991 | `getRun` | | replay core |
| 7993–8010 | `canStartQueuedRun` | Orchestrator | replay core (queue) |
| 8012–8021 | `getHeldQueuedRuns` | Orchestrator | replay core (`queued-run.cancel`, unconfirmed) |
| 8023–8133 | counts, child lists, `getNextTurnItemOrdinal` | Orchestrator and others | mixed, see section 8 |
| 8135–8166 | `getTurnItem` | many | replay core |
| 8168–8333 | attachment id reads | Orchestrator, EffectWorker, ProjectService | later |
| 8335–8350 | `getMessagesById` | Orchestrator, ThreadMessageIntake, recovery | replay core |
| 8352–8372 | `getForkSourceRunIds` | ContextHandoffService | replay core (`thread.fork`) |
| 8374–8388 | `getThreadRecords` | many | replay core |
| 8390–8420 | `getRunProviderRecords` | Orchestrator | replay core |
| 8422–8458 | `carryProviderTurnContextUsage` | EventSink | replay core (Claude) |
| 8460–8472 | `getRunCardRecords` | Orchestrator | later (cards) |
| 8474–8502 | `getThreadSnapshot` | ws, http, Orchestrator | later (client), see 4.2 |
| 8504–8683 | timeline index, cache, `searchThread` | | later |
| 8689–10065 | history paging | ws, http, guest, peer | later |
| 10071–10310 | `getTimelinePage` | | later |
| 10312–10393 | `getThreadSnapshotWindow` | ws, http, ThreadMessageIntake, guest | later (client) |
| 10396–10969 | shell SQL builders | internal | replay core |
| 10971–11150 | `getSettlementCandidates` | ThreadSettlementService | later |
| 11152–11176 | `getOpenRemoteDelegatedTasks` | RemoteDelegation | later |
| 11178–11250 | `getThreadsWithPullRequests` | settlement, PR reactors | later |
| 11252–11267 | `getThreadWorktreePaths` | storageCleanup, WorktreeBranchSync, ThreadLaunchService | later |
| 11269–11473 | `shellThreadStateFromRow` | internal | replay core |
| 11475–11608 | `readShellSnapshotRows`, `decodeShellSnapshot`, `readShellSnapshot` | ws, http, project services | replay core (same rows as `getShellSnapshot`) |
| 11610–11643 | `getPullRequestSnapshot` | Orchestrator, ThreadPullRequestService | later |
| 11645–11829 | `mayBeLiveSql`, `getAgentAwarenessSnapshot` | Orchestrator, AgentAwarenessRelay | later |
| 11831–11834 | `getShellSnapshot` | Orchestrator (and the verifier), many others | replay core |
| 11836–12119 | small lists | | later |
| 12121–12203 | `getThreadShell` | about 35 files | replay core (same derivation as the snapshot) |
| 12205–12288 | `readOnReader` and the service object | | |

---

## 2. What the verifier reads from this range **[replay core]**

`apps/server/src/orchestration-v2/testkit/OrchestratorScenario.ts` builds the answer key's `result` from two calls (scenario lines 732, 753, 779–786 of that file):

- `shellSnapshot` and `capturedShellSnapshots` come from `orchestrator.getShellSnapshot()` with no options. `Orchestrator.ts:19029` passes this straight to `projectionStore.getShellSnapshot(options)` (11831). So **the shell in the answer key is the SQL-derived shell of section 3**, not `threadShellFromProjection` (2037).
- `projections` come from `orchestrator.getThreadProjection(threadId)` → `projectionStore.getThreadProjection` (6802) → `readProjection(threadId, new Set())` (5821, note 16) inside a transaction.

Checked against `verifier/expected/` (all 158 files, 206 shell rows that have a projection beside them):

- `itemCount` equals the number of `visibleTurnItems` with `visibility: "local"` in every row.
- `visibleItemCount` equals `visibleTurnItems.length` in every row, including the one run fork (`kiro/kiro_fork_from_turn`: `itemCount` 3, `visibleItemCount` 7 = 3 inherited + 1 fork marker + 3 local, matching the arithmetic in 3.8).
- `threads` is in ascending `(updatedAt, id)` order in every file.

The JSON key order in the answer key follows the contract schema, not the object literal in `shellFromState` (for example `limitRecovery` sits after `snoozedAt` in the file but last in `shellFromState`). Any comparison should be order-insensitive for keys.

---

## 3. The shell snapshot, field by field **[replay core]**

### 3.1 Entry points

| Method | Lines | Transaction | Scope |
|---|---|---|---|
| `getShellSnapshot(options?)` | 11831 | rows read inside `sql.withTransaction`, decoded after | all matching threads |
| `readShellSnapshot(options?)` | 11604 | **no transaction**; returns `Effect<Effect<Snapshot>>`: the outer effect reads rows on the reader, the inner one decodes later (shape at 786–791) | same |
| `getThreadShell(threadId)` | 12121 | one transaction; returns `null` if the thread row is missing or deleted | one thread plus its fork sources |

`ShellSnapshotOptions` fields used: `location` (`"active"` → `archived_at IS NULL`, `"archive"` → `IS NOT NULL`), `projectId`, `unsettledOnly`, `familyOf`, `worktreePath`, `threadIds`. The verifier passes none.

### 3.2 SQL predicates that mirror in-memory helpers

- **`isIdleCompactionMessage(alias)`** (10396). True when `role = 'user'`, `lower(trim($.text, <chars>)) = IDLE_COMPACTION_TEXT` (`"/compact"`, contracts `orchestrationV2.ts:693`), `$.attachments` is empty or absent, and either `$.idleCompaction IS NOT NULL` or (`$.createdBy = 'agent'` and `$.creationSource = 'server'`). The trim characters are JavaScript's whitespace: code points 9, 10, 11, 12, 13, 32, 160, 5760, 8192–8202, 8232, 8233, 8239, 8287, 12288, 65279. Mirrors `idleCompactionOf`.
- **`isSilentShellRun(alias)`** (10415). `status <> 'failed'`, the run's `$.userMessageId` message is an idle compaction, and the run has no `compaction` turn item with status `failed`. Mirrors `isSilentRunForShell` (2277).
- **`presentedShellRunId(thread)`** (10432), the run the shell presents as latest. Newest by `ordinal DESC, run_id DESC` among runs that are not (`queued` and `$.queueHeld IS 1`), not silent, and not "outlived before start": `cancelled` with `$.startedAt IS NULL`, `completed_at IS NOT NULL`, where some earlier run (lower ordinal, status not `queued`, not silent) has `completed_at IS NULL` or `julianday(completed_at) >= julianday(candidate.completed_at)`. Mirrors `latestUnheldRun` and `outlivedBeforeStart` (`packages/shared/src/orchestrationV2ThreadError.ts:127–152`).
- **`isBackgroundWakeShellRun(alias)`** (10463). The run's user message has `$.notification.source.kind` in `background_task`, `background_command`, `command`, `monitor`, `$.notification.source.work IS NULL`, `$.notification.outcome = 'updated'` and no `$.delegatedCompletion`; and no message in the run has `$.createdBy = 'user'`. The comment says stored rows keep a legacy encoding (`background_command`; subagents as `background_task` with `work: "subagent"`).

### 3.3 `selectShellThreadRows` (10480–10725): one row per thread

Joined runs:

- `presented`: the run from `presentedShellRunId`.
- `active` (10662): newest non-silent run with status `preparing`, `starting` or `running` (**not** `waiting`), by `ordinal DESC, run_id DESC`.
- `blocked` (10674): the latest executed run (status not `queued`, not `cancelled` with `$.startedAt IS NULL`), ordered `completed_at IS NULL DESC, completed_at DESC, ordinal DESC, run_id DESC`, joined only when its status is `failed`. Mirrors `latestExecutedRun`/`runRanAfter` (unfinished runs count as newest). **Silent runs are not excluded here** (see section 9).

Columns:

| Column | Source |
|---|---|
| `thread_id`, `payload_json`, `fork_run_ids_json` | the thread row |
| `forked_from_run_source_thread_id` | `$.forkedFrom.threadId` when `$.forkedFrom.type = 'run'` and `$.lineage.sideChat IS NOT 1`, else NULL |
| `worktree_path` | `$.worktreePath` |
| `latest_run_id`, `latest_run_status`, `latest_run_requested_at`, `latest_run_completed_at` | `presented` columns |
| `latest_run_started_at` | `presented.$.startedAt` |
| `latest_run_stop_requested` | a `run_interrupt_request` item of the presented run with status not `cancelled` exists |
| `latest_run_background_wake` | `isBackgroundWakeShellRun(presented)` |
| `active_run_id`, `active_run_status` | `active` |
| `activity_run_status` | status of the newest non-silent run in `preparing`/`starting`/`running`/`waiting` |
| `activity_run_started_at` | of that run: `COALESCE($.workStartedAt, $.startedAt, requested_at)` (mirrors `orchestrationV2RunWorkStartedAt`) |
| `last_error` | `$.lastError` of the thread's bound session (`provider_session_bindings`) whose `provider_instance_id = thread.provider_instance_id`, newest by `session.updated_at DESC, provider_session_id DESC` |
| `terminal_failure_payload_json` | if `presented.status = 'failed'`: the `error` item with status `failed`, same run, `node_id IS presented.$.rootNodeId`, newest by `updated_at DESC, ordinal DESC, turn_item_id DESC` |
| `blocking_run_*` | the same four timestamps/ids, stop flag, wake flag and failure item for `blocked` |
| `pending_request_payload_json` | a `pending` runtime request, ordered `(kind = 'user_input') ASC` (approvals first), `created_at DESC, runtime_request_id DESC` |
| `pending_secret_request_payload_json` | a `secret_request` item with status `waiting` in a run with status `preparing`/`starting`/`running`/`waiting`, newest by `updated_at DESC, turn_item_id DESC` |
| `pending_link_request_payload_json` | a `link_request` item with status `waiting` for which no later run exists with status `completed`, not silent, and `requested_at > COALESCE(link.$.startedAt, link.updated_at)` (text comparison); newest by `updated_at DESC, turn_item_id DESC` |
| `latest_user_message_at` | `updated_at` of the newest user message that is not an idle compaction (`updated_at DESC, message_id DESC`) |
| `latest_user_authored_message_at` | same, also `$.createdBy = 'user'` and `$.scheduledTaskId IS NULL` |
| `has_actionable_proposed_plan` | a plan with `kind = 'proposed_plan'` and `status = 'active'` exists |

`WHERE` (10688–10723): `deleted_at IS NULL` unless `includeDeleted`; `listedOnly` drops `relationshipToParent = 'subagent'` and side chats; then thread, project, location, `unsettledOnly` (`$.settledAt IS NULL AND $.settledOverride IS NOT 'settled'`), `familyOf` (same `$.lineage.rootThreadId`), `worktreePath` (both sides `lower(rtrim(replace(trim(x), '\', '/'), '/'))`, ASCII-only `lower`; `readShellSnapshotRows` then re-checks exactly with `normalizeProjectPathForComparison`, 11481–11490) and `threadIds`.

**Order: `t.updated_at ASC, t.thread_id ASC`.** This is the order of `threads` and `archivedThreads` in the snapshot.

### 3.4 Item counts: tables, triggers and the two count queries

Two count tables are maintained by triggers, not by `apply` (`docs/upstream/schema-head-133.sql` 769–967):

- `turn_item_counts (thread_id, run_key, item_count)`, `run_key = COALESCE(run_id, '')`. Insert, delete and `UPDATE OF thread_id, run_id` on `turn_items` add or subtract 1; rows at 0 are deleted.
- `thread_item_counts (thread_id, item_count)` sums only `turn_item_counts` rows whose `run_key = ''` or whose run row exists. Inserting a run adds the count of its existing items; deleting a run subtracts them. So items written before their run row are counted once the run arrives.

`selectShellItemCounts(threadIds)` (10786) per thread:

- `item_count` = `thread_item_counts.item_count` minus, over the thread's runs with status `rolled_back`, `queued` or `cancelled` (via `runs_hidden_items_idx`): the run's whole count if `rolled_back`, otherwise the number of its **held queued input**. Held queued input = `user_message` items with `$.inputIntent = 'queued_turn'` whose run has not started (no run row with status not `queued` and `$.startedAt IS NOT NULL`).
- `runless_item_count` = `turn_item_counts` where `run_key = ''`.

`selectShellRunItemCounts(threadIds)` (10743), read only for fork sources: per `(thread, run)` with `run_key <> ''`, the count minus held queued input when the run is `queued` or `cancelled`, or `rolled_back` with an attempt in status `cancelled`. Comment: forks do not inherit undelivered queued input.

`selectShellRunRows(threadIds?)` (10727), also only for fork sources: `thread_id, run_id, ordinal`, and `rolled_back_at = completed_at` when the status is `rolled_back`. No `ORDER BY`.

### 3.5 Pending background rows

`selectShellProviderThreadRows(threadIds?)` (10823): `thread_id, payload_json` of provider threads in those threads (or all with a non-null `thread_id`). No order; rows are grouped in SQLite's natural order.

`selectShellPendingTurnItemRows(threadIds?, activeRunIds)` (10836), three parts joined by `UNION ALL`, no `ORDER BY`:

1. Items of type `command_execution`, `dynamic_tool`, `subagent` whose status is not terminal (`completed`, `interrupted`, `failed`, `cancelled`), outside rolled-back runs, through `turn_items_shell_pending_idx`. Carries `owning_provider_instance_id` from the item's provider thread.
2. **Owed deliveries.** For app-owned tasks (`subagents.origin = 'app_owned'`) whose status is terminal, `completion_delivery_state IN ('claimed', 'pending')`, run not rolled back, run `$.delegatedCompletion.disposition = 'open'` and `$.delegatedCompletion.delivery.messageId IS NOT NULL`: the task's terminal `subagent` item, with `json_set(payload_json, '$.status', 'waiting')`, `owed_delivery = 1`, no owning instance.
3. Only when `activeRunIds` is non-empty: items of those runs of type `file_change`, `file_search`, `web_search`, `compaction` with status `running` or `waiting`. Callers pass the active run only when `active_run_status = 'running'`.

`pendingBackgroundDataByThreadId` (10929) groups provider threads by `row.thread_id`, or by `payload.appThreadId` when the column is the empty string (rows with neither are skipped), and decodes items, adding `owningProviderInstanceId` and `owedDelivery: true` when present.

### 3.6 `shellThreadStateFromRow` (11269–11473)

Per row, in this order:

1. Decode the thread payload.
2. **Waiting cards.** Decode the secret and link payloads; keep a link card only if `linkCardStillAsks(item, latestUserAuthoredMessageAt)` (2034: no later user-authored message than `item.startedAt ?? item.updatedAt`).
3. **Pending runtime request.** `pendingRuntimeRequestSummary(request)` or null. If that is null or of kind `user_input`, and a waiting card exists: take the card with the newest `updatedAt` (stable sort), run it through `secretRequestAsPendingInput`, and use it when there is no request or when `card.createdAt >= request.createdAt` (epoch milliseconds).
4. **Latest run** from the presented columns; status through `shellStatusFromStoredRunStatus` (2358: `null` → `"idle"`, the ten known run statuses pass through, anything else → `"failed"`).
5. **Usage-limit override** (11359–11387). If a blocking run and its failure item exist, and `threadErrorSummary(failure, last_error).lastErrorClass === "usage_limit"`, the blocking run replaces the presented one: its id, `status = "failed"`, its three timestamps, stop and wake flags, and its failure item. A blocking failure payload that fails to decode is treated as absent.
6. `latestRunForBackground` = null when there is no latest run or its status is `idle`, else `{ id, ordinal: 0, status }`. **The ordinal is always 0.**
7. `pendingBackgroundTasks = derivePendingBackgroundWork({ latestRun, providerThreads, turnItems: pending items, activeProviderThreadId, hasActiveRun: active_run_id !== null, pullRequests })`.
8. `runningSubagentCount = deriveRunningSubagentCount({ latestRun, providerThreads, turnItems: pending items without owedDelivery, activeProviderThreadId })`.
9. `blockedOnThreadWait = deriveBlockedOnThreadWait({ activeRun: running active run or null, turnItems: pending items })`.

`derivePendingBackgroundWork`, `deriveRunningSubagentCount` and `deriveBlockedOnThreadWait` come from `packages/shared/src/orchestrationV2PendingBackgroundWork.ts`, which was not read.

### 3.7 `shellFromState` (2465–2568): the wire shell

`shellFromState` is outside this range; it was read to complete this table. Source is the state from 3.6 unless stated.

| Field | Value |
|---|---|
| `createdBy`, `creationSource`, `id`, `projectId`, `title`, `providerInstanceId`, `modelSelection`, `runtimeMode`, `interactionMode`, `branch`, `worktreePath`, `lineage`, `forkedFrom`, `activeProviderThreadId`, `createdAt`, `archivedAt`, `settledOverride`, `settledAt`, `lastVisitedAt`, `deletedAt` | thread payload |
| `pullRequests` | `threadPullRequestsOf(thread)` |
| `linkedPullRequest`, `branchPullRequest`, `issues`, `activeOrderKey`, `historyOrigin`, `linkOrigin`, `delegatedFrom`, `workflowRun`, `handoff`, `toolOverrides` | thread payload, key omitted when `undefined` |
| `activeOrderAt` | present only when `activeOrderKey != null`; `thread.activeOrderAt ?? null` |
| `tags` | present only when non-empty |
| `unsettledAt`, `snoozedUntil`, `snoozedAt`, `pinnedAt`, `autoSettleDisabledAt`, `pinOrderKey`, `opens`, `titleRegeneration`, `lastTitleRegeneration`, `limitRecovery` | thread payload `?? null` |
| `latestRunId`, `latestRunRequestedAt`, `latestRunStartedAt`, `latestRunCompletedAt`, `latestRunStopRequested`, `latestRunBackgroundWake` | 3.6 steps 4–5 |
| `status` | `latestRunStatus` (`"idle"` with no run) |
| `activeRunId` | `active` run (`preparing`/`starting`/`running`) |
| `blockedOnThreadWait` | 3.6 step 9 |
| `activityRunStatus` | only `preparing`, `starting`, `running`, `waiting`, else null |
| `activityRunStartedAt` | `activity_run_started_at` |
| `lastError`, `lastErrorClass`, `lastErrorCode`, `usageLimitResetAt` | `threadErrorSummary(failure, last_error)` (`orchestrationV2ThreadError.ts:47`): `lastError = sessionError ?? failure.message ?? null`; the class, code and reset time come from the failure only when there is no session error or the session error equals the failure message |
| `pendingRuntimeRequest` | 3.6 step 3 |
| `pendingGuestMessageCount` | `pendingGuestMessageCount(thread.guestShare)` |
| `latestVisibleMessage` | always `null` |
| `latestUserMessageAt`, `latestUserAuthoredMessageAt`, `hasActionableProposedPlan` | 3.3 columns |
| `pendingBackgroundTasks` | 3.6 step 7 |
| `runningSubagentCount` | present only when > 0 or when some pending task has `kind === "subagent"` |
| `providerInstanceHistory` | `providerInstanceHistoryForShell` (2249): provider threads with `appThreadId === thread.id` and `ownerNodeId === null`, sorted by `createdAt` then `id.localeCompare`, distinct `providerInstanceId` in that order |
| `goal` | `goal` of the provider thread whose id is `thread.activeProviderThreadId`, else null |
| `itemCount` | `selectShellItemCounts.item_count ?? 0` |
| `visibleItemCount` | 3.8 |
| `updatedAt` | `thread.updatedAt` |

### 3.8 `visibleItemCount` arithmetic (`visibleItemCountForShell`, 2418; `itemCountThroughRun`, 2378)

For a thread that is not a run fork (`inheritedRunFork(thread) === null`), already visited, or whose source row was not loaded: `itemCount`.

For a run fork of `source` at run `R`:

```
visibleItemCount = inheritedPrefix + throughRun + 1 + itemCount
inheritedPrefix  = source is itself a run fork ? visibleItemCount(source) - source.itemCount : 0
throughRun       = (source.historyOrigin === "v1_import" ? source.runlessItemCount : 0)
                 + sum over source runs r with r.ordinal <= R.ordinal and
                   (fork.inheritedRunIds has r   when fork_run_ids_json is set,
                    else not isRolledBackBeforeFork(r.rolledBackAt, fork.createdAt))
                   of itemCountByRunId[r]
                 (0 if R is not among the source's runs)
```

The `+ 1` is the synthetic fork marker item. `readShellSnapshotRows` (11497–11506) and `getThreadShell` (12127–12143) load fork sources transitively with `includeDeleted: true`, so a deleted source still counts.

### 3.9 Snapshot envelope (`decodeShellSnapshot`, 11555–11602)

- `schemaVersion: ORCHESTRATION_V2_PROJECTION_SCHEMA_VERSION` (= 2, line 1088).
- `snapshotSequence: MAX(sequence) FROM orchestration_events WHERE application_event_version = 2 AND aggregate_kind = 'thread'` across **all** threads, `?? 0`. In the answer key this equals the highest stored event sequence (57 in `codex/codex_model_reroute`, which has 57 stored events).
- `threads`: target shells with `archivedAt === null`; `archivedThreads`: the rest. Both keep the SQL order (3.3). Fork sources loaded only for counting are not output.

---

## 4. Thread projection and snapshot reads

### 4.1 `getThreadProjection` (6802) **[replay core]**

`sql.withTransaction(readProjection(threadId, new Set()))`. Errors other than not-found and read errors become `ProjectionStoreReadError`. The assembly is in note 16.

### 4.2 `getThreadSnapshot` (8474) **[later]**

In one transaction: `getThreadProjection`; a thread with `deletedAt !== null` is reported as not found ("Deletion keeps the rows for surviving forks; a client reads the thread as gone"); `snapshotSequence = MAX(sequence)` of v2 thread events with `stream_id = threadId`, `?? 0`; returns `{ schemaVersion: 2, snapshotSequence, projection }`. Note the per-thread sequence here against the global one in the shell snapshot.

### 4.3 `getThreadSnapshotWindow` (10312) **[later]**

The client's bounded thread view.

1. `historyAnchor`: when `anchorItemId` is given, its thread is `anchorThreadId`, else the thread of any turn item with that id (`LIMIT 1`, any thread), else `threadId`.
2. `readProjection(threadId, new Set(), { rowLimit, userTurnLimit, deferWork, pruneOffWindowMessages, anchorItemId (only when the anchor is in this thread), historyAnchor })` (note 16).
3. Deleted → not found.
4. **Pending cards outlive the window:** every `approval_request`/`user_input_request` item on a pending runtime request's node with `$.requestId` equal to the request id, not already in `turnItems`, is appended, and `turnItems` is re-sorted by `ordinal`, then `id.localeCompare` (a locale compare, unlike the binary `turn_item_id` order everywhere in SQL).
5. Envelope as in 4.2.

### 4.4 `getThreadRecords` (8374) **[replay core]**

`sql.withTransaction(readCanonicalProjection(threadId, undefined, fields, filter))`, returning `{ thread, ...fields }`. Many reads in this range build on it.

---

## 5. Context reads used by command decisions

All open a transaction unless stated, and all map errors through `controlReadError` (not-found passes through, others become `ProjectionStoreReadError`). "Visible provider thread" below means the condition used at 7337–7342, 7657–7661 and 7720–7724: the row's `thread_id` is this thread, or its `owner_node_id` is in `nodesOwningProviderThreads(threadId)` (2641, note 16), or it is the provider thread of a subagent in this thread.

### 5.1 Turn start **[replay core]**

**`getTurnStartContext(threadId, runId)`** (6545), one transaction:

| Field | Query and order |
|---|---|
| `thread` | `getThread` (not-found error) |
| `runs` | all runs, `ordinal ASC` |
| `attempts` | all attempts, `run_id ASC, attempt_ordinal ASC` |
| `nodes` | only the root node of `runId` (`$.rootNodeId`), forced through `sqlite_autoindex_orchestration_v2_projection_nodes_1`, `node_id ASC` |
| `routableSubagents` | `{ childThreadId, providerThreadId }` of subagents with `origin = 'provider_native'` and `status = 'completed'`, `subagent_id ASC` |
| `providerThreads` | the thread's provider threads, `COALESCE(first_run_ordinal, 0), provider_thread_id` |
| `providerTurns` | the thread's provider turns, `provider_thread_id, ordinal` |
| `checkpointScopes` | only the scopes named by those nodes' `checkpointScopeId`, `ordinal_within_parent, scope_id` |
| `contextHandoffs` | the thread's handoffs, `rowid ASC` |
| `contextTransfers` | `(target_thread_id = thread AND type = 'fork')` or referenced by a handoff's `$.transferId`, `rowid ASC` |
| `turnItems` | only `runId`'s items (through `turn_items_run_ordinal_idx`), `ordinal, turn_item_id` |
| `providerSessions` | bound sessions, `updated_at, provider_session_id` |
| `messages` | the run's `userMessageId` and that of `unsentManualContinuationSource(run, { runs, attempts, providerTurns })` (`packages/shared/src/orchestrationV2ManualContinuation`, not read), `UNION` every message matching `DEFERRED_COMMAND_MESSAGE_CONDITION` (`deferredCommandMessage.ts`, not read); `created_at, message_id` |
| `hasConversation` | a user message exists whose `lower(trim($.text, JS whitespace)) <> '/compact'` or that has attachments; or `inheritsForkConversation` (549): a run fork inherits its source's conversation unless its fork transfer resolved to `portable_context` and the named handoff has no `history.messages` |

**`getTurnStartHistory(threadId, runIds?)`** (6665). `[]` for an empty `runIds`. Otherwise turn items of types `user_message`, `assistant_message`, `command_execution`, `error`, `run_interrupt_result`, `file_change`, `proposed_plan` (`HANDOFF_HISTORY_ITEM_TYPES`, 346), optionally limited to `runIds` (through `turn_items_thread_run_idx`), `ordinal, turn_item_id`. No thread check.

**`getProviderSwitchHistory(threadId, runIds?)`** (6694). Thread must exist; `[]` for an empty `runIds`; every item of the thread (or of `runIds`) in `ordinal, turn_item_id` order, decoded for the handoff types and `{ id, skipped: true }` for all other types. The `runIds` form writes `+ordinal` to stop SQLite using an ordinal index.

**`getInheritedBackgroundTurnItems({ threadId, currentProviderThreadId, currentRunOrdinal })`** (6755). Thread must exist. `{ id, runId }` of items of type `command_execution`/`dynamic_tool`/`subagent`, status `pending`/`running`/`waiting`, on the current provider thread, in an earlier run (`ordinal < currentRunOrdinal`) whose status is `interrupted`, `failed` or `cancelled`; `item.ordinal, turn_item_id`.

**`getNextTurnItemOrdinal(threadId)`** (8128): `MAX(ordinal) + 1` over the thread's items, `1` for none. No transaction.

### 5.2 Provider control and event ingestion **[replay core]**

- **`getPendingNativeUserInputs(threadId, providerTurnId)`** (7206). Pending `user_input` runtime requests of that provider turn whose `responseCapability.type !== "message"`; if none, `{ runtimeRequests: [], nodes: [], turnItems: [] }`. Otherwise their nodes and the provider turn's `user_input_request` items filtered to those request ids. **No `ORDER BY` on any of the three**, and no thread check.
- **`isNodeStored(node)`** (7295). Encodes the node and compares the string with the stored `payload_json` byte for byte. Inside a provider batch it caches the stored payload per node id in `ProviderBatchProjectionState.nodeReads` (including "absent").
- **`getProviderControlContext(threadId, { providerThreadId, providerTurnId, attemptId?, messageId? })`** (7328). Thread must exist. The visible provider thread, the provider turn (`thread_id` and id), the attempt and message if asked. `run` only when `messageId` was given and the turn was found: the first run by `ordinal` whose `$.activeAttemptId IS providerTurn.runAttemptId`.
- **`getRunningTurnContext(threadId)`** (7383). Thread must exist. The first run by `ordinal` with status `running`; its provider thread; the provider turn with `run_attempt_id = activeAttemptId`, `node_id = rootNodeId`, status `running`.
- **`getRunProviderRecords(threadId, runId, nodeId)`** (8390). `getThreadRecords(["runs","nodes"], { runIds, nodeIds })`, then provider threads, provider turns (by attempt) and attempts for the run's provider thread and active attempt. If no provider turn was found but the attempt names one, that turn is read by id: "A steered run's attempt can point at a provider turn that another attempt started."
- **`carryProviderTurnContextUsage(threadId, turn)`** (8422), used by `EventSink` for `claudeAgent` turns (note 01). Unchanged when `tokenUsage` is absent or `breakdown` is `[]`. When `breakdown` is absent, takes the breakdown of the provider thread's turn with a non-null `$.tokenUsage`, newest by `julianday($.tokenUsage.updatedAt) DESC, ordinal DESC`. Then `categories` = that breakdown without `kind: "messages"`, `fixed` = their token sum, and the new breakdown is `[]` if `fixed > usedTokens`, else `[...categories, { kind: "messages", tokens: usedTokens - fixed }]`.

### 5.3 Interrupt **[replay core]**

- **`hasUnpairedRunInterruptRequest(threadId, requestId, resultId)`** (7260): the request item exists with status not `cancelled` and the result item does not (missing or `cancelled`). No transaction, no thread check.
- **`hasRunInterruptRequest(threadId, runId)`** (7278): thread must exist; a `run_interrupt_request` item of the run with status not `cancelled` (through `turn_items_stop_request_idx`).

### 5.4 Runtime requests **[replay core]**

- **`getRuntimeRequest(threadId, requestId)`** (7312): thread must exist; by id or `undefined`.
- **`getRuntimeResponseContext(threadId, requestId)`** (7459): the request; its node; the first `approval_request`/`user_input_request` item on that node with `$.requestId = requestId` by `ordinal`; and the session only when `responseCapability.type === "live"`, bound to this thread, with `provider_session_id = capability.providerSessionId`.

### 5.5 Model and provider selection **[replay core]**

**`getThreadProviderContext(threadId, targetInstanceId?)`** (7418): the thread; bound sessions (`updated_at, provider_session_id`); and, only when a target instance is given, the provider threads that are either `thread.activeProviderThreadId` or the newest root provider thread (`owner_node_id IS NULL`) of this thread for that instance (`updated_at DESC, provider_thread_id ASC LIMIT 1`), returned `updated_at ASC, provider_thread_id ASC`.

### 5.6 Checkpoints and rollback **[replay core]**

- **`getCheckpointContext(threadId)`** (7505): thread must exist; three metadata lists: runs `{ id, ordinal, status }` by `ordinal`; scopes `{ id, runId, kind, cwd, label, repositoryPath }` by `ordinal_within_parent, scope_id`; checkpoints `{ scopeId, runId, ordinalWithinScope, appRunOrdinal, status, ref }` by `scope_id, ordinal_within_scope`; decoded by `decodeCheckpointContext`.
- **`getCheckpointRefresh(threadId, runId)`** (7554): per scope (`ordinal_within_parent, scope_id`), `{ id, cwd, hasCheckpointForRun }`, true when the scope's `$.repositoryPath` is text and a checkpoint row exists with `ordinal_within_scope = <run ordinal>` and `run_id = runId`. An unknown run gives false everywhere. **A run's checkpoint sits at `ordinal_within_scope` = the run's ordinal.**
- **`getCheckpointCaptureContext(threadId, { runId, scopeId }, { preservedCheckpoints? })`** (7617): thread `$.lineage.sideChat`, `$.projectId`, `$.worktreePath`; the run, its root node, the scope, the visible provider thread. `preservedCheckpointOrdinals`: `ordinal_within_scope` of the scope's checkpoints with `status = 'ready'` or (`status IN ('missing','error')` and `run_id IS NOT NULL`); with `preservedCheckpoints: "baselines"` only ordinals `0` and `max(0, run.ordinal - 1)`. `repositoryScopes`: the thread's scopes of `kind = 'manual'`, `scope_id ASC`. `repositoryScopesWithBaseline`: manual scopes with a preserved checkpoint at `max(0, (run?.ordinal ?? 0) - 1)`. **The baseline before run N is ordinal N − 1, floored at 0.**
- **`getCheckpointRollbackContext(threadId, { providerThreadId, checkpointId, scopeId })`** (7711). Thread, visible provider thread, checkpoint, scope. Returns the base context with empty lists (and no `discardedPlans`, no `rewindHandoff`) when any of these holds: no provider thread, its `providerSessionId` is null, no checkpoint or scope, `checkpoint.scopeId !== scope.id`, checkpoint `status === "stale"`, the provider thread is not `thread.activeProviderThreadId`, or its `providerInstanceId !== thread.modelSelection.instanceId`. Otherwise, with `targetOrdinal = checkpoint.appRunOrdinal ?? checkpoint.ordinalWithinScope`:

  | Field | Rule |
  |---|---|
  | `rewindHandoff` | only for a `root_run` scope and `isIntermediateCheckpointBaseline(checkpoint)`: if run `targetOrdinal` failed and run `targetOrdinal + 1` has `$.rootNodeId = checkpoint.nodeId` and a `$.contextHandoffId` in this thread, `findProviderHandoffAtRewindBoundary(providerThread, source, [handoff])` |
  | `targetAttempt` | `{ id, providerTurnId }` of the active attempt of the run at `targetOrdinal` that is not `rolled_back` |
  | `runsToRollback` | runs with `ordinal > targetOrdinal` and status `completed`, `interrupted`, `failed` or `cancelled`, by `ordinal`. Queued and active runs are not included |
  | `providerSession` | the bound session named by the provider thread |
  | `rolledBackAttemptIds` | attempts of runs already `rolled_back` (no order) |
  | `rootNodes` | root nodes of `runsToRollback`, `node_id ASC` |
  | `providerTurns` | the thread's turns on this provider thread, or with the target attempt's provider turn id, or with `run_attempt_id` = the target attempt; `provider_thread_id, ordinal` |
  | `discardedInlineHandoffs` | handoffs to this provider thread with `$.delivery.status = 'inline'` delivered into a rolled-back run (`$.delivery.runId`, or `target_run_id` when that is null), `rowid ASC` |
  | `discardedPlans` | plans not `superseded` whose `run_id` is rolled back, `plan_id ASC` |
  | `staleCheckpoints` | `ready` checkpoints with (this scope and `app_run_ordinal > targetOrdinal`) or (a `manual` scope and `ordinal_within_scope > targetOrdinal`), ordered with this scope first, then `scope_id, ordinal_within_scope` |
- **`getRunMessage(threadId, runId)`** (7883): the message named by the run's `$.userMessageId`.

### 5.7 Queue **[replay core]**

- **`canStartQueuedRun(threadId)`** (7993): thread must exist; true when it is not archived or deleted, has a `queued` run with `$.queueHeld IS NOT 1`, and has no run in `preparing`/`starting`/`running`/`waiting`.
- **`getHeldQueuedRuns(threadId)`** (8012): queued runs with `$.queueHeld IS 1`, `ordinal ASC`. No transaction or thread check.

### 5.8 Forks **[replay core]**

**`getForkSourceRunIds(threadId)`** (8352): `fork_run_ids_json` if stored; otherwise `json_group_array(run_id)` of the source thread's runs with `ordinal <=` the fork run's ordinal, excluding runs that were `rolled_back` with `julianday(completed_at) < julianday(fork.created_at)`. `"[]"` when the thread row is missing. **The fallback array has no `ORDER BY`**, so its order is SQLite's choice; callers that need an order must impose one (`forkMemberRunOrdinals` does, see 7.1).

---

## 6. Recovery, settlement and other background reads

### 6.1 `getRuntimeRecoveryProjection(threadId)` (6813) **[later]**

Used by `ProviderRuntimeRecoveryService` at boot. The thread row is read and decoded first (not-found error). Then ten section queries are combined into **one statement**: each is wrapped as `SELECT '<section>' AS section, payload_json, row_number() OVER () AS position FROM (<query>)`, all joined with `UNION ALL` and ordered `section, position`, so every section comes from the same SQLite snapshot ("one worker round trip"). There is no explicit transaction around the thread read and this statement.

"Active run" below means status `queued`, `preparing`, `starting`, `running` or `waiting`; "open background item" means a `command_execution`, `dynamic_tool` or `subagent` item in `pending`/`running`/`waiting`.

| Section | Rows | Order |
|---|---|---|
| `runs` | active runs; the newest run by ordinal; per provider thread of this thread with `pendingBackgroundTasks`, its latest ended run (not active, not `rolled_back`, not "never started": `$.startedAt` JSON null and no `$.restartContinuationOfRunId`), by `completed_at IS NULL DESC, completed_at DESC, ordinal DESC`; runs owning an open background item | `ordinal` |
| `attempts` | attempts of active runs | `run_id, attempt_ordinal` |
| `nodes` | status `pending`/`starting`/`running`/`waiting`, and one of: runless `root_turn`; node of a pending `user_input` request; node of an active run; node of an open background item; `$.subagentId` of an open `subagent` item; a `provider_native` subagent in `pending`/`running`/`waiting` | `COALESCE(started_at, ''), node_id` |
| `subagents` | status `pending`/`starting`/`running`/`waiting` and (`provider_native`, or run active, or referenced by an open `subagent` item) | `COALESCE(started_at, ''), subagent_id` |
| `providerSessions` | bound sessions that are live (not `stopped`/`error`), or `error` with `extensionStatuses`, or used by an active run's provider thread; plus sessions this thread detached (`session.thread_id = thread`, live, no binding left) | `updated_at, provider_session_id` |
| `providerThreads` | the thread's own, those owned by a node of this thread, and `provider_native` subagents' ones; kept if `active`, or with `pendingBackgroundTasks`, or used by an active run, or carrying an open item, or the run provider thread of an open item | `COALESCE(first_run_ordinal, 0), provider_thread_id` |
| `providerTurns` | status `pending`/`starting`/`running`/`waiting` and (attempt of an active run, or runless on a runless `root_turn` node in `pending`/`running`/`waiting`) | `provider_thread_id, ordinal` |
| `runtimeRequests` | `pending` | `created_at, runtime_request_id` |
| `messages` | `streaming = 1` messages of active runs | `created_at, message_id` |
| `turnItems` | status `pending`/`running`/`waiting` and (active run, or a background type, or a `user_input_request` for a pending `user_input` request, or runless on a runless open `root_turn`) | `ordinal, turn_item_id` |

The node subqueries for runless root turns accept `pending`/`running`/`waiting` but not `starting`, while the `nodes` section itself accepts `starting`.

### 6.2 `getUnreadableThreadIds()` (6384) **[later]**

Finds threads whose stored JSON no longer decodes. No non-test caller was found (`ProjectionRecovery.test.ts` uses it).

- Walks 16 tables (`threads`, `runs`, `run_attempts`, `nodes`, `subagents`, `provider_sessions`, `provider_threads`, `provider_turns`, `runtime_requests`, `messages`, `plans`, `turn_items`, `checkpoint_scopes`, `checkpoints`, `context_handoffs`, `context_transfers`) in pages of 500 by `rowid`, yielding between pages.
- A row that fails to decode marks: for sessions, every bound thread; otherwise its `thread_id` (for `context_transfers`, `source_thread_id` and `target_thread_id`). A bad provider thread also marks its owner node's thread and any subagent's thread using it.
- Run forks (`forkedFrom.type === "run"`) inherit unreadability from their source, transitively; a fork whose source thread row is missing is also marked. Node forks are not propagated.
- Returns only ids that exist in `threads`, sorted with JavaScript's default sort (UTF-16 code units). Errors become `ProjectionStoreSetupError`.

### 6.3 `getSettlementCandidates(threadId?)` (10971) **[later]**

Threads that auto-settle may consider. Latest run = newest non-silent run by `ordinal DESC, run_id DESC` (held and outlived runs are **not** excluded here, unlike the shell). Filters: not deleted, `$.archivedAt`, `$.settledOverride`, `$.pinnedAt`, `$.autoSettleDisabledAt` all null; a subagent child only if its parent is gone, archived or settled, or if its own run ended (or it has no run but has a task record) and no task for it is unfinished or has delivery `pending`/`claimed`; no active run; no pending request; no waiting link card still asking (later completed non-silent run, or later human user message, by text comparison of `updated_at`). Order `updated_at, thread_id`. The candidate is the thread plus `pinnedAt`, `autoSettleDisabledAt`, `snoozedUntil`, `snoozedAt` (`?? null`), `status`, `latestRunId` and timestamps, `latestUserMessageAt`, `latestResumingMessageAt` (user-authored, or agent with `creationSource = 'mcp'`), `activityRunStatus: null`, `activityRunStartedAt: null`, `pendingRuntimeRequest: null`, `pendingGuestMessageCount`, and `pendingBackgroundTasks` from `derivePendingBackgroundWork` with `hasActiveRun: false` and no active-run items.

### 6.4 Other **[later]**

- **`getOpenRemoteDelegatedTasks`** (11152): app-owned tasks with no child thread, `$.remoteChild` an object, and (`$.result` JSON null, or status `cancelled`/`interrupted` without `remoteChild.stoppedThere = true`, or `stoppedThere = false`) → `{ parentThreadId, taskId }`.
- **`getThreadsWithPullRequests(threadId?, { includeArchived? })`** (11188): threads with `$.pullRequests[0]` (same predicate as migration 123's index), `updated_at, thread_id`. A per-thread decode cache keyed by the SHA-256 of `payload_json`; a full sweep records its ids per mode and evicts cache entries in neither set. Returns `{ id, projectId, lineage, settledOverride, settledAt, handoff?, pullRequests ?? [] }`.
- **`getPullRequestSnapshot({ threadId?, unsettledOnly = false })`** (11610): rows and the global sequence in one transaction, decoded after; `pullRequests` through `threadPullRequestsOf`.
- **`getAgentAwarenessSnapshot(threadId?, { completedAfter? })`** (11700): shell rows (section 3) reduced to `AgentAwarenessThread`. With `completedAfter` and no thread, candidates are live top-level threads (`mayBeLiveSql`, 11655) or ones whose executed run completed after `completedAfter` (text comparison), plus live subagent children, which are placed after the others. Run and count maps are empty.

---

## 7. Timeline index, its cache, and history and timeline paging **[later]**

None of this feeds `getThreadProjection` or the shell snapshot.

### 7.1 The timeline index (`readTimelineIndex`, 8507)

- Reads `runs` and `attempts` through `getThreadRecords`, then every item's index columns (`id, run, node, parent_item_id, type, status, ordinal`; `inputIntent` and `createdBy` for user messages; `messageId` for user and assistant messages), `ordinal, turn_item_id`. With `includeAttempts`, also `inline_work_output` and the latest attempt (`attempt_ordinal DESC`) for the item's run and root node (`COALESCE(node.root_node_id, item.node_id)`).
- `local` rows have `visibility: "local"`; `visible` is `local` filtered by `createOrchestrationV2TurnItemVisibility({ runs, attempts, items })`.
- For a run fork whose source is not already visited: the source's index is read recursively. If the source run exists, the inherited rows are the source's `visible` rows that came from further up (item thread not the source, or `type === "fork"`) followed by the source's `local` rows passing `createInheritedTurnItemVisibility` and `isTurnItemAtOrBeforeRun({ historyOrigin, itemRunId, runOrdinalById: forkMemberRunOrdinals(sourceRuns, getForkSourceRunIds(thread)), sourceRunOrdinal })`. Then one synthetic marker from `makeForkMarkerTurnItem`, then this thread's own visible rows. `threadIds` lists the thread and every ancestor.

### 7.2 Cache (`readSnapshotTimelineIndex`, 8659; declared 2774)

A `Map` keyed `` `${includeAttempts ? "work" : "plain"}:${threadId}` ``, least recently used first, capped at **8** entries (`TIMELINE_INDEX_CACHE_LIMIT`). An entry is reused only if `latestThreadEventSequence` (the highest v2 thread event sequence over the index's `threadIds`, through `idx_orchestration_events_agent_stream_sequence`) equals the stored sequence. `apply` also deletes every entry whose `threadIds` contains the event's thread (2783–2785). `searchThread` and `searchThreadStream` call `makeThreadFind` over `readTimelineIndex(...).visible` (8681), bypassing that **index** cache. `ThreadFind.ts:282–370` maintains a separate cache of rendered text and completed scans, checked against the revision of the thread and its fork sources.

### 7.3 Local windows (`openLocalTimeline`, 8850)

Reads part of a thread's timeline without indexing all of it. Returns null (forcing the full index) when a current full index is cached or the thread is a run fork that is not a side chat. It computes which rows are hidden without reading the thread: every row of a `rolled_back` run, the `user_message` of a `queued` run or of a `cancelled` run that never started, and the `run_interrupt_result` of runs with a superseded attempt that were not stopped or rolled back. `visibleBefore(ordinal, itemId)` = raw count of rows before `(ordinal, itemId)` minus hidden rows before it (compared with `Buffer.compare`, byte order).

### 7.4 History pages (`readThreadHistoryPage`, 9373; `selectHistoryPageInWindow`, 9066; `readDetachedHistoryPage`, 9926; `getThreadHistoryPage`, 10038)

- Modes: `deferred`, `deferred-turns`, `work`, `detached`, `detached-turns`. Fold mode is `turn` for `*-turns` modes unless `conversationOnly`. A non-work jump (`throughEntryId` given) reads the whole index; other requests try a local window first.
- The cursor (`decodeThreadHistoryCursor`, `threadHistoryPaging.ts`, not read) carries `st` (thread), `si` (item id), `o` (ordinal), `dt` (deferred-turn expansion) and `ds` (subagents in that expansion).
- Windows grow: work pages page backward in chunks starting at `OLDER_THREAD_HISTORY_PAGE_POLICY.maxItems + 2` (152) and doubling; other pages start `THREAD_HISTORY_TURN_SNAPSHOT_ROW_LIMIT` rows below the cursor and double, widening to whole runs that fold work.
- Second pass: rows are materialised newest first within `policy.maxEncodedBytes`, counting each assistant message (for `dt`) and subagent payload once, and keeping the first row over budget so the selector emits a continuation; then `selectRecentTimelineWindow`. Missing `run_interrupt_request` rows are prepended when a `run_interrupt_result` is on the page. Items are passed through `projectTurnItemForWire`.
- Result: `{ snapshotSequence (this thread's events only), items, nextCursor, hasMoreHistory, hasEarlierUserMessage?: true, deferredTurn?: true, subagents?, messages? }`.
- Detached pages apply only to threads that are not run forks (side chats included in the exclusion here), when the target is more than `THREAD_HISTORY_DETACH_MIN_ROWS` (1,000) rows before the cursor. They end `THREAD_HISTORY_DETACHED_LEAD_ROWS` (350) rows past the target, or at a human turn start within that range, and retry at `THREAD_HISTORY_DETACHED_TRAILING_ROWS` (30) if the first page does not reach the target. The returned page drops `hasEarlierUserMessage` and adds `detached: true`.

### 7.5 Timeline pages (`getTimelinePage`, 10186)

Options `limit`, `afterPosition`, `beforePosition`, `itemId`, `view`, `attachmentId`. Positions are indices in the visible index. The default view keeps `user_message`, `assistant_message` and `proposed_plan`; `view: "activity"` keeps everything. `attachmentId` keeps user messages carrying that attachment. Unlike history pages, items are decoded with `decodeTurnItemPayload` and **not** passed through `projectTurnItemForWire`. A row whose payload disappeared fails with `"Timeline item disappeared during snapshot"`.

### 7.6 Fold metadata (`readTurnFoldItemMeta`, 8689)

For the runs chosen for folding, per item: bounded assistant text (`boundAssistantFoldTextSql`), `phase`, `delivery: "async"`, `streaming`, `hasAttachments`, `isWorkflowSubagent`, dynamic tool `toolName`, `hasQuestionAnswer`, and `isWorkspacePreparation` for a `command_execution` whose `$.input` is exactly `"Preparing workspace"`.

---

## 8. Small reads, counts and lists

| Lines | Method | Behaviour | Tag |
|---|---|---|---|
| 7181 | `hasProviderThread(threadId, providerThreadId)` | provider thread id exists anywhere (the thread id is used only for the error) | replay core |
| 7247 | `getPlan(threadId, planId)` | thread must exist; plan or `undefined` | replay core |
| 7978 | `getRun(threadId, runId)` | thread must exist; run or `undefined` | replay core |
| 8023 | `getMessageCount` | `COUNT(*)` of messages | later |
| 8034 | `getTranscriptByteFloor(threadId, limit)` | tool rows = `command_execution`/`dynamic_tool` items outside rolled-back runs. 0 if their total `octet_length(payload_json)` is ≤ `limit`, else the sum of `octet_length` of every text leaf under `$.output` (`json_tree`, skipping invalid JSON) | later |
| 8065, 8072 | `getRunCount`, `getSubagentCount` | `COUNT(*)` | later |
| 8079 | `listAppOwnedChildThreadIds` | app-owned child thread ids, `COALESCE(started_at, ''), subagent_id`, first occurrence kept | later |
| 8090 | `listLiveNestedThreads` | non-deleted threads with the same `$.lineage.rootThreadId`, a parent, and subagent relationship or side chat; `thread_id` order | later |
| 8114 | `hasPendingDelegatedCompletion(childThreadId)` | an app-owned task for the child with no `$.result`, or delivery `claimed` while the owner run's `delegatedCompletion` is open with a delivery object | later |
| 8135 | `getTurnItem({ threadId, itemId })` | item or null. **Enrichment:** a `notification` item with blank `detail` and a run gets `truncatedCommandNotificationPrefix(item)`; if exactly one distinct trimmed `$.input` among earlier (`ordinal <`) `command_execution` items of the same run and provider thread starts with that prefix (`LIMIT 2`), `detail` is set to it | replay core |
| 8273 | `getThreadAttachmentIds(threadId, { includeShownByLiveFork? })` | attachment ids a deletion may free: message attachments, render outputs (`htmlRender`, MCP app output, `preview_recording_stop`), question-answer files, pending guest uploads, minus what live run forks still show (`lastRunsShownByLiveForks`, recursive over fork transfers; runless rows count as ordinal −1) | later |
| 8335 | `getMessagesById(threadId, ids)` | `Map` by id | replay core |
| 11252 | `getThreadWorktreePaths` | non-deleted (and non-archived unless asked) threads with a worktree path | later |
| 11836 | `listActiveSubagentThreadIds` | active subagent children, `ORDER BY updated_at` only | later |
| 11852 | `findAppOwnedTaskThreadId(taskId)` | parent thread of an app-owned task | later |
| 11860 | `countThreads` | non-deleted threads | later |
| 11867 | `countArchivedThreadMessages` | per archived thread, non-streaming user and assistant messages | later |
| 11884 | `listActiveShellIndex` | active threads with lineage, `delegatedFrom` (title defaults to `""`), settled fields, pin fields, `snoozedUntil`, `mayBeLive`, `hasRemoteTasks`; `updated_at, thread_id` | later |
| 11961 | `listActiveThreads(projectId?)` | similar list with title and `workflowStep: true`; **no `ORDER BY`** | later |
| 12028, 12046 | `getThreadLinkMetadata`, `getThreadTitles` | by ids, non-deleted | later |
| 12058 | `findGuestShareThreadId` | by `$.guestShare.id` | later |
| 12070 | `listOlderSettledThreads({ before, projectIds, limit })` | settled top-level threads below a `(settledAt, threadId)` cursor, `settled_at DESC, thread_id ASC`; with `limit = 0` returns per-project counts instead | later |

`getDelegatedChildControls(threadId, { taskIds, windowSize })` (7901) **[later]** reads user messages for delegated tasks, subagents and provider threads, then a window of runs ordered `(completed_at IS NULL) DESC, completed_at DESC, ordinal DESC, run_id DESC LIMIT windowSize` (spelled to match migration 84's index), plus active runs, the runs of `taskIds` and cancelled runs at or after the window's oldest `completed_at` (or every run when the window ends in unfinished runs), then repeatedly fetches wake runs referenced by delegated-completion messages until none are missing. Runs are returned sorted by ordinal with `runsFloor`.

---

## 9. Differences between the SQL shell and the in-memory shell **[replay core]**

The overview says the projection fold exists twice. The same is true of the shell: `threadShellFromProjection` (2037, in memory, from a full projection) and the SQL path of section 3. The only non-test caller of `threadShellFromProjection` found is `Orchestrator.ts:7908`, which reads `lastErrorClass`. The verifier compares the SQL path. Differences found by reading both:

1. **Usage-limit override.** In memory, `usageLimitRunPresentedAsLatest` (`orchestrationV2ThreadError.ts:118`) presents the blocked run only when some non-silent run has a higher ordinal. The SQL path overrides whenever the blocked run's failure has class `usage_limit`. When no higher run exists the two usually agree, because the blocked run is then also the presented run.
2. **Silent runs and the blocked run.** In memory, silent runs are removed before `latestExecutedRun`. In SQL, the `blocked` subquery does not exclude silent runs. If the latest executed run is a silent idle compaction, SQL finds no blocked run, while the in-memory path may find an earlier failed one.
3. **Background wake.** In memory: source kinds `background_task`, `command`, `monitor`, any `source.work`. SQL: adds `background_command` and requires `source.work IS NULL`, to match the stored legacy encoding. Whether decoding maps the legacy form onto the in-memory one was not checked.
4. **Waiting cards.** In memory, every waiting item passing `waitsOnUser` is considered: link cards need both the user-authored and the later-completed-run checks; secret cards need their run to be a live non-silent run. In SQL, only the newest secret card (run in an active status, silent runs not excluded) and the newest link card that passes the later-run check are read; the user-authored check is then applied to that one card. An older link card that would still qualify is lost when the newest one fails that check. The later-run check is a text comparison in SQL and `DateTime.isGreaterThan` in memory.
5. **Tie-breaks.** SQL adds `runtime_request_id DESC` (pending request), `message_id DESC` (latest user message) and `provider_session_id DESC` (session error); the in-memory sorts are stable sorts over projection order.
6. **Session for `lastError`.** In memory: the projection's `providerSessions` filtered by the thread's instance. In SQL: sessions bound to the thread with that instance. Which sessions `readProjection` includes was not checked.
7. **`itemCount`.** In memory: `activeLocalTurnItems(projection).length` (visibility-filtered own items). In SQL: count tables minus rolled-back runs and held queued input. The visibility rules (7.3) also hide the `run_interrupt_result` of a run with a superseded attempt; the SQL count does not subtract it. In the answer key the two agree in all 206 rows, so either no recording reaches that case or the visibility rule does not apply there; not determined.
8. **`visibleItemCount`.** In memory: `projection.visibleTurnItems.length`. In SQL: the arithmetic of 3.8. They agree in the answer key.
9. **Inputs to the shared derivations.** In memory, `derivePendingBackgroundWork` and `deriveRunningSubagentCount` receive the real latest run and the `runs` list. In SQL they receive `{ id, ordinal: 0, status }`, no runs, `hasActiveRun`, and a pre-filtered item list that includes owed-delivery items with status rewritten to `waiting` and, for running runs, `file_change`/`file_search`/`web_search`/`compaction` items. How these inputs change the results depends on `orchestrationV2PendingBackgroundWork.ts`, which was not read.

---

## 10. Transactions, connections and timing

- **Reader connection.** Every service method except `apply` and `carryProviderTurnContextUsage` is wrapped in `NodeSqliteClient.readOnly` (12205–12288). From `packages/shared/src/nodeSqliteClient.ts` (lines 42–52 read): the read runs on the read-only connection, but "existing write transactions retain the writer", so a read made inside a write transaction sees that transaction's uncommitted state.
- **Snapshot consistency.** Most multi-query reads use `sql.withTransaction`. Exceptions: `readShellSnapshot` (rows read with no transaction, decoded later), `getRuntimeRecoveryProjection` (thread row read separately from the single combined statement), and the plain single-statement reads.
- **Decode outside the reader.** `readShellSnapshot` and `getPullRequestSnapshot` decode after the read so the reader is released first.
- **Caches.** The timeline index cache (7.2, invalidated by `apply` and checked by event sequence), the pull request decode cache (6.4, keyed by payload digest), and `ProviderBatchProjectionState.nodeReads` inside a provider batch (5.2). None affects the projection or shell contents.
- **Timing.** Nothing in this range reads the clock. Timestamps compared in SQL are compared as text (`requested_at >`, `updated_at >`, `completed_at >`) except where `julianday` is written (`presentedShellRunId`, `getForkSourceRunIds`, `carryProviderTurnContextUsage`). Text comparison is correct only while every stored timestamp has the same ISO format; `listOlderSettledThreads` says so explicitly (12073).

---

## 11. Literal constants

| Constant | Value | Where |
|---|---|---|
| `ORCHESTRATION_V2_PROJECTION_SCHEMA_VERSION` | 2 | 1088; every snapshot envelope |
| `IDLE_COMPACTION_TEXT` | `"/compact"` | contracts 693; 6633, 10403 |
| JavaScript trim characters | 9, 10, 11, 12, 13, 32, 160, 5760, 8192–8202, 8232, 8233, 8239, 8287, 12288, 65279 | 10401 |
| next turn item ordinal | `MAX(ordinal) + 1`, or 1 | 8128 |
| checkpoint ordinal of run N | N; baseline before it `max(0, N - 1)` | 7586, 7668, 7676 |
| rollback target | `appRunOrdinal ?? ordinalWithinScope` | 7768 |
| shell `latestRun.ordinal` passed to derivations | 0 | 11396, 11138 |
| fork marker in `visibleItemCount` | `+ 1` | 2460 |
| runless row run ordinal (attachments) | −1 | 8209 |
| `getUnreadableThreadIds` page | 500 rows | 6474 |
| `TIMELINE_INDEX_CACHE_LIMIT` | 8 | 2774 |
| `HANDOFF_HISTORY_ITEM_TYPES` | `user_message`, `assistant_message`, `command_execution`, `error`, `run_interrupt_result`, `file_change`, `proposed_plan` | 346 |
| `"Preparing workspace"` | workspace preparation command input | 8735 |
| `THREAD_HISTORY_INLINE_WORK_ITEM_LIMIT` | 150 | `threadHistoryPaging.ts:34` |
| `OLDER_THREAD_HISTORY_PAGE_POLICY` | `maxUserTurns` 40, `maxItems` 150, `maxTurnItems` 1,000, `maxRawTurns` 300 (further fields not read) | `threadHistoryPaging.ts:40` |
| `THREAD_HISTORY_TURN_SNAPSHOT_ROW_LIMIT` | `THREAD_HISTORY_PAGE_POLICY.maxTurnItems + 2` (that policy not read) | `threadHistoryPaging.ts:65` |
| `THREAD_HISTORY_DETACH_MIN_ROWS`, `_DETACHED_LEAD_ROWS`, `_DETACHED_TRAILING_ROWS` | 1,000, 350, 30 | `threadHistoryPaging.ts:1025–1031` |
| ReadError thread id for shell reads | `"thread:shell"` | 11476 |

---

## 12. Corrections and additions to other notes

- **Note 01** says the shell is "SQL row selection (~10396–11700, not read) plus `threadShellFromProjection` (2037) / `shellFromState` (2465)". More exactly: the served shell (`getShellSnapshot`, `readShellSnapshot`, `getThreadShell`) is SQL rows → `shellThreadStateFromRow` → `shellFromState`. `threadShellFromProjection` is a second, in-memory derivation that is used by `Orchestrator.ts:7908` only. The two differ (section 9). The verifier's `shellSnapshot` is the SQL one.
- **Note 01** lists the fold as existing twice (`applyToProjection` and SQL `apply`). Add: item counts for the shell are maintained by **SQLite triggers** on `turn_items` and `runs` (`turn_item_counts`, `thread_item_counts`), not by `apply`. A Rust server that opens the existing database inherits them; one that writes its own schema must reproduce them or compute counts another way.
- **Note 10**: `docs/upstream/schema-head-133.sql` already contains the triggers and indexes this range names (`turn_items_thread_run_idx`, `turn_items_stop_request_idx`, `turn_items_conversation_idx`, `turn_items_user_message_idx`, `turn_items_waiting_link_idx`, `turn_items_shell_pending_idx`, `turn_items_queued_input_idx`, `turn_items_message_ordinal_idx`, `runs_thread_status_idx`, `runs_run_status_idx`, `runs_hidden_items_idx`, `nodes_live_idx`, `provider_threads_owner_idx`, `subagents_settled_idx`, `messages_run_idx`, `idx_orchestration_events_agent_stream_sequence`). Several queries force these with `INDEXED BY`, which fails if the index is missing, so the Rust server must keep the schema's index names.
- **Overview, findings**: "Compare final projections, not event logs" stands. Add that `snapshotSequence` in the shell snapshot is the **global** highest v2 thread event sequence, and in thread snapshots the per-thread one. Both depend on how many events were written, which note 01 says depends on timing (batching, dropped snapshots). `verifier/volatile.json` lists `/shellSnapshot/snapshotSequence` as varying for 2 files (the two Claude background-subagent races) and stable for the rest, so upstream's own event count is reproducible on those recordings; whether a Rust server that batches differently will match it was not checked.

---

## 13. Exactly what was read

**Read line by line:** `apps/server/src/orchestration-v2/ProjectionStore.ts` lines 6174–12290 (6174–6382, `getRecoveryThreadIds`, was read to find the start of the range; it belongs to note 16 and is not described here).

**Read outside the range, only as far as needed:**

- `ProjectionStore.ts` 330–370 (`HANDOFF_HISTORY_ITEM_TYPES`, routable subagent type), 540–565 (`inheritsForkConversation`), 1088 (`ORCHESTRATION_V2_PROJECTION_SCHEMA_VERSION`), 1690–1720 (`decodeRows`), 1745–1770 (`activeLocalTurnItems`), 2015–2248 (`waitsOnUser`, `linkCardStillAsks`, `threadShellFromProjection`), 2249–2586 (shell helpers, `shellFromState`, `INLINE_WORK_OUTPUT`), 2602 (`LIVE_NODES_INDEX`), 2641 (name of `nodesOwningProviderThreads` only), 2770–2795 (cache declaration and the start of `apply`), 5821–5850 (the start of `readProjection`), and the `ProjectionStoreV2Shape` entry for `readShellSnapshot` (786–791).
- `packages/shared/src/orchestrationV2ThreadError.ts`, the whole file (152 lines).
- `packages/shared/src/nodeSqliteClient.ts` 39–74 and 210–232.
- `apps/server/src/orchestration-v2/threadHistoryPaging.ts` 34–44, 65 and 1025–1040 (constants only).
- `packages/contracts/src/orchestrationV2.ts` 693 (`IDLE_COMPACTION_TEXT`).
- `apps/server/src/orchestration-v2/Orchestrator.ts` 18995–19000 and 19029–19031 (the projection and shell pass-throughs).
- `apps/server/src/orchestration-v2/testkit/OrchestratorScenario.ts` around lines 732–786 (which calls build `result`).
- `docs/upstream/schema-head-133.sql` 765–967 (count tables, triggers, indexes).
- `verifier/upstream-dump/TaliaDump.ts` 150–200, and every file in `verifier/expected/` through the checks in section 2.
- Callers were located by grep only; their code was not read.

**Not read:** `readCanonicalProjection` and the rest of 1–6173 (note 16); `packages/shared/src/orchestrationV2PendingBackgroundWork.ts` (`derivePendingBackgroundWork`, `deriveRunningSubagentCount`, `deriveBlockedOnThreadWait`); `pendingRuntimeRequestSummary`, `secretRequestAsPendingInput`, `pendingGuestMessageCount`, `threadPullRequestsOf`, `idleCompactionOf`, `orchestrationV2RunWorkStartedAt`; `createOrchestrationV2TurnItemVisibility`, `createInheritedTurnItemVisibility`, `isTurnItemAtOrBeforeRun`, `forkMemberRunOrdinals`, `makeForkMarkerTurnItem`, `inheritedRunFork`, `isRolledBackBeforeFork`; `isIntermediateCheckpointBaseline`, `findProviderHandoffAtRewindBoundary`, `decodeCheckpointContext`; `unsentManualContinuationSource`; `deferredCommandMessage.ts`; `truncatedCommandNotificationPrefix`; the rest of `threadHistoryPaging.ts` (page selection, cursors, fold planning); `makeThreadFind`; `threadHtmlRenderAttachmentIds`. Statements about these come only from how this range calls them.
