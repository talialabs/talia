> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 109/197 (55%) of cited lines unchanged, 40% churn in cited files ([drift table](drift.md)). Not yet corrected.

# ProjectionStore.ts lines 1–6383: the two folds, the thread projection read, shell helpers and recovery queries
- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07
- Scope: `apps/server/src/orchestration-v2/ProjectionStore.ts` lines 1–6383, read line by line
- Pass: second pass

All line numbers refer to `apps/server/src/orchestration-v2/ProjectionStore.ts` unless another file is named. The file is 12,290 lines. Lines 6200–12,290 are covered by note 17.

The assigned range was 1–6200. Reading continued to 6383 because `getRecoveryThreadIds` starts at 6174 and ends at 6382. `getUnreadableThreadIds` starts at 6384 and is left to note 17.

**Replay core** below means needed to reproduce `result.projections` and the shell snapshots in `verifier/expected/` for the 8 recorded command types. **Later** means not needed for that.

## Contents

1. Structural map
2. The store's interface
3. The SQL fold `apply` (replay core)
4. The in-memory fold `applyToProjection` (replay core, command side)
5. Differences between the two folds
6. Reading the wire thread projection (replay core)
7. Filtered reads for commands (replay core)
8. Window reads (later)
9. Shell helpers (replay core)
10. Recovery and usage-limit queries (later)
11. Literal constants
12. Caches, transactions and timing
13. Checks made against the verifier
14. Corrections to earlier notes
15. Exactly what was read

---

## 1. Structural map

Module level (outside the `layer` closure):

| Lines | Item | Role |
|---|---|---|
| 1–155 | imports | |
| 161–213 | error classes | `ProjectionStoreApplyEventError`, `SetupError`, `ThreadNotFoundError`, `ReadError`, and the union `ProjectionStoreV2Error` |
| 215–277 | `ProjectionRecoveryKind`, `ProjectionLimitRecoveryCandidate`, `ProjectionThreadPullRequests`, `ProjectionSettlementCandidate` | Types for recovery and settlement reads |
| 279–308 | `ProjectionCheckpointContext` | Schema: runs `{id, ordinal, status}`, scopes `{id, runId, kind, cwd, label?, repositoryPath?}`, checkpoints `{scopeId, runId, ordinalWithinScope, appRunOrdinal, status, ref}`. `label` and `repositoryPath` are `optionalKey(NullOr(String))` because "SQLite reads an absent JSON key as null" (289). |
| 310–325 | `ProjectionCheckpointRefreshScope` | Row `{id, cwd, matched}` decoded into `{id, cwd, hasCheckpointForRun}` |
| 326–335 | `ProjectionRoutableSubagent` | `{childThreadId, providerThreadId}` |
| 337–356 | `ProjectionInheritedBackgroundTurnItem`, `ProviderSwitchHistoryItem`, `HANDOFF_HISTORY_ITEM_TYPES` | See section 11 |
| 358–451 | context interfaces | Checkpoint capture and rollback, provider control, runtime recovery, pending user inputs, provider context, runtime response |
| 453–465 | `PROMPT_NARROWING_BLOCKING_FILTERS` | Section 7 |
| 467–545 | `ProjectionRecordFilter` | Section 7 |
| 549–565 | `inheritsForkConversation` | A run fork inherits its source's history unless a `portable_context` fork transfer's handoff delivered no history messages |
| 567–595 | `ProjectionRecordField`, `ProjectionRecords`, timeline page types | |
| 597–653 | `ShellSnapshotOptions`, `ActiveShellIndexEntry`, `ActiveThreadListEntry`, older-settled types | |
| 655–1045 | `ProjectionStoreV2Shape` | Section 2 |
| 1047–1059 | `ProjectionWindow`, `ProjectionStoreV2` service tag | Tag string `t3/orchestration-v2/ProjectionStore/ProjectionStoreV2` |
| 1061–1070 | `ProviderBatchProjection`, `ProviderBatchProjectionState` | Section 12 |
| 1073–1086 | `writeThreadTouches` (exported) | Section 3.3 |
| 1088 | `ORCHESTRATION_V2_PROJECTION_SCHEMA_VERSION = 2` | |
| 1090–1164 | `upsertById`, `attributePendingBackgroundTasks`, `upsertProviderTurn`, `preserveRunRecordedFields`, `preserveCompletionDelivery` | Fold helpers |
| 1166–1192 | `emptyProjection` (exported) | |
| 1194–1392 | `applyToProjection` (exported) | In-memory fold |
| 1394–1514 | row types, `encodeTimelineSources`, `shellIndexLineage` | |
| 1516–1672 | `encodeIdList`, `matchesNothing`, encoders and decoders | |
| 1674–1704 | `parseEncodedPayload`, `stringField`, `nullableStringField`, `booleanInt`, `decodeRows` | |
| 1708–1749 | `messageIdForTurnItem`, `sortMessagesByTurnItemOrder` | Message order (6.3) |
| 1751–1989 | visible-turn-item builders | Section 6.4 |
| 1991–2035 | `pendingRuntimeRequestSummary`, `secretRequestAsPendingInput`, `waitsOnUser`, `linkCardStillAsks` | Shell pending request (9.2) |
| 2037–2247 | `threadShellFromProjection` (exported) | In-memory shell (9.1) |
| 2249–2323 | shell run helpers | 9.2 |
| 2325–2463 | `ShellThreadState`, `shellStatusFromStoredRunStatus`, `itemCountThroughRun`, `shellForkSourceIds`, `visibleItemCountForShell` | SQL shell support (9.3) |
| 2465–2564 | `shellFromState` | SQL shell assembly (9.3) |
| 2570–2584 | `INLINE_WORK_OUTPUT`, `isInlineWorkOutput` | 3.2 |
| 2588 | `layer` | Start of the closure, which runs to the end of the file |

Inside the `layer` closure, in range:

| Lines | Item | Role |
|---|---|---|
| 2594–2730 | SQL fragments | Index hints and shared predicates (section 11) |
| 2731–2778 | timeline index types, `TIMELINE_INDEX_CACHE_LIMIT`, `timelineIndexes` | Section 12 |
| 2780–3760 | `apply` | SQL fold |
| 3764–4374 | `retainedWindowRows` | Window row selection (8) |
| 4376–4441 | `turnItemPredicates`, `turnItemMatch`, `turnItemRunIdsMatch`, `threadColumn`, `runIdsMatch` | Filter SQL |
| 4443–4511 | `recentCommandRunIds` | 7.2 |
| 4513–4520 | `readCommandPrompts` | |
| 4522–4592 | `completedCommandRunFloor` | 7.3 |
| 4595–4645 | `commandTurnItems` | 7.4 |
| 4647–5819 | `readCanonicalProjection` | The reader behind every projection read |
| 5821–6013 | `readProjection` | Adds `visibleTurnItems`, following forks |
| 6015–6144 | `getLimitRecoveryCandidates` | 10.1 |
| 6146–6172 | `getLimitRecoveryWakeAt` | 10.2 |
| 6174–6382 | `getRecoveryThreadIds` | 10.3 |

---

## 2. The store's interface (655–1045)

Every member of `ProjectionStoreV2Shape`. "Here" means implemented in lines 1–6383; the rest are implemented after 6383 (note 17) and are listed only by signature.

| Member | Here? | Notes |
|---|---|---|
| `apply(event)` | yes | SQL fold, section 3. **Replay core.** |
| `getThreadProjection(threadId)` | wrapper at 6802 | `sql.withTransaction(readProjection(threadId, new Set()))` on the read-only connection (12236). The verifier's `result.projections` come from this. **Replay core.** |
| `getThreadRecords(threadId, fields, filter)` | wrapper at 8374 | `readCanonicalProjection(threadId, undefined, fields, filter)` in a transaction, then picks `thread` plus `fields`. Section 7. **Replay core.** |
| `getForkSourceRunIds(threadId)` | at 8352 | Read for 6.4. |
| `getShellSnapshot`, `readShellSnapshot`, `getThreadShell` | no | Use `shellFromState` and `visibleItemCountForShell` from this range (section 9). |
| `getThreadSnapshot`, `getThreadSnapshotWindow`, `getTimelinePage`, `getThreadHistoryPage` | no | Window readers use `retainedWindowRows` and `readProjection` with a window (section 8). |
| `getLimitRecoveryCandidates`, `getLimitRecoveryWakeAt`, `getRecoveryThreadIds` | yes | Section 10. |
| `carryProviderTurnContextUsage`, `searchThreadStream`, `searchThread`, `getThreadAttachmentIds`, `getMessageCount`, `getTranscriptByteFloor`, `getSubagentCount`, `getRunCount`, `listAppOwnedChildThreadIds`, `findAppOwnedTaskThreadId`, `listLiveNestedThreads`, `hasPendingDelegatedCompletion`, `getNextTurnItemOrdinal`, `getTurnItem`, `getMessagesById`, `getPullRequestSnapshot`, `getAgentAwarenessSnapshot`, `listActiveSubagentThreadIds`, `countThreads`, `countArchivedThreadMessages`, `listActiveShellIndex`, `listActiveThreads`, `listOlderSettledThreads`, `hasProviderThread`, `findGuestShareThreadId`, `getThread`, `findThread`, `getSettlementCandidates`, `getThreadsWithPullRequests`, `getThreadLinkMetadata`, `getThreadTitles`, `getThreadWorktreePaths`, `getOpenRemoteDelegatedTasks`, `getTurnStartContext`, `getTurnStartHistory`, `getProviderSwitchHistory`, `getInheritedBackgroundTurnItems`, `getRuntimeRecoveryProjection`, `getPendingNativeUserInputs`, `getPlan`, `hasUnpairedRunInterruptRequest`, `hasRunInterruptRequest`, `getRunProviderRecords`, `getRunCardRecords`, `isNodeStored`, `getRuntimeRequest`, `getProviderControlContext`, `getRunningTurnContext`, `getThreadProviderContext`, `getRuntimeResponseContext`, `getCheckpointContext`, `getCheckpointRefresh`, `getCheckpointCaptureContext`, `getCheckpointRollbackContext`, `getRunMessage`, `getRun`, `getDelegatedChildControls`, `canStartQueuedRun`, `getHeldQueuedRuns`, `getUnreadableThreadIds` | no | Note 17. |

Doc comments in the interface that state contracts:

- `getThreadAttachmentIds`: files thread deletion may remove; `includeShownByLiveFork` adds files a live fork shows (666).
- `getTranscriptByteFloor`: bytes of tool output a transcript export is sure to hold, or 0 when it fits in `limit` (683).
- `listAppOwnedChildThreadIds`: in task order, without decoding the tasks (690).
- `listLiveNestedThreads`: undeleted subagents and side chats in the root family, archived or not (698).
- `getAgentAwarenessSnapshot.completedAfter`: limits catch-up scans to active listed threads that may be live or completed after this UTC ISO cutoff, plus live subagent children (748).
- `countThreads`: not deleted, archived included (762). `listActiveShellIndex`: every active thread in shell order (768). `listOlderSettledThreads`: newest settle first; `counts` only for `limit: 0` (651, 777).
- `readShellSnapshot` returns a second effect: the caller runs the read inside its own transaction and the decode after commit (782–788).
- `findGuestShareThreadId`: scans thread rows; only redeem uses it (799).
- `findThread`: like `getThread` but a miss is `null` (806).
- `getLimitRecoveryWakeAt`: epoch ms of the next armed reset or snooze end after `now` (815).
- `getOpenRemoteDelegatedTasks`: delegated tasks in a linked environment with work left here (840–844).
- `hasRunInterruptRequest`: reads one index entry (904).
- `getRunProviderRecords`: one run and node with the run's provider thread, active attempt and provider turn, read together (909).
- `getDelegatedChildControls`: the `windowSize` runs that ended last, unfinished runs, the runs of `taskIds` and their wakes; `runsFloor` is set when older runs were left out (987–991).
- `getThreadSnapshotWindow`: context handoffs come without `history` and `delivery` (1025).

---

## 3. The SQL fold `apply` (2780–3760) — replay core

`apply` is `Effect.fnUntraced` over one event. Every error is mapped to `ProjectionStoreApplyEventError { eventType: event.type }` (3751–3760). Who calls it, and in what transaction, is in note 01 (`EventSink.applyStoredEvents`, one call per event, `concurrency: 1`).

### 3.1 Prologue (2784–2802)

1. **Cache eviction.** Every cached timeline index whose `threadIds` include `event.threadId` is deleted (2784–2786).
2. **Deferred touch flush.** `rewrittenThreadId` is `event.threadId` for any `thread.*` event, `payload.appThreadId` for `provider-thread.updated`, otherwise null. If a provider batch is active and holds a deferred `updated_at` touch for that thread, the touch is removed from the batch and written now, because these events rewrite the thread row from what they read (2788–2802).

### 3.2 Per event

Every upsert is `INSERT ... ON CONFLICT(<id>) DO UPDATE SET` every listed column to `excluded.*`, which keeps the rowid. Index columns come from the event payload, or from the **encoded** payload JSON for timestamps (`stringField`/`nullableStringField` on `JSON.parse(payloadJson)`, so the column text equals the JSON text). `payload_json` is the `fromJsonString(<X>Json schema)` encoding of the payload.

| Event | Table and key | What is written |
|---|---|---|
| `thread.pull-request-link-updated` | threads | Reads the thread with `getThread`, then calls `apply` recursively as `thread.pull-request-synced` with payload `applyThreadPullRequestLinkUpdate(thread, payload)` (2805–2813). That function only rewrites `pullRequests` (it replaces the first link with an equal key and drops later duplicates; `packages/source-control-core/src/shared/threadPullRequests.ts:436–452`), so `updatedAt` stays. |
| `thread.visit-recorded` | threads | Same pattern: `getThread`, then `apply` as `thread.visited` with `applyOrchestrationV2ThreadVisit(thread, payload)`, which sets `lastVisitedAt` and, if present, `opens` (`packages/contracts/src/orchestrationV2.ts:668–677`) (2814–2822). |
| `thread.created`, `archived`, `unarchived`, `deleted`, `settled`, `unsettled`, `snoozed`, `unsnoozed`, `auto-settle-set`, `pinned`, `unpinned`, `pin-reordered`, `active-reordered`, `tags-updated`, `tool-overrides-updated`, `visited`, `marked-unread`, `metadata-updated`, `pull-request-synced`, `issue-synced`, `runtime-mode-updated`, `interaction-mode-updated`, `model-selection-updated`, `provider-switched`, `guest-share-updated` | `orchestration_v2_projection_threads` by `thread_id` | Full payload replace. Columns: `project_id`, `title`, `default_provider` **and** `provider_instance_id` (both `payload.providerInstanceId`), `runtime_mode`, `interaction_mode`, `active_provider_thread_id`, `created_at`, `updated_at`, `archived_at`, `deleted_at`, `payload_json` (2871–2914). `fork_run_ids_json` is not in the upsert, so it survives later thread events. |
| ↳ `thread.settled` extra | `pending_settle_scripts` | When `payload.settledOverride === "settled"`, `worktreePath !== null` and the encoded `settledAt` is non-null: `INSERT (thread_id, settled_at) SELECT ... WHERE NOT EXISTS (thread row whose $.settledAt equals this settledAt) ON CONFLICT (thread_id) DO UPDATE SET settled_at`. Runs **before** the thread upsert, so a re-emitted settlement with an unchanged `settledAt` is skipped (2855–2870). |
| ↳ `thread.created` with `forkedFrom.type === "run"` | threads | `UPDATE ... SET fork_run_ids_json = (SELECT json_group_array(run_id) FROM runs WHERE thread_id = <source> AND ordinal <= <ordinal of forkedFrom.runId> AND status <> 'rolled_back') WHERE thread_id = <new> AND fork_run_ids_json IS NULL`. Only the first application sets it (2915–2932). `json_group_array` has no `ORDER BY`, so the array order is SQLite's scan order; every reader treats it as a set. |
| `run.created`, `run.updated` | `orchestration_v2_projection_runs` by `run_id` | Columns `thread_id`, `ordinal`, `provider` and `provider_instance_id` (both `providerInstanceId`), `provider_thread_id`, `status`, `requested_at`, `completed_at`. On conflict, `payload_json` is the new payload, then three times `keepRecordedRunField` for `$.delegatedCompletion`, `$.restartCancelledBackgroundWork`, `$.explicitQueue` (old value copied in when the new JSON lacks the key, `json_type IS NULL`, and the old has it), then `keepRecordedRunOutput`: if the old row has `$.output` (any JSON type, including null) it always wins (2936–2985; fragments at 2650–2675). |
| `run.background-work-cancelled` | runs | `json_set(payload_json, '$.restartCancelledBackgroundWork', json(...))` where `run_id` and `thread_id` match; nothing else changes. No row, no write (2987–3002). |
| `run.output-submitted` | runs | `json_set(payload_json, '$.output', json(...))`, same guard (3003–3012). |
| `run-attempt.created`, `run-attempt.updated` | `orchestration_v2_projection_run_attempts` by `attempt_id` | `thread_id` is **`event.threadId`**, not a payload field; `run_id`, `attempt_ordinal`, `root_node_id`, `provider`/`provider_instance_id`, `provider_thread_id`, `provider_turn_id`, `status`. Plain replace (3013–3057). |
| `node.updated` | `orchestration_v2_projection_nodes` by `node_id` | `thread_id`, `run_id`, `parent_node_id`, `root_node_id`, `kind`, `status`, `provider_thread_id`, `provider_turn_id`, `started_at`, `completed_at`. Plain replace. Then `batch.nodeReads.set(id, payloadJson)` when in a provider batch (3058–3106). |
| `subagent.updated` | `orchestration_v2_projection_subagents` by `subagent_id` | `thread_id`, `run_id`, `parent_node_id`, `provider`/`provider_instance_id`, `driver`, `provider_thread_id`, `child_thread_id`, `origin`, `status`, `started_at`, `completed_at`, `updated_at`, `completion_delivery_state` (= `completionDelivery?.state ?? null`). On conflict `completion_delivery_state = COALESCE(new, old)`, and `payload_json` copies the old `$.completionDelivery` in when the new payload lacks it (3107–3181). |
| `provider-session.attached`, `provider-session.updated` | `orchestration_v2_projection_provider_sessions` by `provider_session_id` | `thread_id` = `event.threadId`, `provider`/`provider_instance_id`, `driver`, `status`, `updated_at`. Plain replace. `attached` also does `INSERT OR IGNORE` into `orchestration_v2_projection_provider_session_bindings (provider_session_id, thread_id)` (3182–3227). |
| `provider-session.detached` | bindings | `DELETE` the binding for `(payload.providerSessionId, event.threadId)`. **The session row is kept**, with its status (3228–3235). |
| `provider-thread.updated` | `orchestration_v2_projection_provider_threads` by `provider_thread_id`, then threads | If any `pendingBackgroundTasks` entry lacks `runId`, read the stored row and run `attributePendingBackgroundTasks` (3.4). Columns: `thread_id` = **`payload.appThreadId`**, `owner_node_id`, `provider`/`provider_instance_id`, `driver`, `provider_session_id`, `status`, `first_run_ordinal`, `last_run_ordinal`, `updated_at`. Plain replace. Then, when `appThreadId !== null` and the payload is not a queued placeholder (`isQueuedProviderThreadPlaceholder`), read the app thread row and rewrite it with `activeProviderThreadId = payload.id` and `updatedAt = payload.updatedAt` (the provider thread's), updating `active_provider_thread_id`, `updated_at` and `payload_json` (3236–3331). |
| `provider-turn.updated` | `orchestration_v2_projection_provider_turns` by `provider_turn_id` | If `tokenUsage` is undefined, read the stored row and carry its `tokenUsage` (`upsertProviderTurn`). Columns: `thread_id` = `event.threadId`, `provider_thread_id`, `node_id`, `run_attempt_id`, `ordinal`, `status`, `started_at`, `completed_at` (3332–3390). |
| `runtime-request.updated` | `orchestration_v2_projection_runtime_requests` by `runtime_request_id` | `thread_id` = `event.threadId`, `node_id`, `provider_turn_id`, `kind`, `status`, `created_at`, `resolved_at` (3391–3429). |
| `message.updated` | `orchestration_v2_projection_messages` by `message_id` | `thread_id`, `run_id`, `node_id`, `role`, `streaming` (0/1), `created_at` and `updated_at` (encoded through `Schema.DateTimeUtcFromString`, the same codec as the payload), `payload_json`, `search_text` = `null` while streaming, else `readableSearchText(text)` (`messageSearchIndex.ts`, note 10). FTS triggers fire on this table (schema 1193–1342) (3430–3472). |
| `plan.updated` | `orchestration_v2_projection_plans` by `plan_id` | `thread_id`, `run_id`, `node_id`, `kind`, `status` (3473–3504). |
| `turn-item.updated` | `orchestration_v2_projection_turn_items` by `turn_item_id` | `thread_id`, `run_id`, `node_id`, `provider_thread_id`, `provider_turn_id`, `parent_item_id`, `ordinal`, `type`, `status`, `updated_at` (encoded), `payload_json`, `inline_work_output` = 1 only for `dynamic_tool` items whose payload JSON matches `isInlineWorkOutput` (3505–3555). Count triggers on this table maintain `orchestration_v2_projection_turn_item_counts` and `..._thread_item_counts` (schema 769–960); `apply` does not write those tables. |
| `checkpoint-scope.created` | `orchestration_v2_projection_checkpoint_scopes` by `scope_id` | `thread_id`, `run_id`, `node_id`, `provider_thread_id`, `kind`, `ordinal_within_parent`, `advances_app_run_count` (0/1), `created_at` (3556–3597). |
| `checkpoint.captured` | `orchestration_v2_projection_checkpoints` by `checkpoint_id` | `thread_id`, `scope_id`, `run_id`, `node_id`, `ordinal_within_scope`, `app_run_ordinal`, `status`, `captured_at` (3598–3639). |
| `checkpoint.rollback-requested` | none | Only the touch below (3640–3641). |
| `context-handoff.updated` | `orchestration_v2_projection_context_handoffs` by `context_handoff_id` | `thread_id` = `payload.threadId`, `target_run_id`, `to_provider_thread_id`, `strategy`, `status`, `updated_at` (3642–3677). |
| `context-transfer.created`, `.updated` | `orchestration_v2_projection_context_transfers` by `context_transfer_id` | `source_thread_id`, `target_thread_id`, `target_run_id`, `type`, `status`, `updated_at`. No `thread_id` column (3678–3716). |

`isInlineWorkOutput(payloadJson)` (2570–2584): true if the JSON matches `/htmlRender|<MCP_APP_OUTPUT_KEY>|"viewedImagePath"|sentMessage/i`, or if after the first `"toolName":"` (case-insensitive) the rest matches `/(?:delegate.task|send.to.user)"/is`. The comment says it mirrors the `LIKE` backfill in migration 095. The value of `MCP_APP_OUTPUT_KEY` (`@t3tools/shared/mcpApp`) was not read.

### 3.3 Thread touch (3718–3750)

After the switch, every event that is **not** one of the 27 thread event types (the 25 in the table plus `visit-recorded` and `pull-request-link-updated`) bumps the thread:

```
updatedAt = encode(event.occurredAt)
batch ? batch.threadTouches.set(event.threadId, updatedAt)
      : writeThreadTouches(sql, {event.threadId → updatedAt})
```

`writeThreadTouches` (1073–1086) runs, per entry, `UPDATE orchestration_v2_projection_threads SET updated_at = ?, payload_json = json_set(payload_json, '$.updatedAt', ?) WHERE thread_id = ?`. In a provider batch, the last touch per thread wins and is written once before commit (EventSink.ts:1144–1166), unless a thread rewrite flushes it earlier (3.1).

So, after any sequence of events, the stored `thread.updatedAt` is the `occurredAt` of the last non-thread event or the `payload.updatedAt` of the last thread event, whichever came last. For `provider-thread.updated` whose `appThreadId` equals `event.threadId`, the rewrite to `payload.updatedAt` is immediately overwritten by the touch.

### 3.4 Fold helpers shared by both folds (1090–1164)

- `upsertById(items, next)`: replace in place if the id exists, else append (1090–1099).
- `attributePendingBackgroundTasks(next, previous, runId)` (1102–1119): if every task has `runId`, return `next`. Otherwise each task without `runId` gets the `runId` the same `taskId` had in `previous` (even if that was `undefined`; `known.has` is checked first), else `event.runId`. If the result is still `undefined` the task is left without one. Comment: "Adapters resend whole rosters without runs, so a task keeps the run it first appeared under."
- `upsertProviderTurn` (1121–1132): `tokenUsage = next.tokenUsage ?? current.tokenUsage`, key omitted if both absent.
- `preserveRunRecordedFields` (1134–1154): keep `delegatedCompletion`, `restartCancelledBackgroundWork`, `explicitQueue` from `current` when `next` lacks them; always keep `current.output` when defined ("Only a submission sets the output; a lifecycle write carries it as it was when read").
- `preserveCompletionDelivery` (1156–1164): keep `current.completionDelivery` when `next` lacks it.

---

## 4. The in-memory fold `applyToProjection` (1194–1392) — replay core, command side

Exported and used by the orchestrator only: `getProjectionWithPendingEvents` (Orchestrator.ts:2145–2175, which special-cases `thread.created` itself), four sites at Orchestrator.ts 8024–8142 (inside the message dispatch range of note 03) and one in delegated completion (14651–14665). The wire projection never comes from it.

`emptyProjection(event)` (1166–1192): `thread = payload`, all 16 arrays empty, `updatedAt = occurredAt`.

`base` = projection with `thread.updatedAt = occurredAt` and `updatedAt = occurredAt`.

| Event | Result |
|---|---|
| `thread.pull-request-link-updated` | `thread = applyThreadPullRequestLinkUpdate(thread, payload)`. No bump of either `updatedAt`. |
| `thread.created` … `guest-share-updated` (18 types: created, archived, unarchived, deleted, settled, unsettled, snoozed, unsnoozed, auto-settle-set, pinned, unpinned, pin-reordered, metadata-updated, runtime-mode-updated, interaction-mode-updated, model-selection-updated, provider-switched, guest-share-updated) | `{...base, thread: payload}`: `thread.updatedAt` is the payload's, `projection.updatedAt = occurredAt`. |
| `thread.active-reordered`, `tags-updated`, `tool-overrides-updated`, `pull-request-synced`, `issue-synced` | `thread = payload`, `updatedAt = payload.updatedAt`. Comment: "Reordering and PR refreshes preserve the orchestrator's activity timestamp." |
| `thread.visited`, `thread.marked-unread` | `thread = payload`, no bump. |
| `thread.visit-recorded` | `thread = applyOrchestrationV2ThreadVisit(thread, payload)`, no bump. |
| `run.created`, `run.updated` | `upsertById` with `preserveRunRecordedFields`, then `withLocalVisibleTurnItems`. |
| `run.background-work-cancelled` | Set `restartCancelledBackgroundWork` on the matching run. |
| `run.output-submitted` | Set `output` on the matching run. |
| `run-attempt.created`, `.updated` | `upsertById`, then `withLocalVisibleTurnItems`. |
| `node.updated` | `upsertById`. |
| `subagent.updated` | `upsertById` with `preserveCompletionDelivery`. |
| `provider-session.attached`, `.updated` | `upsertById`. |
| `provider-session.detached` | Remove the session from `providerSessions`. |
| `provider-thread.updated` | If `appThreadId === thread.id` and not a queued placeholder, `thread.activeProviderThreadId = payload.id`. `upsertById` with `attributePendingBackgroundTasks(payload, previous, event.runId)`. |
| `provider-turn.updated` | `upsertProviderTurn`. |
| `runtime-request.updated`, `message.updated`, `plan.updated`, `checkpoint-scope.created`, `checkpoint.captured`, `context-handoff.updated`, `context-transfer.created`, `.updated` | `upsertById` into the matching array. |
| `turn-item.updated` | `upsertById`, then `withLocalVisibleTurnItems`. |
| `checkpoint.rollback-requested` | `base` (bump only). |

`withLocalVisibleTurnItems` (1785–1792) sets `visibleTurnItems` to the local rows only (6.4); it never builds fork rows.

---

## 5. Differences between the two folds

The overview says the fold exists twice. These are the differences found in this range. None of them reaches the verifier, because the wire projection is always read from SQL (section 6). They matter for command decisions that read `getProjectionWithPendingEvents`.

| # | Topic | SQL (`apply` + `readProjection`) | In-memory (`applyToProjection`) |
|---|---|---|---|
| 1 | `projection.updatedAt` | Always `thread.updatedAt` from the stored row (5804). Confirmed in all 158 verifier projections. | `occurredAt` of the last event, or `payload.updatedAt` for the five reorder/sync types; not bumped by `visited`, `marked-unread`, `visit-recorded`, `pull-request-link-updated`. Thread events of the 18-type group set `projection.updatedAt = occurredAt` while `thread.updatedAt = payload.updatedAt`, so the two can differ. |
| 2 | Array order | Sorted by SQL (6.2). | Insertion order of first `upsertById`. |
| 3 | `visibleTurnItems` | Local rows, or inherited + marker + local for run forks (6.4). | Local rows only, recomputed only on run, attempt and turn-item events. Other events leave the previous array, which can be stale for forks. |
| 4 | Provider session detach | Deletes the binding; the session row stays. A full read joins through bindings, so the session disappears from this thread only. | Removes the session from the array. |
| 5 | Provider sessions in a thread | Every session bound to the thread, whichever thread's event attached it. | Only sessions whose events were folded into this projection. |
| 6 | Provider threads in a thread | `thread_id = T`, or owned by one of T's nodes, or the provider thread of one of T's subagents (5303–5312). | Only `provider-thread.updated` events folded here. |
| 7 | `provider-thread.updated` for another app thread | Rewrites **that** thread's row: `activeProviderThreadId` and `updatedAt = providerThread.updatedAt` (not `occurredAt`). The touch goes to `event.threadId`. | Only compares `appThreadId` to the folded thread. |
| 8 | `provider-thread.updated` for the same thread | Final `thread.updatedAt = occurredAt` (rewrite then touch). | `occurredAt` (base). Same result. |
| 9 | Thread-row-missing on `provider-thread.updated` | Skipped silently (3312). | n/a. |
| 10 | Run preserve rules | `json_type(new, path) IS NULL` (key absent). An explicit JSON `null` in the new payload overrides. `$.output` is kept when the old JSON has it, including `null`. | `next.X === undefined`. Equivalent: the four fields (`delegatedCompletion`, `restartCancelledBackgroundWork`, `explicitQueue`, `output`) are `Schema.optional(X)` with no `null` in `X` (`orchestrationV2.ts` 912–943), so the stored payload has the key or leaves it out and never holds `null`. In memory the key can be present with the value `undefined`, which the wire form writes as `null`; `=== undefined` reads that as unset too. The same holds for `completionDelivery`, `tokenUsage` and a task's `runId`. Checked by running both folds of upstream against `talia-projection` on the answer key's events. |
| 11 | Turn item moved by normalization | A changed `ordinal` re-sorts the item (`ORDER BY ordinal, turn_item_id`). | Keeps its first array position; `activeLocalTurnItems` positions follow array order. |
| 12 | Thread events and touches | `thread.*` events never touch; every other event touches `event.threadId`. | Every non-thread event bumps via `base`. Same `thread.updatedAt` result. |
| 13 | `fork_run_ids_json`, `pending_settle_scripts`, `search_text`, `inline_work_output`, `completion_delivery_state`, bindings | Written. | No counterpart. |

A third fold exists in the web client (`packages/client-runtime/src/state/orchestrationV2Projection.ts:332` calls `applyThreadPullRequestLinkUpdate`). It was not read.

---

## 6. Reading the wire thread projection — replay core

### 6.1 Call chain

`getThreadProjection(threadId)` (6802) → `sql.withTransaction(readProjection(threadId, new Set()))` on the read-only connection → `readCanonicalProjection(threadId, undefined, undefined)` (5838) → `visibleTurnItems` from 6.4. A missing thread row fails with `ProjectionStoreThreadNotFoundError` (4661–4663); other failures become `ProjectionStoreReadError`.

### 6.2 Field by field, full read (no window, no fields, no filter)

With no filter every `matchesNothing(...)` is false and no recent-run narrowing applies. The 14 record queries run through `Effect.all` (sequential by default), after the thread and turn items.

| Field | Source | Filter | Order |
|---|---|---|---|
| `thread` | `orchestration_v2_projection_threads.payload_json` | `thread_id = T` | |
| `turnItems` | `turn_items.payload_json` | `thread_id = T` | `ordinal ASC, turn_item_id ASC` (4729–4746) |
| `runs` | `runs.payload_json` | `thread_id = T` | `ordinal ASC` |
| `attempts` | `run_attempts.payload_json` | `thread_id = T` | `run_id ASC, attempt_ordinal ASC`. Ordered by the run id **string**, not the run ordinal. |
| `nodes` | `nodes.payload_json` | `node.thread_id = T` | `COALESCE(started_at, '') ASC, node_id ASC` (nodes without a start come first) |
| `subagents` | `subagents.payload_json` | `thread_id = T` | `COALESCE(started_at, '') ASC, subagent_id ASC` |
| `providerSessions` | `provider_sessions` join `provider_session_bindings` | `bindings.thread_id = T` | `sessions.updated_at ASC, provider_session_id ASC` |
| `providerThreads` | `provider_threads` | `thread_id = T OR owner_node_id IN (nodes of T that own a provider thread) OR provider_thread_id IN (T's subagents' provider threads)` | `COALESCE(first_run_ordinal, 0) ASC, provider_thread_id ASC` |
| `providerTurns` | `provider_turns` | `thread_id = T` | `provider_thread_id ASC, ordinal ASC` |
| `runtimeRequests` | `runtime_requests` | `thread_id = T` | `created_at ASC, runtime_request_id ASC` |
| `messages` | `messages` | `thread_id = T` | Read `created_at ASC, message_id ASC`, then re-sorted by `sortMessagesByTurnItemOrder` (6.3) |
| `plans` | `plans` | `thread_id = T` | `plan_id ASC` |
| `checkpointScopes` | `checkpoint_scopes` | `thread_id = T` | `ordinal_within_parent ASC, scope_id ASC` |
| `checkpoints` | `checkpoints` | `thread_id = T` | `scope_id ASC, ordinal_within_scope ASC` |
| `contextHandoffs` | `context_handoffs` | `thread_id = T` | `rowid ASC` (first-insert order; upserts keep rowids) |
| `contextTransfers` | `context_transfers` | `source_thread_id = T OR target_thread_id = T` | `rowid ASC` |
| `visibleTurnItems` | computed | | 6.4 |
| `updatedAt` | `thread.updatedAt` | | |

Every `payload_json` is decoded with its `*Json` schema; a decode failure fails the whole read with `ReadError` (`decodeRows`, 1695–1704). Time columns compare as ISO text, which orders correctly because the codec writes a fixed format.

The extra SQL lookup of first item ordinals per message (5759–5784) runs only when `fields` is given, so it does not run for a full read.

### 6.3 Message order (1708–1749)

`sortMessagesByTurnItemOrder(messages, turnItems, seed)`:

1. For each `user_message` or `assistant_message` turn item, record the smallest `ordinal` per `messageId` (seeded with the SQL lookup when it ran).
2. Sort by that ordinal (messages with no item get `Number.MAX_SAFE_INTEGER`), then `createdAt` in epoch ms, then `left.id.localeCompare(right.id)`.

`localeCompare` is locale-aware: it is not byte order (for example it sorts case-insensitively first). It is reached only for equal ordinal and equal `createdAt`. A Rust port needs an ICU-like comparison there, or proof that ids never tie that far.

### 6.4 `visibleTurnItems` (1751–1989, 5821–6013)

**Local rows** (`activeLocalTurnItems`, 1751–1766): filter `projection.turnItems` (in SQL order) with `createOrchestrationV2TurnItemVisibility({runs, attempts, items})` (`packages/shared/src/orchestrationV2Timeline.ts:83–129`), then number them from 0: `{position, visibility: "local", sourceThreadId: item.threadId, sourceItemId: item.id, item}`. An item is hidden when:

- its run is `rolled_back`;
- it is a `user_message` with `inputIntent === "queued_turn"` and its run is held: `queued`, or `cancelled` with no `startedAt` (`isHeldRun`, Timeline.ts:46–49);
- it is a `run_interrupt_result` whose `(runId, nodeId)` is the root of a `superseded` attempt and the run has no `run_interrupt_request` item with status other than `cancelled`.

**Which threads get fork rows** (`inheritedRunFork`, 1936–1940): `thread.forkedFrom.type === "run"` and `thread.lineage.sideChat !== true`. Side chats show only their own rows.

**`readProjection` for a full read (5821–6013):**

1. Read the canonical projection.
2. If not a run fork, or the source is already in `seenThreadIds` (cycle guard), return local rows.
3. `inheritedRunIds = getForkSourceRunIds(threadId)` (8352–8372): the stored `fork_run_ids_json`, or, if that is null, the source's runs with `ordinal <=` the fork run's ordinal, excluding runs `rolled_back` with `julianday(completed_at) < julianday(fork.created_at)`.
4. With no window, `sourceWindow` is undefined and the inherited-count shortcut (5951–5989) is skipped.
5. `sourceProjection = readProjection(source, seen ∪ {threadId})`: a full read of the source, recursively, including its own fork rows. A missing source thread fails the whole read.
6. `visibleTurnItems = buildVisibleTurnItems({projection, sourceProjection, inheritedRunIds})`.

**`buildVisibleTurnItems` (1942–1989)** returns, renumbered from `inheritedRowCount ?? 0` (0 here):

1. **Inherited rows** (`visibleTurnItemsThroughRun`, 1893–1933). Empty if the fork run is not among the source's runs. Otherwise:
   - every row of `source.visibleTurnItems` whose `item.threadId !== source.thread.id` or whose item is a `fork` marker, re-marked `visibility: "inherited"`, keeping its `sourceThreadId` and `sourceItemId`;
   - then the source's own turn items that pass `createInheritedTurnItemVisibility` and `isTurnItemAtOrBeforeRun`, as `{visibility: "inherited", sourceThreadId: item.threadId, sourceItemId: item.id, item}`.
   - `createInheritedTurnItemVisibility` (1842–1860) runs the local visibility rule over a changed run list: a `rolled_back` run that has a `cancelled` attempt is presented as `cancelled`; any other `rolled_back` run is dropped from the list, which makes its items visible. Comment: run ordinals enforce the fork cutoff, so later rollbacks do not hide inherited history, while cancellation evidence for undelivered input is kept.
   - `isTurnItemAtOrBeforeRun` (1827–1838): a runless item passes only when `source.thread.historyOrigin === "v1_import"`; otherwise the item's run must be in `inheritedRunIds` (`forkMemberRunOrdinals`, 1885–1891) with ordinal ≤ the fork run's ordinal.
2. **The fork marker** as `{visibility: "synthetic", sourceThreadId: forkedFrom.threadId, sourceItemId: marker.id, item: marker}`.
3. **Local rows** (`activeLocalTurnItems` of the fork), as `local`.

**Fork marker literal** (`makeForkMarkerTurnItem`, 1801–1825):

```
id: "turn-item:fork:<fork thread id>"
threadId: <fork thread id>
runId: null, nodeId: null, providerTurnId: null, nativeItemRef: null, parentItemId: null
ordinal: 0
status: "completed"
title: "Forked from conversation"
startedAt: null
completedAt: <fork thread createdAt>, updatedAt: <fork thread createdAt>
type: "fork"
source: { type: "run", threadId: <source thread id>, runId: <fork run id> }
targetThreadId: <fork thread id>
```

The marker is not stored; it exists only in `visibleTurnItems`. Its row's `sourceThreadId` is the **source** thread while `item.threadId` is the fork.

`forkInheritedRunOrdinals` (1874–1883, exported, used by `ThreadTitleRegenerationService.ts:119`) is the in-memory version of the run cutoff by date; `buildVisibleTurnItems` does not use it.

---

## 7. Filtered reads for commands — replay core

Orchestrator commands read through `getThreadRecords(threadId, fields, filter)` (note 01 lists the filter `readCommandProjection` passes). These rules decide what a command sees, so a Rust port must select the same rows where a decision depends on them.

### 7.1 Generic rules (4647–5819 with `window === undefined`)

- `fields` limits which arrays are read; others are `[]`.
- `matchesNothing(...lists)` (1519–1520): an empty filter list returns `[]` for that array without a query. Turn items short-circuit on any of `turnItemRequestIds`, `turnItemTypes`, `turnItemStatuses`, `turnItemRunIds`, `turnItemNodeIds` being empty.
- `threadColumn(ids)` writes `+thread_id` when an id list is given, only to steer SQLite's index choice.

Per array:

| Array | Filters honoured | Notes |
|---|---|---|
| runs | `runIds` (or `stopRunIds`, 7.2), `includeRestartContinuations`, `runForMessageId`, `scheduledRunMessageId`, `runStatuses`, `includeLatestRun`, `latestRunLimit`, `includeLatestExecutedRun`, recent-command floor (7.3) | `includeRestartContinuations` follows `$.restartContinuationOfRunId` recursively, taking the lowest-ordinal continuation at each hop (4412–4441). `runForMessageId`: the run in that message's `run_id`. `scheduledRunMessageId`: `userMessageId GLOB 'scheduled-task-message:*'` and equal, `ORDER BY ordinal LIMIT 1`. `latestRunLimit`: the N highest-ordinal runs ∪ runs matching `runStatuses`. `runStatuses` alone: status index. With `includeLatestExecutedRun`: ∪ the run that ended last (`ORDER BY completed_at IS NULL DESC, completed_at DESC, ordinal DESC, run_id DESC`, excluding `queued` and unstarted `cancelled`). With `includeLatestRun`: ∪ the highest-ordinal run **that is not an unstarted `cancelled` run** (5026–5034); the doc comment (500) says only "the thread's highest-ordinal run". `runStatuses: []` alone returns no runs. Always `ORDER BY ordinal ASC`. Runs are **not** narrowed by `recentCommandRuns`. |
| attempts | `attemptIds`, `stopRunIds`, recent runs | `ORDER BY run_id, attempt_ordinal` |
| nodes | `nodeIds`, `nodeRunId`, `omitSettledLeafNodes`, `omitSettledSubagentRecords`, recent runs | `omitSettledLeafNodes` drops nodes of kind `tool_call`, `assistant_message`, `reasoning` with status `completed`/`interrupted`/`failed`/`cancelled`/`rolled_back` and a run, unless the run is live (`preparing`, `queued`, `starting`, `running`, `waiting`). With `omitSettledSubagentRecords` it also drops nodes whose id is a settled subagent's id. |
| subagents | `subagentIds`, `subagentChildThreadIds`, `subagentRunIds`, `omitSettledSubagents` | Settled (`settledSubagent`, 2605–2616): status `completed`/`failed`/`cancelled`/`interrupted`, `completion_delivery_state` in `acknowledged`/`delivered`/`disposed`, and its run not live. `{except}` keeps the named ones. |
| providerSessions | none | Always every bound session. |
| providerThreads | `providerThreadIds`, `providerThreadsWithPendingBackgroundTasksOnly`, `omitSettledSubagentRecords` | The pending-tasks variant keeps rows with `json_array_length($.pendingBackgroundTasks) > 0`. `omitSettledSubagentRecords` keeps only unsettled subagents' provider threads, plus settled ones that share a provider session bound to this thread. |
| providerTurns | `providerTurnIds`, `providerTurnAttemptIds`, `providerTurnAttemptId` (`IS`, so `null` selects runless turns), `providerTurnThreadIds`, `latestProviderTurnOnly`, `latestProviderTurnUsageOnly`, recent runs (through their attempts) | `latestProviderTurnUsageOnly`: rows with `$.tokenUsage`, `ORDER BY julianday($.tokenUsage.updatedAt) DESC, provider_thread_id, ordinal LIMIT 1`. `latestProviderTurnOnly`: `ORDER BY ordinal DESC LIMIT 1` over everything selected (the doc says "of the selected provider thread"; the SQL does not restrict to one thread itself). |
| runtimeRequests | `runtimeRequestStatuses` | |
| messages | `messageIds`, `messageRoles`, `monitorNotificationsOnly` (`$.notification.source.kind = 'monitor'`), `delegatedTaskMessagesOnly` (`DELEGATED_TASK_MESSAGE_CONDITION`), `messageRunIds`, `recentMessageLimit`, recent runs | `recentMessageLimit`: newest N by `created_at DESC, message_id DESC`, then reversed. Afterwards the per-message first-item lookup (5759–5784) runs when `fields` includes messages, there are 2+ messages, and the loaded items do not already cover every user (and, unless all messages are user messages, assistant) item. That lookup uses `json_valid(payload_json)` and the exact type list `('user_message', 'assistant_message')` to match migration 094's index (comment 5773). |
| plans, checkpointScopes, contextHandoffs | none | |
| checkpoints | `checkpointIds` | |
| contextTransfers | `contextTransferStatuses` | Source side ∪ target side. |
| turnItems | `turnItemRequestIds` (`$.requestId`), `turnItemTypes`, `turnItemStatuses`, `turnItemRunId`, `turnItemRunIds` (may contain `null`), `turnItemNodeIds`, `firstUserMessageItemForMessageId` | `firstUserMessageItemForMessageId`: earliest `user_message` item for that message, `ORDER BY ordinal, turn_item_id LIMIT 1`. |

### 7.2 `recentCommandRuns` and `stopRunIds` (4443–4511, 4664–4689)

`recentCommandRunIds(threadId, {keepRunIds, keepMessageId}, forStop)` is the union of:

1. runs with a live status (`queued`, `preparing`, `starting`, `running`, `waiting`);
2. runs with `completed_at IS NULL`, not `queued`, not unstarted `cancelled`;
3. the highest-ordinal run (for Stop: the highest that is not `queued`);
4. the run that ended last (same ordering as `includeLatestExecutedRun`);
5. the run holding `keepMessageId`;
6. for Stop only: runs with an object at `$.delegatedCompletion.delivery`, and run ids taken from pending or running outbox rows `effect_type = 'provider-runtime.continue'` with `effect_id GLOB 'effect:restart-continuation:*'` (the id after that prefix);

then `keepRunIds`, deduplicated.

`stopRunIds` replaces `runIds` with `recentCommandRunIds(threadId, {keepRunIds: stopRunIds}, true)` and also narrows attempts to those runs.

With `recentCommandRuns`, attempts, nodes, provider turns and messages are narrowed to those runs. If `runs` is read and no filter from `PROMPT_NARROWING_BLOCKING_FILTERS` is set (`readsWholeHistory`), the turn items are not read by the usual query; `commandTurnItems` (7.4) supplies them, and `turnItemTypes` has no effect.

### 7.3 `completedCommandRunFloor` (4522–4592, only with `omitOlderCompletedRuns`)

Takes the highest-ordinal `completed` run. It is a floor only if it has `completedAt` and `startedAt`, its `provider_instance_id` equals the thread's `$.modelSelection.instanceId`, no run is active, no run and no root provider thread uses another instance, and no queued run has another instance or a message with `delegatedCompletion` or `notification`. Then `keep_from_ordinal = MIN(floor ordinal, lowest queued ordinal)`. It is used only if the floor run's prompt is a shown user message for its `userMessageId` (`isShownUserMessageItem`). Runs are then filtered to: not completed, or `ordinal >= keep_from_ordinal`, or completed later, or started later, or `$.freshContext IS 1`, or in the recent set.

### 7.4 `commandTurnItems` (4595–4645)

Returns all `error` items with status `failed` (every run), plus `user_message` items of the recent runs and of every `freshContext` run. It then walks model-switch candidates newest first (`isModelSwitchCandidate`, sorted by `runRanAfter`) in doubling batches (1, 2, 4, …), reading their prompts, until a batch holds a run that `anchorsModelSwitch` given the shown message ids. Result sorted by `ordinal`, then id by plain `<` comparison. `modelSwitch.ts` was not read.

---

## 8. Window reads

Used by `getThreadSnapshotWindow`, timeline and history pages (note 17). Not used by `getThreadProjection` or the verifier. Ported in `talia-projection` (`read::window`, `history`); the port, not this summary, is the detailed account. Summary only:

- **`retainedWindowRows(threadId, window)` (3764–4374)** builds an `eligible` CTE: items up to the anchor ordinal, excluding rolled-back runs (unless `requiredRunId` is set), held queued-turn user messages, fork cutoff by `requiredRunId` and `forkRunIdsJson`, and unpaired superseded interrupt results, which is the SQL form of the visibility rules in 6.4. Then:
  - a turn boundary from user turn starts (`turn_start`, `queued_turn`) and run-start notifications, keeping `userTurnLimit + 2` user turns or `THREAD_HISTORY_MAX_RAW_TURNS + 2` (152) raw turns;
  - a tail start that keeps at least `max(rowLimit, THREAD_HISTORY_TURN_SNAPSHOT_ROW_LIMIT)` (502) newest rows whole, and reports `long_turn` when the newest turn has more than `THREAD_HISTORY_PAGE_POLICY.maxTurnItems` (500) rows;
  - deferred-work folding: runs of completed work items (`DEFERRED_WORK_ITEM_TYPES`) longer than `THREAD_HISTORY_INLINE_WORK_ITEM_LIMIT` (150) collapse to their first row with a `deferredWork` cursor (`snapshotSequence: 0`, `inclusive: true`). In `turn` mode a JS planner (`planDeferredWorkGroups`) decides per run, with assistant fold text bounded to 400 characters (`TURN_FOLD_CLASSIFICATION_TEXT_MAX_CHARS`, `boundAssistantFoldTextSql` 2709–2721: longer trimmed text becomes the 400-`x` sentinel; whitespace-only becomes `' '`);
  - the selected rows plus the requests of selected interrupt results, plus the thread's newest item when unanchored.
- **Window record selection in `readCanonicalProjection`**: records are restricted to the retained items' "cohort" (their run, node, provider thread, provider turn, message, plan, checkpoint and handoff ids) plus live records. Nodes follow a recursive parent walk. A `latestTodoList` query (4866–4912) keeps the newest non-superseded todo list visible. Context handoffs lose `$.history`, `$.delivery.omittedItemIds`, `$.delivery.runId`, and get `$.delivery.itemIds = []` (5517–5531). `pruneOffWindowMessages` loads only referenced messages (5599–5738).
- **`readProjection` with a window** reads fork sources with only `runs`, `attempts`, `turnItems`, computes a `sourceWindow` anchored at the source's last item at or before the fork run, and can count inherited rows instead of reading them (5951–5989).

---

## 9. Shell helpers — replay core

The verifier's `shellSnapshot` comes from `getShellSnapshot()` (OrchestratorScenario.ts:779), implemented after line 6383. That code reads SQL rows into a `ShellThreadState` (note 17) and builds each shell with `shellFromState` and `visibleItemCountForShell` from this range. `threadShellFromProjection` is the same mapping over an in-memory projection; the orchestrator uses it only for a `lastErrorClass` check (Orchestrator.ts:7908). Its body defines what each shell field means, so it is the reference for the SQL row queries.

### 9.1 `threadShellFromProjection` (2037–2247): derivations

- `providerSession`: sessions with `providerInstanceId === thread.providerInstanceId`, newest `updatedAt` first.
- `runs`: all runs except silent runs (`isSilentRunForShell`, 2277–2290): not `failed`, its `userMessageId` is an idle compaction message (`idleCompactionOf`, text `IDLE_COMPACTION_TEXT = "/compact"`), and the run has no failed `compaction` item.
- `latestRun`: `usageLimitRunPresentedAsLatest(runs, turnItems, session.lastError)`, else `latestUnheldRun(runs)` (`packages/shared/src/orchestrationV2ThreadError.ts:118–153`): highest ordinal, skipping `queued` with `queueHeld`, and skipping a `cancelled` unstarted run that an earlier non-queued run outlived.
- `activeRun`: highest-ordinal run in `preparing`/`starting`/`running`.
- `activityRun`: highest-ordinal run in those or `waiting`; `liveRunIds` are those runs.
- `pendingRuntimeRequest`: pending requests sorted non-`user_input` first, then newest `createdAt`; summary `{id, kind, createdAt, blocking: responseCapability.type !== "message"}`. When none, or it is `user_input`, the newest-`updatedAt` waiting `secret_request` or `link_request` card that `waitsOnUser` replaces it if its `createdAt` is at least the request's. A card summary is `{id: item.id, kind: "user_input", createdAt: startedAt ?? updatedAt, blocking: true, userOnly: true}` and needs `nodeId !== null`.
  - `waitsOnUser` (2023–2035): a `secret_request` whose run is live, or a `link_request` that neither the latest user-authored message nor the latest completed run's `requestedAt` has moved past (strictly later than the card's `startedAt ?? updatedAt`).
- `userMessages`: user messages that are not idle compactions, newest `updatedAt` first. `latestUserAuthoredMessageAt`: first with `createdBy === "user"` and no `scheduledTaskId`.

### 9.2 Field map

| Shell field | Value |
|---|---|
| `createdBy`, `creationSource`, `id`, `projectId`, `title`, `providerInstanceId`, `modelSelection`, `runtimeMode`, `interactionMode`, `branch`, `worktreePath`, `lineage`, `forkedFrom`, `activeProviderThreadId`, `createdAt`, `archivedAt`, `settledOverride`, `settledAt`, `lastVisitedAt`, `deletedAt` | Copied from the thread |
| `pullRequests` | `threadPullRequestsOf(thread)` |
| `linkedPullRequest`, `branchPullRequest`, `issues`, `historyOrigin`, `linkOrigin`, `delegatedFrom`, `workflowRun`, `handoff`, `toolOverrides`, `activeOrderKey` | Only if defined |
| `activeOrderAt` | Only if `activeOrderKey != null`; then `activeOrderAt ?? null` |
| `tags` | Only if non-empty |
| `unsettledAt`, `snoozedUntil`, `snoozedAt`, `pinnedAt`, `autoSettleDisabledAt`, `pinOrderKey`, `opens`, `titleRegeneration`, `lastTitleRegeneration`, `limitRecovery` | Thread value `?? null` |
| `latestRunId`, `latestRunRequestedAt`, `latestRunStartedAt`, `latestRunCompletedAt` | From `latestRun`, else `null` |
| `latestRunStopRequested` | `latestRun` has a `run_interrupt_request` item not `cancelled` |
| `latestRunBackgroundWake` | `isBackgroundWakeRunForShell` (2294–2309): the run's user message has no `delegatedCompletion`, `notification.outcome === "updated"`, source kind in {`background_task`, `command`, `monitor`}, and no message with `createdBy: "user"` belongs to the run |
| `activeRunId` | `activeRun?.id ?? null` |
| `blockedOnThreadWait` | `deriveBlockedOnThreadWait({activeRun, turnItems})` (not read) |
| `activityRunStatus`, `activityRunStartedAt` | `activityRun.status`; `orchestrationV2RunWorkStartedAt(activityRun)` (not read) |
| `status` | `latestRun?.status ?? "idle"` |
| `lastError`, `lastErrorClass`, `lastErrorCode`, `usageLimitResetAt` | `threadErrorSummary(latestRootProviderFailure(latestRun, turnItems), session.lastError)`: failure from the newest failed `error` item on the run's root node, only if the run is `failed`; a session error that differs from the failure message hides the class, code and reset; `lastError = sessionError ?? failure.message ?? null` |
| `pendingRuntimeRequest` | 9.1 |
| `pendingGuestMessageCount` | `pendingGuestMessageCount(thread.guestShare)` |
| `latestVisibleMessage` | Always `null` ("Thread detail owns message bodies") |
| `latestUserMessageAt`, `latestUserAuthoredMessageAt` | 9.1 (`updatedAt` of the message) |
| `hasActionableProposedPlan` | Some plan with `kind: "proposed_plan"`, `status: "active"` |
| `pendingBackgroundTasks` | `derivePendingBackgroundWork({...})` (not read) |
| `runningSubagentCount` | Only if `> 0` or a pending task has `kind: "subagent"` |
| `providerInstanceHistory` | Distinct `providerInstanceId`s of provider threads with `appThreadId === thread.id` and `ownerNodeId === null`, by `createdAt` then id |
| `goal` | `goal` of the active provider thread, else `null` |
| `itemCount` | Number of local visible items |
| `visibleItemCount` | `projection.visibleTurnItems.length` |
| `updatedAt` | `thread.updatedAt` |

`shellFromState` (2465–2564) produces the same keys in the same order from a `ShellThreadState`, with two differences: `updatedAt` is `state.updatedAt` and `visibleItemCount` is passed in. `shellStatusFromStoredRunStatus` (2358–2376) maps a null status to `"idle"`, passes the ten known statuses through and maps anything else to `"failed"`.

### 9.3 `visibleItemCountForShell` (2418–2463)

The count is meant to equal `visibleTurnItems.length` from 6.4 (inferred from the matching structure; not tested):

- Not a run fork (or a side chat), or a cycle, or the source is not among the loaded states: `state.itemCount`.
- Otherwise: (the source's own inherited prefix, `visibleItemCountForShell(source) - source.itemCount`, when the source is itself a run fork) + `itemCountThroughRun(source, forkRunId, fork.createdAt, fork.inheritedRunIds)` + 1 (marker) + `state.itemCount`.
- `itemCountThroughRun` (2378–2402): 0 if the fork run is unknown. Otherwise `runlessItemCount` if `historyOrigin === "v1_import"`, plus the item counts of runs with ordinal ≤ the fork run's that are in `inheritedRunIds` (or, when that set is null, not rolled back before the fork's `createdAt`).

Whether the per-run counts in `ShellThreadState` apply the same visibility rules as 6.4 is decided by SQL outside this range (note 17).

---

## 10. Recovery and usage-limit queries (later)

Boot and scheduler reads. The replay harness does not restart the server mid-test; whether these run during a replay was not checked. Errors map to `ProjectionStoreSetupError`.

### 10.1 `getLimitRecoveryCandidates({now, autoResume, snooze})` (6015–6144)

Threads, ordered by `thread_id`, that are not deleted or archived, not `settledOverride: "settled"`, have no pending runtime request, and whose latest executed run is `failed` with a newest root-node failed error item (`ORDER BY updated_at DESC, ordinal DESC, turn_item_id DESC`) of class `usage_limit` and a `resetAt` later than the run's `completedAt` (or the thread's `updatedAt`). The prefilter only considers threads having any failed `usage_limit` error item (spelled as in migration 099 for its partial index). Then either:

- the thread's `limitRecovery` already names this run and this `resetAt`, `autoResume = 1`, the reset has passed `now`, and any snooze has ended; or
- it names something else, and `autoResume`, or `snooze` with a reset still in the future; and the thread is not a subagent of a settled, archived or deleted parent.

The session error is the newest bound session of the thread's provider instance. A row is kept only if `threadErrorSummary` still gives `usage_limit`. Output: `{id, status: "failed", lastErrorClass, usageLimitResetAt, latestRunId, latestRunCompletedAt, updatedAt, archivedAt, settledOverride, pendingRuntimeRequest: null, limitRecovery ?? null, snoozedUntil ?? null}`.

### 10.2 `getLimitRecoveryWakeAt(now)` (6146–6172)

Over undeleted threads with `$.limitRecovery.autoResume = 1`: the minimum future `$.limitRecovery.resetAt` and minimum future `$.snoozedUntil`, converted with `(julianday(x) - 2440587.5) * 86400000`; returns `Math.round(min)` or `null`.

### 10.3 `getRecoveryThreadIds(kind, projects?)` (6174–6382)

Final query: undeleted threads in the candidate set, optionally `project_id` included or excluded, and for `queued-runs` also not archived, `ORDER BY updated_at ASC, thread_id ASC`. Candidates per kind:

| Kind | Candidate threads |
|---|---|
| `queued-runs` | A `queued` run and no run in `preparing`/`starting`/`running`/`waiting` |
| `unread-steers` | A `user_message` item with status `pending` and `inputIntent` `steer` or `promoted_queued_to_steer`, whose run is `completed`/`interrupted`/`failed`/`cancelled` |
| `delegated-completions` | A run with an object at `$.delegatedCompletion.delivery` |
| `subagent-results` | Subagent children (`relationshipToParent = 'subagent'`, a parent, `forkedFrom.type = 'node'`) with an ended run whose `delegatedTaskId` names an `app_owned` task for this child with no `$.result`; or whose latest unheld run has ended and no `subagent_result` context transfer goes to the parent |
| `restart-continuations` | Threads with a session not `stopped`/`error` (through bindings, or by the session's own `thread_id` when it has no binding) that also have an `active` provider thread, pending background tasks, or a pending/running/waiting `command_execution`, `dynamic_tool` or `subagent` item; plus threads with a `starting` run that has `$.restartContinuationOfRunId` |
| `runtime` | Live runs; unheld queued runs; pending requests; one bound undeleted thread (lowest id) per session that is not stopped or errored, or errored with extension statuses; unbound live sessions' `thread_id`; threads, owner-node threads and `provider_native` subagent threads of provider threads that are active or have pending tasks; child threads of subagents with a live runless `root_turn` node; threads with a live `provider_native` subagent; threads with a live `command_execution`/`dynamic_tool`/`subagent` item outside rolled-back runs; threads with pending or running outbox rows |

The `runtime` comment notes "A detach drops the binding but keeps the session's status", which confirms difference 4 in section 5 is intended.

---

## 11. Literal constants

| Constant | Value | Where |
|---|---|---|
| `ORCHESTRATION_V2_PROJECTION_SCHEMA_VERSION` | `2` | 1088 |
| Fork marker id | `` `turn-item:fork:${forkThreadId}` `` | 1808 |
| Fork marker title | `"Forked from conversation"` | 1817 |
| Fork marker ordinal and status | `0`, `"completed"` | 1815–1816 |
| `HANDOFF_HISTORY_ITEM_TYPES` | `user_message`, `assistant_message`, `command_execution`, `error`, `run_interrupt_result`, `file_change`, `proposed_plan`; also as the SQL list `HANDOFF_HISTORY_ITEM_TYPES_LIST` | 346–356 |
| `PROMPT_NARROWING_BLOCKING_FILTERS` | `runIds`, `runForMessageId`, `scheduledRunMessageId`, `runStatuses`, `latestRunLimit`, `turnItemRunId`, `turnItemRunIds`, `turnItemNodeIds`, `turnItemRequestIds`, `turnItemStatuses`, `firstUserMessageItemForMessageId` | 453–465 |
| `BACKGROUND_WAKE_SOURCE_KINDS` | `background_task`, `command`, `monitor` | 2292 |
| `TIMELINE_INDEX_CACHE_LIMIT` | `8` | 2774 |
| `TURN_FOLD_LONG_TEXT_SENTINEL` | `"x".repeat(400)` | 2708 |
| `CONVERSATION_INDEX_EXCLUDED_TYPES` | SQL list of `DEFERRED_WORK_ITEM_TYPES`: `command_execution`, `reasoning`, `file_change`, `file_search`, `web_search`, `dynamic_tool` (`threadHistoryPaging.ts:255–262`); the exact spelling must match migration 082's partial index | 2595–2597 |
| `LIVE_NODES_INDEX` | `INDEXED BY orchestration_v2_projection_nodes_live_idx`; the query's status list must equal migration 060's | 2599–2602 |
| Paging constants used in range | `THREAD_HISTORY_MAX_RAW_TURNS = 150`, `THREAD_HISTORY_PAGE_POLICY = {maxUserTurns: 10, maxItems: 75, maxTurnItems: 500, maxEncodedBytes: 1_048_576, trimUnmatchedTurn: true}`, `THREAD_HISTORY_TURN_SNAPSHOT_ROW_LIMIT = 502`, `THREAD_HISTORY_INLINE_WORK_ITEM_LIMIT = 150` | `threadHistoryPaging.ts:26–65` |
| `JAVASCRIPT_TRIM_WHITESPACE` | `" \t\n\r\v\f   –     　﻿"` | `deferredCommandMessage.ts:2–3` |
| `DELEGATED_TASK_MESSAGE_CONDITION` | `role = 'user' AND json_valid(payload_json) AND ($.notification.source.kind = 'monitor' OR $.delegatedCompletion IS NOT NULL)` | `delegatedTaskMessage.ts:6–9` |
| Restart continuation effect id prefix | `effect:restart-continuation:` | 4501–4506 |
| Scheduled task message prefix | `scheduled-task-message:` | 4976 |
| Julian day of the Unix epoch | `2440587.5`, × `86400000` for ms | 6155–6157 |
| Missing anchor ordinal | `9223372036854775807` | 3797, 3894, 3999 |

No item positions are computed from the turn number in this range. Turn item `ordinal`s are stored as given by the event (`turnItemPositions.normalize` in `EventSink`, note 01, decides them). `visibleTurnItems[].position` is the array index, offset by `inheritedRowCount` only in window reads.

SQL fragments shared across the file (2594–2730): `settledSubagent`, `unsettledSubagentRowids`, `todoListOfSettledRun` (a todo list of a run that is not live does not count as live work), `providerThreadHasPendingBackgroundTasks`, `nodesOwningProviderThreads`, `keepRecordedRunField`, `keepRecordedRunOutput`, `assistantHasAttachmentsSql`, `isWorkflowSubagentSql`, `readLatestStartedRunId` (highest-ordinal run not rolled back with a `startedAt`), `boundAssistantFoldTextSql`.

Many queries carry `INDEXED BY` hints, unary `+` on columns, and exact predicate spellings that must match partial or expression indexes from specific migrations (060, 082, 083, 094, 098, 099). They change performance, not results, with one exception: `INDEXED BY` fails the query if the index does not exist. A Rust port that keeps the hints needs the same index names.

---

## 12. Caches, transactions and timing

- **Timeline index cache** (2773–2778): `timelineIndexes: Map<key, {sequence, index}>`, at most 8 entries, least recently used first. `apply` evicts every entry whose `threadIds` (the thread and each fork source it read) include `event.threadId`. Filled and read after line 6383.
- **Provider batch state** (1061–1070): `ProviderBatchProjectionState` is a `Context.Reference`, `undefined` by default. Inside `EventSink`'s provider batch it holds `nodeReads: Map<NodeId, string | undefined>` (every `node.updated` stores its encoded payload, read by a node lookup after 6383) and `threadTouches: Map<ThreadId, string>` (deferred `updated_at` bumps). Comment: "The provider batch owns the writer, so no other write can change these rows before it commits."
- **Transactions**: `getThreadProjection` and `getThreadRecords` wrap the whole multi-query read in `sql.withTransaction`, so a projection and its fork sources come from one snapshot. Public reads are wrapped `NodeSqliteClient.readOnly` (12205–12210, the read-only connection). `apply` runs inside the caller's write transaction.
- **Timing**: nothing in this range reads the clock except through the `now` parameter of the recovery queries. `occurredAt` and payload timestamps come from events. The only implicit nondeterminism is the element order of `fork_run_ids_json` (`json_group_array` without `ORDER BY`), which no reader depends on.

---

## 13. Checks made against the verifier

A script over all 158 files in `verifier/expected/` (all `result.projections`) confirmed:

- `projection.updatedAt === thread.updatedAt` in every projection;
- runs sorted by `ordinal`; turn items by `(ordinal, id)`; attempts by `(runId string, attemptOrdinal)`; nodes by `(startedAt ?? "", id)`; provider sessions by `(updatedAt, id)`; provider threads by `(firstRunOrdinal ?? 0, id)`; provider turns by `(providerThreadId, ordinal)`; plans by `id`;
- messages sorted by (first user/assistant item ordinal, `createdAt`, `id`), with the check using code-point order for the id tie-break; whether any pair actually tied that far was not checked;
- `kiro/kiro_fork_from_turn` has the only fork projection: 3 inherited rows, 1 synthetic marker at position 3 with exactly the literal fields of 6.4 (`completedAt` = `updatedAt` = the fork's `createdAt`, `1970-01-01T00:00:00.003Z`), then 3 local rows, positions 0 to 6.

Not checked against the verifier: shell fields (the state derivation is in note 17), checkpoints, scopes, handoffs and transfers ordering (few or no rows in the recordings).

---

## 14. Corrections to earlier notes

- **Note 01 says the shell's SQL is at "~2037–2570".** Lines 2037–2564 are the in-memory `threadShellFromProjection` and the `shellFromState` assembly. The SQL row selection is after 10396.
- **Note 01 says `applyToProjection` "most bump `thread.updatedAt`/`updatedAt` to `occurredAt`".** For the 18 payload-replacing thread events, `thread.updatedAt` is the payload's own value; only `projection.updatedAt` becomes `occurredAt`. `thread.pull-request-link-updated` also bumps nothing.
- **Note 01 says the in-memory fold and SQL `apply` "must stay identical".** They do not; section 5 lists 13 differences. The wire projection uses only the SQL side.
- **Note 01 lists `provider-session.detached` as removing the session.** That is the in-memory fold. The SQL fold deletes only the binding and keeps the session row.
- **Note 10 does not mention `orchestration_v2_projection_provider_session_bindings`** as the source of a thread's sessions, or that `pending_settle_scripts` is written by `apply` on `thread.settled`.

---

## 15. Exactly what was read

- **Read in full, line by line:** `apps/server/src/orchestration-v2/ProjectionStore.ts` 1–6383. This is the assigned 1–6200 plus the end of `getRecoveryThreadIds` (6200–6382).
- **Also read, outside the range:** ProjectionStore.ts 6802–6811 (`getThreadProjection`), 8352–8372 (`getForkSourceRunIds`), 8374–8389 (`getThreadRecords`), 12205–12240 (`readOnReader` and part of the service object); `packages/shared/src/orchestrationV2Timeline.ts` 1–129; `packages/shared/src/orchestrationV2ThreadError.ts` 14–60 and 95–153; `packages/contracts/src/orchestrationV2.ts` 668–693; `packages/source-control-core/src/shared/threadPullRequests.ts` 436–452; `apps/server/src/orchestration-v2/threadHistoryPaging.ts` 26–65, 255–262, 1025–1041; `deferredCommandMessage.ts` 1–12; `delegatedTaskMessage.ts` 6–9; `packages/shared/src/turnFoldReplies.ts` 43; `EventSink.ts` 1140–1175; Orchestrator.ts 2155–2175, 14640–14670 and 18990–19010; `testkit/OrchestratorScenario.ts` (grep for its projection and shell calls); `docs/upstream/schema-head-133.sql` table and trigger names.
- **Not read:** `threadHistoryPaging.ts` functions (`planDeferredWorkGroups`, cursor encoding and the page selectors); `modelSwitch.ts`; `derivePendingBackgroundWork`, `deriveRunningSubagentCount`, `deriveBlockedOnThreadWait`; `orchestrationV2RunWorkStartedAt`; `idleCompactionOf`; `isQueuedProviderThreadPlaceholder`; `pendingGuestMessageCount`; `threadPullRequestsOf`; `readableSearchText`; `MCP_APP_OUTPUT_KEY`; the trigger bodies; the schemas in `packages/contracts`. They are described only from how they are called. The client-side fold in `packages/client-runtime` was not read.
