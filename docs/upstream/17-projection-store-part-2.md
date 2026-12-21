> Read at upstream `5c94125b`, corrected against `e6cb4d2b65` (the pin). Line numbers are the pin's; `~` marks an approximate or changed range.

# ProjectionStore.ts lines 7463–14247: reads, the shell snapshot and paging
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07; corrected against e6cb4d2b65 on 2026-12-21 from the diff and the code around each change
- Scope: `apps/server/src/orchestration-v2/ProjectionStore.ts` lines 7463–14247 (end of file) at the pin (6384–12290 at the old commit, read line by line)
- Pass: second pass

All line numbers refer to `apps/server/src/orchestration-v2/ProjectionStore.ts` unless another file is named. Table names drop the `orchestration_v2_projection_` prefix (`runs` means `orchestration_v2_projection_runs`). Contract types are in `packages/contracts/src/orchestrationV2.ts`.

`getRecoveryThreadIds` (7234–7461) belongs to note 16. This note starts at `getUnreadableThreadIds` (7463).

**What is not here.** This range contains no projection writes. `apply` (the SQL fold, 3130–4222), `readCanonicalProjection` (5373) and `readProjection` (6752), which build the wire thread projection, are all in note 16's range. The only write-adjacent pieces here are `isNodeStored` (8695) and the timeline cache that `apply` clears (section 7). What this range does hold is everything the server reads back: the shell snapshot, the context reads that command decisions use, and history paging.

**Tags.** Each section is marked **[replay core]** when the 8 recorded commands (`thread.create`, `message.dispatch`, `run.interrupt`, `runtime-request.respond`, `checkpoint.rollback`, `queued-run.cancel`, `thread.model-selection.set`, `thread.fork`) or the verifier's final read depend on it, and **[later]** otherwise. Callers were found by grepping `apps/server/src` outside tests (section 1); the tag says which commands a caller serves only where the caller's name makes that plain. Where it does not, the tag says so.

## Changed since 5c94125b

**What a conversation sees**
- **Shell:** three new fields: `latestRunQuiet` (a completed scheduled run that said nothing), `handoffBlocked` (some run is queued or active) and `group`. A provider-native subagent thread with no run shows activity from its runless `root_turn` node. `messageCount` is gone.
- **Turn start** (5.1) no longer loads every run, attempt and provider turn. With a native provider thread it loads a bounded set and says so (`omittedCompletedRuns`); it loads everything only when a retry, interruption or ordinal decision could need it.
- **Pending requests at turn end:** `getPendingNativeUserInputs` became `getPendingNativeRequests`, which returns approvals as well as questions, so they can be cleared when the provider turn ends (5.2).
- **Rollback context** has `hasActiveRun`, and counts every non-stale later checkpoint as stale, not only `ready` ones (5.6).
- **Recovery** also reads parked `idle` subagents (6.1). **Auto-settle** candidates include snoozed threads that were reopened, and an idle native subagent that reported back counts as finished (6.3).
- `carryProviderTurnContextUsage` is gone (the adapters supply usage; see note 16).

**How it reads** (same results unless said)
- Fork item counts for the shell are computed by a recursive SQL read plus `shellForkCounts`; fork sources are no longer loaded as shell states (3.8).
- Handoff history is read in payload pages and compacted (5.1).

**New reads, not used by an ordinary conversation:** `getPendingHandoffSnapshot` (thread moves), `getLiveSessionCwds`, `getCheckpointScopeCwds`, `getRestoreIsolationThreads` (restore safety), `findWelcomeThreadId`, `getPullRequestThreadContext`, `getHandoffItems`, `getTurnItemTail`, `getNodeErrorItems`, `sumTurnStartHistory`, `isRunShownByLiveFork`, `readDetachedPrompt` (history gap).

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

"Callers" lists non-test files under `apps/server/src` that called the method at the old commit (not re-grepped). Read methods are wrapped by `readOnReader` (14147), see section 10.

| Lines | Function | Callers (as of the old commit) | Tag |
|---|---|---|---|
| 7463–7622 | `getUnreadableThreadIds` | none outside tests | later |
| 7627–7939 | `turnStartRecords`, `getTurnStartContext` | ProviderTurnStartService | replay core |
| 7944–8169 | history reads: `visitHistory`, `getTurnStartHistory`, `getHandoffItems`, `getProviderSwitchHistory`, `getTurnItemTail`, `getInheritedBackgroundTurnItems` | ProviderTurnStartService, Orchestrator | replay core (provider switch) |
| 8171–8180 | `getThreadProjection` | Orchestrator (and the verifier) | replay core |
| 8182–8541 | `getRuntimeRecoveryProjection` | ProviderRuntimeRecoveryService | later (restart recovery) |
| 8543–8589 | `selectThread`, `getThread`, `findThread`, `hasProviderThread`, `requireThread` | many | replay core |
| 8591–8645 | `getPendingNativeRequests` | ProviderEventIngestor | replay core |
| 8647–8726 | `getPlan`, `hasUnpairedRunInterruptRequest`, `hasRunInterruptRequest`, `isNodeStored`, `getRuntimeRequest` | ProviderEventIngestor, Orchestrator, turn start and run execution | replay core |
| 8728–8910 | control, running-turn, provider and runtime-response contexts | Orchestrator, ProviderSessionManager, ProviderTurnControlService | replay core |
| 8912–9304 | checkpoint context, refresh, capture and rollback contexts | checkpoint services | replay core |
| 9306–9450 | `getRunMessage`, `getDelegatedChildControls`, `getRun`, `canStartQueuedRun`, `getHeldQueuedRuns` | Orchestrator | replay core (queue) |
| 9452–9786 | counts, child lists, `getTurnItem`, attachment ids | many | mixed, see section 8 |
| 9788–9887 | `getMessagesById`, `getForkSourceRunIds`, `getThreadRecords`, `getRunProviderRecords`, `getRunCardRecords` | Orchestrator and others | replay core |
| 9889–9917 | `getThreadSnapshot` | ws, http, Orchestrator | later (client), see 4.2 |
| 9919–10442 | timeline index, its cache, `getPullRequestThreadContext`, fold metadata | | later |
| 10443–11742 | local windows and history pages | ws, http, guest, peer | later |
| 11745–11992 | `getTimelinePage` | | later |
| 11996–12184 | `readDetachedPrompt`, `getThreadSnapshotWindow` | ws, http, ThreadMessageIntake, guest | later (client) |
| 12187–12856 | shell SQL builders and `shellForkCounts` | internal | replay core |
| 12858–13162 | `getSettlementCandidates`, remote tasks, pull request and worktree lists | settlement, reactors | later |
| 13164–13361 | `shellThreadStateFromRow`, `shellActivity` | internal | replay core |
| 13366–13481 | `getLiveSessionCwds`, `readShellRows`, `decodeShells`, `readShellSnapshot` | ws, http, project services | replay core |
| 13483–13742 | `getPullRequestSnapshot`, `getAgentAwarenessSnapshot` | | later |
| 13744–13747 | `getShellSnapshot` | Orchestrator (and the verifier) | replay core |
| 13749–14085 | handoff snapshot and small lists | | later |
| 14087–14092 | `getThreadShell` | about 35 files | replay core |
| 14094–14145 | checkpoint folder and restore-isolation reads | restore safety | later |
| 14147–14247 | `readOnReader` and the service object | | |

---

## 2. What the verifier reads from this range **[replay core]**

`apps/server/src/orchestration-v2/testkit/OrchestratorScenario.ts` builds the answer key's `result` from two calls (scenario lines 878, 753, 779–786 of that file):

- `shellSnapshot` and `capturedShellSnapshots` come from `orchestrator.getShellSnapshot()` with no options. `Orchestrator.ts:20877` passes this straight to `projectionStore.getShellSnapshot(options)` (13744). So **the shell in the answer key is the SQL-derived shell of section 3**, not `threadShellFromProjection` (2375).
- `projections` come from `orchestrator.getThreadProjection(threadId)` → `projectionStore.getThreadProjection` (8171) → `readProjection(threadId, new Set())` (5821, note 16) inside a transaction.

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
| `getShellSnapshot(options?)` | 13744 | rows read inside `sql.withTransaction`, decoded after | all matching threads |
| `readShellSnapshot(options?)` | 13477 | **no transaction**; returns `Effect<Effect<Snapshot>>`: the outer effect reads rows on the reader, the inner one decodes later | same |
| `getThreadShell(threadId)` | 14087 | one transaction; returns `null` if the thread row is missing or deleted | one thread |

`ShellSnapshotOptions` fields used: `location` (`"active"` → `archived_at IS NULL`, `"archive"` → `IS NOT NULL`), `projectId`, `unsettledOnly`, `familyOf`, `worktreePath`, `threadIds`, and new `activityCandidatesOnly` (threads with a queued or active run or a live runless root turn) and `groupId`. The verifier passes none.

### 3.2 SQL predicates that mirror in-memory helpers

- **`isIdleCompactionMessage(alias)`** (12193). True when `role = 'user'`, `lower(trim($.text, <chars>)) = IDLE_COMPACTION_TEXT` (`"/compact"`, contracts `orchestrationV2.ts:733`), `$.attachments` is empty or absent, and either `$.idleCompaction IS NOT NULL` or (`$.createdBy = 'agent'` and `$.creationSource = 'server'`). The trim characters are JavaScript's whitespace: code points 9, 10, 11, 12, 13, 32, 160, 5760, 8192–8202, 8232, 8233, 8239, 8287, 12288, 65279. Mirrors `idleCompactionOf`.
- **`isSilentShellRun(alias)`** (12209). `status <> 'failed'`, the run's `$.userMessageId` message is an idle compaction, and the run has no `compaction` turn item with status `failed`. Mirrors `isSilentRunForShell` (2633).
- **`presentedShellRunId(thread)`** (12226), the run the shell presents as latest. Newest by `ordinal DESC, run_id DESC` among runs that are not (`queued` and `$.queueHeld IS 1`), not silent, and not "outlived before start": `cancelled` with `$.startedAt IS NULL`, `completed_at IS NOT NULL`, where some earlier run (lower ordinal, status not `queued`, not silent) has `completed_at IS NULL` or `julianday(completed_at) >= julianday(candidate.completed_at)`. Mirrors `latestUnheldRun` and `outlivedBeforeStart` (`packages/shared/src/orchestrationV2ThreadError.ts:217–242`).
- **`isBackgroundWakeShellRun(alias)`** (12261). The run's user message has `$.notification.source.kind` in `background_task`, `background_command`, `command`, `monitor`, `$.notification.source.work IS NULL`, `$.notification.outcome = 'updated'` and no `$.delegatedCompletion`; and no message in the run has `$.createdBy = 'user'`. The comment says stored rows keep a legacy encoding (`background_command`; subagents as `background_task` with `work: "subagent"`).

### 3.3 `selectShellThreadRows` (12384–12614): one row per thread

Joined runs:

- `presented`: the run from `presentedShellRunId`.
- `active` (12535): newest non-silent run with status `preparing`, `starting` or `running` (**not** `waiting`), by `ordinal DESC, run_id DESC`.
- `blocked` (12557): the latest executed run (status not `queued`, not `cancelled` with `$.startedAt IS NULL`), ordered `completed_at IS NULL DESC, completed_at DESC, ordinal DESC, run_id DESC`, joined only when its status is `failed`. Mirrors `latestExecutedRun`/`runRanAfter` (unfinished runs count as newest). **Silent runs are not excluded here** (see section 9).

Columns:

| Column | Source |
|---|---|
| `thread_id`, `payload_json` | the thread row |
| `inherits_history` | `$.forkedFrom.type = 'run'` and `$.lineage.sideChat IS NOT 1` |
| `worktree_path` | `$.worktreePath` |
| `latest_run_id`, `latest_run_status`, `latest_run_requested_at`, `latest_run_completed_at` | `presented` columns |
| `latest_run_started_at` | `presented.$.startedAt` |
| `latest_run_stop_requested` | a `run_interrupt_request` item of the presented run with status not `cancelled` exists |
| `latest_run_background_wake` | `isBackgroundWakeShellRun(presented)` |
| `latest_run_quiet_tools_json` | `quietShellRunTools(presented)` (12282–12316): NULL unless the run is `completed`, has no `$.output`, its prompt has a `$.scheduledTaskId` and no other message of the run has text or attachments; otherwise a JSON list of `{toolName, output}` of its completed `dynamic_tool` items that look like a sent message or HTML render |
| `handoff_blocked` | some run of the thread is `preparing`, `queued`, `starting`, `running` or `waiting` |
| `runless_work_status`, `runless_work_started_at` | only for a thread with `$.creationSource = 'provider'` and subagent relationship: its newest live `root_turn` node with no run |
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

`WHERE`: `deleted_at IS NULL` always (the `includeDeleted` option is gone; fork sources are read separately, 3.8); `listedOnly` drops `relationshipToParent = 'subagent'` and side chats; then thread, project, location, `unsettledOnly` (`$.settledAt IS NULL AND $.settledOverride IS NOT 'settled'`), `familyOf` (same `$.lineage.rootThreadId`), `worktreePath` (both sides `lower(rtrim(replace(trim(x), '\', '/'), '/'))`, ASCII-only `lower`; `readShellSnapshotRows` then re-checks exactly with `normalizeProjectPathForComparison`, 11481–11490) and `threadIds`.

**Order: `t.updated_at ASC, t.thread_id ASC`.** This is the order of `threads` and `archivedThreads` in the snapshot.

### 3.4 Item counts: tables, triggers and the count query

Two count tables are maintained by triggers, not by `apply` (`docs/upstream/schema-head-133.sql` 769–967):

- `turn_item_counts (thread_id, run_key, item_count)`, `run_key = COALESCE(run_id, '')`. Insert, delete and `UPDATE OF thread_id, run_id` on `turn_items` add or subtract 1; rows at 0 are deleted.
- `thread_item_counts (thread_id, item_count)` sums only `turn_item_counts` rows whose `run_key = ''` or whose run row exists. Inserting a run adds the count of its existing items; deleting a run subtracts them. So items written before their run row are counted once the run arrives.

`selectShellItemCounts(threadIds)` (12691–12707) per thread: `item_count` = `thread_item_counts.item_count` minus, over the thread's runs with status `rolled_back`, `queued` or `cancelled` (via `runs_hidden_items_idx`): the run's whole count if `rolled_back`, otherwise the number of its **held queued input** (`undeliveredInputCount`, 12647): `user_message` items with `$.inputIntent = 'queued_turn'` whose run has not started (no run row with status not `queued` and `$.startedAt IS NOT NULL`).

The fork-only queries are in 3.8.

### 3.5 Pending background rows

`selectShellProviderThreadRows(threadIds?)` (12709): `thread_id, payload_json` of provider threads in those threads (or all with a non-null `thread_id`). No order; rows are grouped in SQLite's natural order.

`selectShellPendingTurnItemRows(threadIds?, activeRunIds)` (12722), three parts joined by `UNION ALL`, no `ORDER BY`:

1. Items of type `command_execution`, `dynamic_tool`, `subagent` whose status is not terminal (`completed`, `interrupted`, `failed`, `cancelled`), outside rolled-back runs, through `turn_items_shell_pending_idx`. Carries `owning_provider_instance_id` from the item's provider thread.
2. **Owed deliveries.** For app-owned tasks (`subagents.origin = 'app_owned'`) whose status is terminal, `completion_delivery_state IN ('claimed', 'pending')`, run not rolled back, run `$.delegatedCompletion.disposition = 'open'` and `$.delegatedCompletion.delivery.messageId IS NOT NULL`: the task's terminal `subagent` item, with `json_set(payload_json, '$.status', 'waiting')`, `owed_delivery = 1`, no owning instance.
3. Only when `activeRunIds` is non-empty: items of those runs of type `file_change`, `file_search`, `web_search`, `compaction` with status `running` or `waiting`. Callers pass the active run only when `active_run_status = 'running'`.

`pendingBackgroundDataByThreadId` (12816) groups provider threads by `row.thread_id`, or by `payload.appThreadId` when the column is the empty string (rows with neither are skipped), and decodes items, adding `owningProviderInstanceId` and `owedDelivery: true` when present.

### 3.6 `shellThreadStateFromRow` (13164–13343)

Per row, in this order:

1. Decode the thread payload.
2. **Waiting cards.** Decode the secret and link payloads; keep a link card only if `linkCardStillAsks(item, latestUserAuthoredMessageAt)` (2034: no later user-authored message than `item.startedAt ?? item.updatedAt`).
3. **Pending runtime request.** `pendingRuntimeRequestSummary(request)` or null. If that is null or of kind `user_input`, and a waiting card exists: take the card with the newest `updatedAt` (stable sort), run it through `secretRequestAsPendingInput`, and use it when there is no request or when `card.createdAt >= request.createdAt` (epoch milliseconds).
4. **Latest run** from the presented columns; status through `shellStatusFromStoredRunStatus` (2358: `null` → `"idle"`, the ten known run statuses pass through, anything else → `"failed"`).
   - `latestRunQuiet` = false when the JSON is NULL, true when it is `[]`, else true only if none of the listed tools is a sent message or HTML render (a decode failure gives false). The usage-limit override below sets it to false.
   - `activityRunStatus`/`StartedAt` (`shellActivity`, 13345–13361): the activity run's; without one, the runless node's (`pending` → `starting`, `running`, `waiting`).
5. **Usage-limit override** (~13243–13272). If a blocking run and its failure item exist, and `threadErrorSummary(failure, last_error).lastErrorClass === "usage_limit"`, the blocking run replaces the presented one: its id, `status = "failed"`, its three timestamps, stop and wake flags, and its failure item. A blocking failure payload that fails to decode is treated as absent.
6. `latestRunForBackground` = null when there is no latest run or its status is `idle`, else `{ id, ordinal: 0, status }`. **The ordinal is always 0.**
7. `pendingBackgroundTasks = derivePendingBackgroundWork({ latestRun, providerThreads, turnItems: pending items, activeProviderThreadId, hasActiveRun: active_run_id !== null, pullRequests })`.
8. `runningSubagentCount = deriveRunningSubagentCount({ latestRun, providerThreads, turnItems: pending items without owedDelivery, activeProviderThreadId })`.
9. `blockedOnThreadWait = deriveBlockedOnThreadWait({ activeRun: running active run or null, turnItems: pending items })`.

`derivePendingBackgroundWork`, `deriveRunningSubagentCount` and `deriveBlockedOnThreadWait` come from `packages/shared/src/orchestrationV2PendingBackgroundWork.ts`, which was not read.

### 3.7 `shellFromState` (2784–2886): the wire shell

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
| `latestRunQuiet`, `handoffBlocked`, `group` | 3.6; `handoffBlocked` and `group` are present only when true or set |
| `status` | `latestRunStatus` (`"idle"` with no run) |
| `activeRunId` | `active` run (`preparing`/`starting`/`running`) |
| `blockedOnThreadWait` | 3.6 step 9 |
| `activityRunStatus` | `preparing`, `starting`, `running`, `waiting` or null (3.6) |
| `activityRunStartedAt` | 3.6 |
| `lastError`, `lastErrorClass`, `lastErrorCode`, `usageLimitResetAt` | `threadErrorSummary(failure, last_error)` (`orchestrationV2ThreadError.ts:48`): `lastError = sessionError ?? failure.message ?? null`; the class, code and reset time come from the failure only when there is no session error or the session error equals the failure message |
| `pendingRuntimeRequest` | 3.6 step 3 |
| `pendingGuestMessageCount` | `pendingGuestMessageCount(thread.guestShare)` |
| `latestVisibleMessage` | always `null` |
| `latestUserMessageAt`, `latestUserAuthoredMessageAt`, `hasActionableProposedPlan` | 3.3 columns |
| `pendingBackgroundTasks` | 3.6 step 7 |
| `runningSubagentCount` | present only when > 0 or when some pending task has `kind === "subagent"` |
| `providerInstanceHistory` | `providerInstanceHistoryForShell` (2605): provider threads with `appThreadId === thread.id` and `ownerNodeId === null`, sorted by `createdAt` then `id.localeCompare`, distinct `providerInstanceId` in that order |
| `goal` | `goal` of the provider thread whose id is `thread.activeProviderThreadId`, else null |
| `itemCount` | `selectShellItemCounts.item_count ?? 0` |
| `visibleItemCount` | 3.8 |
| `updatedAt` | `thread.updatedAt` |

### 3.8 `visibleItemCount` (`shellForkCounts`, 12783–12814; `decodeShells`, 13409–13440)

For a thread that does not inherit history: `itemCount`.

Otherwise `readShellRows` (13383–13407) reads:

- `selectShellForkRows(forkIds)` (12618–12644): a recursive walk up `$.forkedFrom.threadId` while the thread inherits history. Deleted sources are included, and `UNION` stops cycles. Per fork: `fork_run_ids_json`, `createdAt`, source thread, the fork run's ordinal (NULL if the run is missing), and `runless_item_count` of the source (only when its `historyOrigin` is `v1_import`).
- `selectShellForkRuns(forks)` (12664–12689): per source, runs up to the highest ordinal any fork needs, with `rolled_back_at` and the item count minus held queued input (subtracted when the run is `queued` or `cancelled`, or `rolled_back` with a `cancelled` attempt).

Each fork's contribution is `1` (the marker), plus, if the fork run exists, `runless_item_count` and the counts of source runs with ordinal ≤ the fork run's that are in `fork_run_ids_json`, or, when that is NULL, were not rolled back before the fork's `createdAt`. `visibleItemCount` = `itemCount` + the contributions along the chain of forks.


### 3.9 Snapshot envelope (`decodeShellSnapshot`, 13464–13475)

- `schemaVersion: ORCHESTRATION_V2_PROJECTION_SCHEMA_VERSION` (= 2, line 1326).
- `snapshotSequence: MAX(sequence) FROM orchestration_events WHERE application_event_version = 2 AND aggregate_kind = 'thread'` across **all** threads, `?? 0`. In the answer key this equals the highest stored event sequence (57 in `codex/codex_model_reroute`, which has 57 stored events).
- `threads`: target shells with `archivedAt === null`; `archivedThreads`: the rest. Both keep the SQL order (3.3).

---

## 4. Thread projection and snapshot reads

### 4.1 `getThreadProjection` (8171) **[replay core]**

`sql.withTransaction(readProjection(threadId, new Set()))`. Errors other than not-found and read errors become `ProjectionStoreReadError`. The assembly is in note 16.

### 4.2 `getThreadSnapshot` (9889) **[later]**

In one transaction: `getThreadProjection`; a thread with `deletedAt !== null` is reported as not found ("Deletion keeps the rows for surviving forks; a client reads the thread as gone"); `snapshotSequence = MAX(sequence)` of v2 thread events with `stream_id = threadId`, `?? 0`; returns `{ schemaVersion: 2, snapshotSequence, projection }`. Note the per-thread sequence here against the global one in the shell snapshot.

### 4.3 `getThreadSnapshotWindow` (12101) **[later]**

The client's bounded thread view.

1. `historyAnchor`: when `anchorItemId` is given, its thread is `anchorThreadId`, else the thread of any turn item with that id (`LIMIT 1`, any thread), else `threadId`.
2. `readProjection(threadId, new Set(), { rowLimit, userTurnLimit, deferWork, pruneOffWindowMessages, anchorItemId (only when the anchor is in this thread), historyAnchor })` (note 16).
3. Deleted → not found.
4. **Pending cards outlive the window:** every `approval_request`/`user_input_request` item on a pending runtime request's node with `$.requestId` equal to the request id, not already in `turnItems`, is appended, and `turnItems` is re-sorted by `ordinal`, then `id.localeCompare` (a locale compare, unlike the binary `turn_item_id` order everywhere in SQL).
5. Envelope as in 4.2.
6. With `detachPrompt`, also `detachedPrompt` (`readDetachedPrompt`, 11996): the newest turn's prompt when the window holds only rows after it (history gap).

### 4.4 `getThreadRecords` (9827) **[replay core]**

`sql.withTransaction(readCanonicalProjection(threadId, undefined, fields, filter))`, returning `{ thread, ...fields }`. Many reads in this range build on it.

---

## 5. Context reads used by command decisions

All open a transaction unless stated, and all map errors through `controlReadError` (not-found passes through, others become `ProjectionStoreReadError`). "Visible provider thread" below means the condition used at 7337–7342, 7657–7661 and 7720–7724: the row's `thread_id` is this thread, or its `owner_node_id` is in `nodesOwningProviderThreads(threadId)` (2641, note 16), or it is the provider thread of a subagent in this thread.

### 5.1 Turn start **[replay core]**

**`getTurnStartContext(threadId, runId)`** (7746–7939), one transaction:

| Field | Query and order |
|---|---|
| `thread` | `getThread` (not-found error) |
| `runs`, `attempts`, `providerTurns` | `turnStartRecords` (below): all of the thread's, or a bounded set |
| `omittedCompletedRuns` | true when the bounded set was used |
| `nodes` | only the root node of `runId` (`$.rootNodeId`), forced through `sqlite_autoindex_orchestration_v2_projection_nodes_1`, `node_id ASC` |
| `routableSubagents` | `{ childThreadId, providerThreadId }` of subagents with `origin = 'provider_native'` and `status = 'completed'`, `subagent_id ASC` |
| `providerThreads` | the thread's provider threads, `COALESCE(first_run_ordinal, 0), provider_thread_id` |
| `checkpointScopes` | only the scopes named by those nodes' `checkpointScopeId`, `ordinal_within_parent, scope_id` |
| `contextHandoffs` | the thread's handoffs, `rowid ASC` |
| `contextTransfers` | `(target_thread_id = thread AND type = 'fork')` or referenced by a handoff's `$.transferId`, `rowid ASC` |
| `turnItems` | `runId`'s items, plus the prompts of other `freshContext` runs in the set; `ordinal, id` |
| `providerSessions` | bound sessions, `updated_at, provider_session_id` |
| `messages` | the run's `userMessageId` and that of `unsentManualContinuationSource(run, { runs, attempts, providerTurns })` (not read), plus every message matching `DEFERRED_COMMAND_MESSAGE_CONDITION` (a user message whose trimmed text starts with `/`); sorted by `createdAt`, then id |
| `hasConversation` | a user message exists whose `lower(trim($.text, JS whitespace)) <> '/compact'` or that has attachments; or `inheritsForkConversation` (691): a run fork inherits its source's conversation unless its fork transfer resolved to `portable_context` and the named handoff has no `history.messages` |

**`turnStartRecords`** (7651–7744). Bounded only when the run's provider thread has a `nativeThreadRef.nativeId`; otherwise everything. The bounded run set is: runs that are not `completed` or carry `freshContext`, `restartCancelledBackgroundWork` or a stopped or reopened delegated-completion disposition; `runId`; handoff target runs; the run at `firstRunOrdinal - 1`; the highest-ordinal completed run; the completed run that ended last; and the run of the newest token-usage turn on this native thread. Attempts are those runs'; provider turns are those attempts' plus the provider thread's highest-ordinal turn.

The bounded set is then discarded and everything is read when the last completed run may not stand for the earlier ones: the starting run is missing or not later than it, is a manual continuation, or is on another provider thread; that run never started, was a restart continuation, ran in another native thread, has no `completed` provider turn or one with `promptDropped`, or was a slash command; a later-ordinal run is `rolled_back` or a completed run ended after it; a `ready` handoff targets this run or is still to be delivered; or a pull request watch stopped after it was requested.

**`getTurnStartHistory(threadId, runIds?)`** (8021). `[]` for an empty `runIds`. Turn items of `HANDOFF_HISTORY_ITEM_TYPES` (now with `dynamic_tool` and `web_search`), optionally limited to `runIds` (a `null` entry selects imported rows), `ordinal, turn_item_id`, each compacted by `compactHandoffItem` (command output keeps its tail, diffs and tool input/output are dropped). Read through `visitHistory` (7980), which pages the payloads. No thread check.

**`getProviderSwitchHistory(threadId, runIds?)`** (8069). Thread must exist; `[]` for an empty `runIds`; every item of the thread (or of `runIds`) in `ordinal, turn_item_id` order, compacted for the handoff types and `{ id, skipped: true }` for all other types.

**`getInheritedBackgroundTurnItems({ threadId, currentProviderThreadId, currentRunOrdinal })`** (8123). Thread must exist. `{ id, runId }` of items of type `command_execution`/`dynamic_tool`/`subagent`, status `pending`/`running`/`waiting`, on the current provider thread, in an earlier run (`ordinal < currentRunOrdinal`) whose status is `interrupted`, `failed` or `cancelled`; `item.ordinal, turn_item_id`.

**`getNextTurnItemOrdinal(threadId)`** (9560): `MAX(ordinal) + 1` over the thread's items, `1` for none. No transaction.

### 5.2 Provider control and event ingestion **[replay core]**

- **`getPendingNativeRequests(threadId, providerTurnId, retained)`** (8591–8645). Pending runtime requests of that provider turn of kind `user_input` or any provider approval kind, whose `responseCapability.type !== "message"` and whose id is not in `retained`, except approvals nested under one of this thread's subagents. If none, empty lists. Otherwise their `approval_request`/`user_input_request` nodes and the turn's `approval_request`/`user_input_request` items in `pending`/`running`/`waiting` for those request ids. No `ORDER BY`.
- **`isNodeStored(node)`** (8695). Encodes the node and compares the string with the stored `payload_json` byte for byte. Inside a provider batch it caches the stored payload per node id in `ProviderBatchProjectionState.nodeReads` (including "absent").
- **`getProviderControlContext(threadId, { providerThreadId, providerTurnId, attemptId?, messageId? })`** (8728). Thread must exist. The visible provider thread, the provider turn (`thread_id` and id), the attempt and message if asked. `run` only when `messageId` was given and the turn was found and has a `runAttemptId`: that attempt's run, if its `$.activeAttemptId` is still that attempt.
- **`getRunningTurnContext(threadId)`** (8789). Thread must exist. The first run by `ordinal` with status `running`; its provider thread; the provider turn with `run_attempt_id = activeAttemptId`, `node_id = rootNodeId`, status `running`.
- **`getRunProviderRecords(threadId, runId, nodeId)`** (9843). `getThreadRecords(["runs","nodes"], { runIds, nodeIds })`, then provider threads, provider turns (by attempt) and attempts for the run's provider thread and active attempt. If no provider turn was found but the attempt names one, that turn is read by id: "A steered run's attempt can point at a provider turn that another attempt started."

### 5.3 Interrupt **[replay core]**

- **`hasUnpairedRunInterruptRequest(threadId, requestId, resultId)`** (8660): the request item exists with status not `cancelled` and the result item does not (missing or `cancelled`). No transaction, no thread check.
- **`hasRunInterruptRequest(threadId, runId)`** (8678): thread must exist; a `run_interrupt_request` item of the run with status not `cancelled` (through `turn_items_stop_request_idx`).

### 5.4 Runtime requests **[replay core]**

- **`getRuntimeRequest(threadId, requestId)`** (8712): thread must exist; by id or `undefined`.
- **`getRuntimeResponseContext(threadId, requestId)`** (8866): the request; its node; the first `approval_request`/`user_input_request` item on that node with `$.requestId = requestId` by `ordinal`; and the session only when `responseCapability.type === "live"`, bound to this thread, with `provider_session_id = capability.providerSessionId`.

### 5.5 Model and provider selection **[replay core]**

**`getThreadProviderContext(threadId, targetInstanceId?)`** (8825): the thread; bound sessions (`updated_at, provider_session_id`); and, only when a target instance is given, the provider threads that are either `thread.activeProviderThreadId` or the newest root provider thread (`owner_node_id IS NULL`) of this thread for that instance (`updated_at DESC, provider_thread_id ASC LIMIT 1`), returned `updated_at ASC, provider_thread_id ASC`.

### 5.6 Checkpoints and rollback **[replay core]**

- **`getCheckpointContext(threadId)`** (8912): thread must exist; three metadata lists: runs `{ id, ordinal, status }` by `ordinal`; scopes `{ id, runId, kind, cwd, label, repositoryPath }` by `ordinal_within_parent, scope_id`; checkpoints `{ scopeId, runId, ordinalWithinScope, appRunOrdinal, status, ref }` by `scope_id, ordinal_within_scope`; decoded by `decodeCheckpointContext`.
- **`getCheckpointRefresh(threadId, runId)`** (8961): per scope (`ordinal_within_parent, scope_id`), `{ id, cwd, hasCheckpointForRun }`, true when the scope's `$.repositoryPath` is text and a checkpoint row exists with `ordinal_within_scope = <run ordinal>` and `run_id = runId`. An unknown run gives false everywhere. **A run's checkpoint sits at `ordinal_within_scope` = the run's ordinal.**
- **`getCheckpointCaptureContext(threadId, { runId, scopeId }, { preservedCheckpoints? })`** (9024): thread `$.lineage.sideChat`, `$.projectId`, `$.worktreePath`; the run, its root node, the scope, the visible provider thread. `preservedCheckpointOrdinals`: `ordinal_within_scope` of the scope's checkpoints with `status = 'ready'` or (`status IN ('missing','error')` and `run_id IS NOT NULL`); with `preservedCheckpoints: "baselines"` only ordinals `0` and `max(0, run.ordinal - 1)`. `repositoryScopes`: the thread's scopes of `kind = 'manual'`, `scope_id ASC`. `repositoryScopesWithBaseline`: manual scopes with a preserved checkpoint at `max(0, (run?.ordinal ?? 0) - 1)`. **The baseline before run N is ordinal N − 1, floored at 0.**
- **`getCheckpointRollbackContext(threadId, { providerThreadId, checkpointId, scopeId })`** (9118). Thread, visible provider thread, checkpoint, scope. Returns the base context with empty lists (and no `discardedPlans`, no `rewindHandoff`) when any of these holds: no provider thread, its `providerSessionId` is null, no checkpoint or scope, `checkpoint.scopeId !== scope.id`, checkpoint `status === "stale"`, the provider thread is not `thread.activeProviderThreadId`, or its `providerInstanceId !== thread.modelSelection.instanceId`. Otherwise, with `targetOrdinal = checkpoint.appRunOrdinal ?? checkpoint.ordinalWithinScope`:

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
  | `staleCheckpoints` | non-`stale` checkpoints with (this scope and `COALESCE(app_run_ordinal, ordinal_within_scope) > targetOrdinal`) or (a `manual` scope and `ordinal_within_scope > targetOrdinal`), ordered with this scope first, then `scope_id, ordinal_within_scope` |
  | `hasActiveRun` | some run of the thread is `running` or `waiting` |
- **`getRunMessage(threadId, runId)`** (9306): the message named by the run's `$.userMessageId`.

### 5.7 Queue **[replay core]**

- **`canStartQueuedRun(threadId)`** (9421): thread must exist; true when it is not archived or deleted, has a `queued` run with `$.queueHeld IS NOT 1`, and has no run in `preparing`/`starting`/`running`/`waiting`.
- **`getHeldQueuedRuns(threadId)`** (9440): queued runs with `$.queueHeld IS 1`, `ordinal ASC`. No transaction or thread check.

### 5.8 Forks **[replay core]**

**`getForkSourceRunIds(threadId)`** (9805): `fork_run_ids_json` if stored; otherwise `json_group_array(run_id)` of the source thread's runs with `ordinal <=` the fork run's ordinal, excluding runs that were `rolled_back` with `julianday(completed_at) < julianday(fork.created_at)`. `"[]"` when the thread row is missing. **The fallback array has no `ORDER BY`**, so its order is SQLite's choice; callers that need an order must impose one (`forkMemberRunOrdinals` does, see 7.1).

---

## 6. Recovery, settlement and other background reads

### 6.1 `getRuntimeRecoveryProjection(threadId)` (8182) **[later]**

Used by `ProviderRuntimeRecoveryService` at boot. The thread row is read and decoded first (not-found error). Then ten section queries are combined into **one statement**: each is wrapped as `SELECT '<section>' AS section, payload_json, row_number() OVER () AS position FROM (<query>)`, all joined with `UNION ALL` and ordered `section, position`, so every section comes from the same SQLite snapshot ("one worker round trip"). There is no explicit transaction around the thread read and this statement.

"Active run" below means status `queued`, `preparing`, `starting`, `running` or `waiting`; "open background item" means a `command_execution`, `dynamic_tool` or `subagent` item in `pending`/`running`/`waiting`.

| Section | Rows | Order |
|---|---|---|
| `runs` | active runs; the newest run by ordinal; per provider thread of this thread with `pendingBackgroundTasks`, its latest ended run (not active, not `rolled_back`, not "never started": `$.startedAt` JSON null and no `$.restartContinuationOfRunId`), by `completed_at IS NULL DESC, completed_at DESC, ordinal DESC`; runs owning an open background item | `ordinal` |
| `attempts` | attempts of active runs | `run_id, attempt_ordinal` |
| `nodes` | status `pending`/`starting`/`running`/`waiting`, and one of: runless `root_turn`; node of a pending `user_input` request; node of an active run; node of an open background item; `$.subagentId` of an open `subagent` item; a `provider_native` subagent in `pending`/`running`/`waiting` | `COALESCE(started_at, ''), node_id` |
| `subagents` | status `pending`/`starting`/`running`/`waiting`, or `idle` with `$.parked`, and (`provider_native`, or run active, or referenced by an open `subagent` item) | `COALESCE(started_at, ''), subagent_id` |
| `providerSessions` | bound sessions that are live (not `stopped`/`error`), or `error` with `extensionStatuses`, or used by an active run's provider thread; plus sessions this thread detached (`session.thread_id = thread`, live, no binding left) | `updated_at, provider_session_id` |
| `providerThreads` | the thread's own, those owned by a node of this thread, and `provider_native` subagents' ones; kept if `active`, or with `pendingBackgroundTasks`, or used by an active run, or carrying an open item, or the run provider thread of an open item | `COALESCE(first_run_ordinal, 0), provider_thread_id` |
| `providerTurns` | status `pending`/`starting`/`running`/`waiting` and (attempt of an active run, or runless on a runless `root_turn` node in `pending`/`running`/`waiting`) | `provider_thread_id, ordinal` |
| `runtimeRequests` | `pending` | `created_at, runtime_request_id` |
| `messages` | `streaming = 1` messages of active runs | `created_at, message_id` |
| `turnItems` | status `pending`/`running`/`waiting` and (active run, or a background type, or a `user_input_request` for a pending `user_input` request, or runless on a runless open `root_turn`) | `ordinal, turn_item_id` |

The node subqueries for runless root turns accept `pending`/`running`/`waiting` but not `starting`, while the `nodes` section itself accepts `starting`.

### 6.2 `getUnreadableThreadIds()` (7463) **[later]**

Finds threads whose stored JSON no longer decodes. No non-test caller was found (`ProjectionRecovery.test.ts` uses it).

- Walks 16 tables (`threads`, `runs`, `run_attempts`, `nodes`, `subagents`, `provider_sessions`, `provider_threads`, `provider_turns`, `runtime_requests`, `messages`, `plans`, `turn_items`, `checkpoint_scopes`, `checkpoints`, `context_handoffs`, `context_transfers`) in pages of 500 by `rowid`, yielding between pages.
- A row that fails to decode marks: for sessions, every bound thread; otherwise its `thread_id` (for `context_transfers`, `source_thread_id` and `target_thread_id`). A bad provider thread also marks its owner node's thread and any subagent's thread using it.
- Run forks (`forkedFrom.type === "run"`) inherit unreadability from their source, transitively; a fork whose source thread row is missing is also marked. Node forks are not propagated.
- Returns only ids that exist in `threads`, sorted with JavaScript's default sort (UTF-16 code units). Errors become `ProjectionStoreSetupError`.

### 6.3 `getSettlementCandidates(threadId?)` (12858–13052) **[later]**

Threads that auto-settle may consider. Latest run = newest non-silent run by `ordinal DESC, run_id DESC` (held and outlived runs are **not** excluded here, unlike the shell). Filters: not deleted or archived; `$.pinnedAt` and `$.autoSettleDisabledAt` null; `$.settledOverride` null, or `"active"` on a thread with `$.snoozedUntil`; a subagent child only if its parent is gone, archived or settled, or if its own run ended (or it has no run but has a task record) and no task for it is unfinished (a native task that is `idle` with a completion time counts as finished) or has delivery `pending`/`claimed`; no active run; no pending request; no waiting link card still asking (later completed non-silent run, or later human user message, by text comparison of `updated_at`). Order `updated_at, thread_id`. The candidate is the thread plus `pinnedAt`, `autoSettleDisabledAt`, `snoozedUntil`, `snoozedAt` (`?? null`), `status`, `latestRunId` and timestamps, `latestRunQuiet`, `latestUserMessageAt`, `latestResumingMessageAt` (user-authored, or agent with `creationSource = 'mcp'`), `activityRunStatus: null`, `activityRunStartedAt: null`, `pendingRuntimeRequest: null`, `pendingGuestMessageCount`, and `pendingBackgroundTasks` from `derivePendingBackgroundWork` with `hasActiveRun: false` and no active-run items.

### 6.4 Other **[later]**

- **`getOpenRemoteDelegatedTasks`** (13054): app-owned tasks with no child thread, `$.remoteChild` an object, and (`$.result` JSON null, or status `cancelled`/`interrupted` without `remoteChild.stoppedThere = true`, or `stoppedThere = false`) → `{ parentThreadId, taskId }`.
- **`getThreadsWithPullRequests(threadId?, { includeArchived? })`** (13082): threads with `$.pullRequests[0]` (same predicate as migration 123's index), `updated_at, thread_id`. A per-thread decode cache keyed by the SHA-256 of `payload_json`; a full sweep records its ids per mode and evicts cache entries in neither set. Returns `{ id, projectId, lineage, settledOverride, settledAt, handoff?, pullRequests ?? [] }`.
- **`getPullRequestSnapshot({ threadId?, settled?, excludeSubagents? })`** (13483): rows and the global sequence in one transaction, decoded after. `settled` adds settled threads (`"none"`, `{recent: n}` or `{threadIds}`) to the unsettled ones.
- **`getAgentAwarenessSnapshot(threadId?, { completedAfter? })`** (13596): shell rows (section 3) reduced to `AgentAwarenessThread`. With `completedAfter` and no thread, candidates are live top-level threads (`mayBeLiveSql`, 11655) or ones whose executed run completed after `completedAfter` (text comparison), plus live subagent children, which are placed after the others. Run and count maps are empty.

---

## 7. Timeline index, its cache, and history and timeline paging **[later]**

None of this feeds `getThreadProjection` or the shell snapshot.

### 7.1 The timeline index (`readTimelineIndex`, 8507)

- Reads `runs` and `attempts` through `getThreadRecords`, then every item's index columns (`id, run, node, parent_item_id, type, status, ordinal`; `inputIntent` and `createdBy` for user messages; `messageId` for user and assistant messages), `ordinal, turn_item_id`. With `includeAttempts`, also `inline_work_output` and the latest attempt (`attempt_ordinal DESC`) for the item's run and root node (`COALESCE(node.root_node_id, item.node_id)`).
- `local` rows have `visibility: "local"`; `visible` is `local` filtered by `createOrchestrationV2TurnItemVisibility({ runs, attempts, items })`.
- For a run fork whose source is not already visited: the source's index is read recursively. If the source run exists, the inherited rows are the source's `visible` rows that came from further up (item thread not the source, or `type === "fork"`) followed by the source's `local` rows passing `createInheritedTurnItemVisibility` and `isTurnItemAtOrBeforeRun({ historyOrigin, itemRunId, runOrdinalById: forkMemberRunOrdinals(sourceRuns, getForkSourceRunIds(thread)), sourceRunOrdinal })`. Then one synthetic marker from `makeForkMarkerTurnItem`, then this thread's own visible rows. `threadIds` lists the thread and every ancestor.

### 7.2 Cache (`readSnapshotTimelineIndex`, 8659; declared 2774)

A `Map` keyed `` `${includeAttempts ? "work" : "plain"}:${threadId}` ``, least recently used first, capped at **8** entries (`TIMELINE_INDEX_CACHE_LIMIT`). An entry is reused only if `latestThreadEventSequence` (the highest v2 thread event sequence over the index's `threadIds`, through `idx_orchestration_events_agent_stream_sequence`) equals the stored sequence. `apply` also deletes every entry whose `threadIds` contains the event's thread (~3138–3141). `searchThread` and `searchThreadStream` call `makeThreadFind` over `readTimelineIndex(...).visible` (10330), bypassing that **index** cache. `ThreadFind.ts:~386–477` maintains a separate cache of rendered text and completed scans, checked against the revision of the thread and its fork sources.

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
| 8566 | `hasProviderThread(threadId, providerThreadId)` | provider thread id exists anywhere (the thread id is used only for the error) | replay core |
| 8647 | `getPlan(threadId, planId)` | thread must exist; plan or `undefined` | replay core |
| 9406 | `getRun(threadId, runId)` | thread must exist; run or `undefined` | replay core |
| 9452 | `getMessageCount` | `COUNT(*)` of messages | later |
| 9463 | `getTranscriptByteFloor(threadId, limit)` | tool rows = `command_execution`/`dynamic_tool` items outside rolled-back runs. 0 if their total `octet_length(payload_json)` is ≤ `limit`, else the sum of `octet_length` of every text leaf under `$.output` (`json_tree`, skipping invalid JSON) | later |
| 9497, 9504 | `getRunCount`, `getSubagentCount` | `COUNT(*)` | later |
| 9511 | `listAppOwnedChildThreadIds` | app-owned child thread ids, `COALESCE(started_at, ''), subagent_id`, first occurrence kept | later |
| 9522 | `listLiveNestedThreads` | non-deleted threads with the same `$.lineage.rootThreadId`, a parent, and subagent relationship or side chat; `thread_id` order | later |
| 9546 | `hasPendingDelegatedCompletion(childThreadId)` | an app-owned task for the child with no `$.result`, or delivery `claimed` while the owner run's `delegatedCompletion` is open with a delivery object | later |
| 9567 | `getTurnItem({ threadId, itemId })` | item or null. **Enrichment:** a `notification` item with blank `detail` and a run gets `truncatedCommandNotificationPrefix(item)`; if exactly one distinct trimmed `$.input` among earlier (`ordinal <`) `command_execution` items of the same run and provider thread starts with that prefix (`LIMIT 2`), `detail` is set to it | replay core |
| 9726 | `getThreadAttachmentIds(threadId, { includeShownByLiveFork? })` | attachment ids a deletion may free: message attachments, render outputs (`htmlRender`, MCP app output, `preview_recording_stop`), question-answer files, pending guest uploads, minus what live run forks still show (`lastRunsShownByLiveForks`, recursive over fork transfers; runless rows count as ordinal −1) | later |
| 9788 | `getMessagesById(threadId, ids)` | `Map` by id | replay core |
| 13146 | `getThreadWorktreePaths` | non-deleted (and non-archived unless asked) threads with a worktree path | later |
| 13773 | `listActiveSubagentThreadIds` | active subagent children, `ORDER BY updated_at` only | later |
| 13789 | `findAppOwnedTaskThreadId(taskId)` | parent thread of an app-owned task | later |
| 13797 | `countThreads` | non-deleted threads | later |
| 13804 | `findWelcomeThreadId(projectId)` | oldest active listed thread of a project | later |
| 13749 | `getPendingHandoffSnapshot` | threads with a `pending`/`departing` handoff, with the global sequence | later |
| 13823 | `listActiveShellIndex` | active threads with lineage, `delegatedFrom` (title defaults to `""`), settled fields, pin fields, `snoozedUntil`, `mayBeLive`, `hasRemoteTasks`; `updated_at, thread_id` | later |
| 13901 | `listActiveThreads(projectId?)` | similar list with title and `workflowStep: true`; **no `ORDER BY`** | later |
| 13980, 13998 | `getThreadLinkMetadata`, `getThreadTitles` | by ids, non-deleted | later |
| 14010 | `findGuestShareThreadId` | by `$.guestShare.id` | later |
| 14023 | `listOlderSettledThreads({ before, projectIds, limit })` | settled top-level threads below a `(settledAt, threadId)` cursor, `settled_at DESC, thread_id ASC`; with `limit = 0` returns per-project counts instead | later |

`getDelegatedChildControls(threadId, { taskIds, windowSize })` (9324) **[later]** reads user messages for delegated tasks, subagents and provider threads, then a window of runs ordered `(completed_at IS NULL) DESC, completed_at DESC, ordinal DESC, run_id DESC LIMIT windowSize` (spelled to match migration 84's index), plus active runs, the runs of `taskIds` and cancelled runs at or after the window's oldest `completed_at` (or every run when the window ends in unfinished runs), then repeatedly fetches wake runs referenced by delegated-completion messages until none are missing. Runs are returned sorted by ordinal with `runsFloor`.

---

## 9. Differences between the SQL shell and the in-memory shell **[replay core]**

The overview says the projection fold exists twice. The same is true of the shell: `threadShellFromProjection` (2037, in memory, from a full projection) and the SQL path of section 3. The only non-test caller of `threadShellFromProjection` found is `Orchestrator.ts:8676`, which reads `lastErrorClass`. The verifier compares the SQL path. Differences found by reading both:

1. **Usage-limit override.** In memory, `usageLimitRunPresentedAsLatest` (`orchestrationV2ThreadError.ts:208`) presents the blocked run only when some non-silent run has a higher ordinal. The SQL path overrides whenever the blocked run's failure has class `usage_limit`. When no higher run exists the two usually agree, because the blocked run is then also the presented run.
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

- **Reader connection.** Every service method except `apply`, `applyStoredEvents` and `prepareProgress` is wrapped in `NodeSqliteClient.readOnly` (~14147–14245). From `packages/shared/src/nodeSqliteClient.ts` (lines ~48–60 read): the read runs on the read-only connection, but "existing write transactions retain the writer", so a read made inside a write transaction sees that transaction's uncommitted state.
- **Snapshot consistency.** Most multi-query reads use `sql.withTransaction`. Exceptions: `readShellSnapshot` (rows read with no transaction, decoded later), `getRuntimeRecoveryProjection` (thread row read separately from the single combined statement), and the plain single-statement reads.
- **Decode outside the reader.** `readShellSnapshot` and `getPullRequestSnapshot` decode after the read so the reader is released first.
- **Caches.** The timeline index cache (7.2, invalidated by `apply` and checked by event sequence), the pull request decode cache (6.4, keyed by payload digest), and `ProviderBatchProjectionState.nodeReads` inside a provider batch (5.2). None affects the projection or shell contents.
- **Timing.** Nothing in this range reads the clock. Timestamps compared in SQL are compared as text (`requested_at >`, `updated_at >`, `completed_at >`) except where `julianday` is written (`presentedShellRunId`, `getForkSourceRunIds`, `carryProviderTurnContextUsage`). Text comparison is correct only while every stored timestamp has the same ISO format; `listOlderSettledThreads` says so explicitly (14038).

---

## 11. Literal constants

| Constant | Value | Where |
|---|---|---|
| `ORCHESTRATION_V2_PROJECTION_SCHEMA_VERSION` | 2 | 1326; every snapshot envelope |
| `IDLE_COMPACTION_TEXT` | `"/compact"` | contracts; 12193 |
| JavaScript trim characters | 9, 10, 11, 12, 13, 32, 160, 5760, 8192–8202, 8232, 8233, 8239, 8287, 12288, 65279 | `trimmedMessageText`, 12187 |
| next turn item ordinal | `MAX(ordinal) + 1`, or 1 | 9560 |
| checkpoint ordinal of run N | N; baseline before it `max(0, N - 1)` | 8961–9116 |
| rollback target | `appRunOrdinal ?? ordinalWithinScope` | 9118–9304 |
| shell `latestRun.ordinal` passed to derivations | 0 | 13164–13343 |
| fork marker in `visibleItemCount` | `+ 1` | 12783–12814 |
| runless row run ordinal (attachments) | −1 | 9603–9712 |
| `getUnreadableThreadIds` page | 500 rows | 7463–7622 |
| `TIMELINE_INDEX_CACHE_LIMIT` | 8 | 3107 |
| `HANDOFF_HISTORY_ITEM_TYPES` | `user_message`, `assistant_message`, `command_execution`, `dynamic_tool`, `web_search`, `error`, `run_interrupt_result`, `file_change`, `proposed_plan` | 435–447 |
| `"Preparing workspace"` | workspace preparation command input | 10338–10418 |
| `THREAD_HISTORY_INLINE_WORK_ITEM_LIMIT` | 150 | `threadHistoryPaging.ts:36` |
| `OLDER_THREAD_HISTORY_PAGE_POLICY` | `maxUserTurns` 40, `maxItems` 150, `maxTurnItems` 1,000, `maxRawTurns` 300 (further fields not read) | `threadHistoryPaging.ts:46` |
| `THREAD_HISTORY_TURN_SNAPSHOT_ROW_LIMIT` | `THREAD_HISTORY_PAGE_POLICY.maxTurnItems + 2` (that policy not read) | `threadHistoryPaging.ts:71` |
| `THREAD_HISTORY_DETACH_MIN_ROWS`, `_DETACHED_LEAD_ROWS`, `_DETACHED_TRAILING_ROWS` | 1,000, 350, 30 | `threadHistoryPaging.ts:1085–1091` |
| ReadError thread id for shell reads | `"thread:shell"` | 13363 |

---

## 12. Corrections and additions to other notes

- **Note 01** says the shell is "SQL row selection (~10396–11700, not read) plus `threadShellFromProjection` (2375) / `shellFromState` (2784)". More exactly: the served shell (`getShellSnapshot`, `readShellSnapshot`, `getThreadShell`) is SQL rows → `shellThreadStateFromRow` → `shellFromState`. `threadShellFromProjection` is a second, in-memory derivation that is used by `Orchestrator.ts:8676` only. The two differ (section 9). The verifier's `shellSnapshot` is the SQL one.
- **Note 01** lists the fold as existing twice (`applyToProjection` and SQL `apply`). Add: item counts for the shell are maintained by **SQLite triggers** on `turn_items` and `runs` (`turn_item_counts`, `thread_item_counts`), not by `apply`. A Rust server that opens the existing database inherits them; one that writes its own schema must reproduce them or compute counts another way.
- **Note 10**: `docs/upstream/schema-head-133.sql` already contains the triggers and indexes this range names (`turn_items_thread_run_idx`, `turn_items_stop_request_idx`, `turn_items_conversation_idx`, `turn_items_user_message_idx`, `turn_items_waiting_link_idx`, `turn_items_shell_pending_idx`, `turn_items_queued_input_idx`, `turn_items_message_ordinal_idx`, `runs_thread_status_idx`, `runs_run_status_idx`, `runs_hidden_items_idx`, `nodes_live_idx`, `provider_threads_owner_idx`, `subagents_settled_idx`, `messages_run_idx`, `idx_orchestration_events_agent_stream_sequence`). Several queries force these with `INDEXED BY`, which fails if the index is missing, so the Rust server must keep the schema's index names.
- **Overview, findings**: "Compare final projections, not event logs" stands. Add that `snapshotSequence` in the shell snapshot is the **global** highest v2 thread event sequence, and in thread snapshots the per-thread one. Both depend on how many events were written, which note 01 says depends on timing (batching, dropped snapshots). `verifier/volatile.json` lists `/shellSnapshot/snapshotSequence` as varying for 2 files (the two Claude background-subagent races) and stable for the rest, so upstream's own event count is reproducible on those recordings; whether a Rust server that batches differently will match it was not checked.

---

## 13. Exactly what was read

**Read line by line:** `apps/server/src/orchestration-v2/ProjectionStore.ts` lines ~7234–14247 (6174–6382, `getRecoveryThreadIds`, was read to find the start of the range; it belongs to note 16 and is not described here).

**Read outside the range, only as far as needed:**

- `ProjectionStore.ts` ~419–497 (`HANDOFF_HISTORY_ITEM_TYPES`, routable subagent type), 540–565 (`inheritsForkConversation`), 1088 (`ORCHESTRATION_V2_PROJECTION_SCHEMA_VERSION`), 1690–1720 (`decodeRows`), 1745–1770 (`activeLocalTurnItems`), 2015–2248 (`waitsOnUser`, `linkCardStillAsks`, `threadShellFromProjection`), 2249–2586 (shell helpers, `shellFromState`, `INLINE_WORK_OUTPUT`), 2602 (`LIVE_NODES_INDEX`), 2641 (name of `nodesOwningProviderThreads` only), 2770–2795 (cache declaration and the start of `apply`), 5821–5850 (the start of `readProjection`), and the `ProjectionStoreV2Shape` entry for `readShellSnapshot` (953–958).
- `packages/shared/src/orchestrationV2ThreadError.ts`, the whole file (152 lines).
- `packages/shared/src/nodeSqliteClient.ts` 39–74 and 214–232.
- `apps/server/src/orchestration-v2/threadHistoryPaging.ts` ~36–50, 71 and 1085–1100 (constants only).
- `packages/contracts/src/orchestrationV2.ts` 733 (`IDLE_COMPACTION_TEXT`).
- `apps/server/src/orchestration-v2/Orchestrator.ts` 20843–20848 and 20877–20879 (the projection and shell pass-throughs).
- `apps/server/src/orchestration-v2/testkit/OrchestratorScenario.ts` around lines ~878–953 (which calls build `result`).
- `docs/upstream/schema-head-133.sql` 765–967 (count tables, triggers, indexes).
- `verifier/upstream-dump/TaliaDump.ts` 150–200, and every file in `verifier/expected/` through the checks in section 2.
- Callers were located by grep only; their code was not read.

**Not read:** `readCanonicalProjection` and the rest of 1–6173 (note 16); `packages/shared/src/orchestrationV2PendingBackgroundWork.ts` (`derivePendingBackgroundWork`, `deriveRunningSubagentCount`, `deriveBlockedOnThreadWait`); `pendingRuntimeRequestSummary`, `secretRequestAsPendingInput`, `pendingGuestMessageCount`, `threadPullRequestsOf`, `idleCompactionOf`, `orchestrationV2RunWorkStartedAt`; `createOrchestrationV2TurnItemVisibility`, `createInheritedTurnItemVisibility`, `isTurnItemAtOrBeforeRun`, `forkMemberRunOrdinals`, `makeForkMarkerTurnItem`, `inheritedRunFork`, `isRolledBackBeforeFork`; `isIntermediateCheckpointBaseline`, `findProviderHandoffAtRewindBoundary`, `decodeCheckpointContext`; `unsentManualContinuationSource`; `deferredCommandMessage.ts`; `truncatedCommandNotificationPrefix`; the rest of `threadHistoryPaging.ts` (page selection, cursors, fold planning); `makeThreadFind`; `threadHtmlRenderAttachmentIds`. Statements about these come only from how this range calls them.
