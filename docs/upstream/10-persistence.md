# Persistence: SQLite schema, encoding, migrations, retention, on-disk layout

- Source: pingdotgg/t3code at commit 5c94125ba (branch maria/redesign/6-workspace-panes), read 2026-12-07; schema confirmed against a live database at migration head 133
- Scope:
  - `apps/server/src/persistence/`: `Sqlite.ts`, `Migrations.ts`, `databaseMigrationHead.ts`, `DatabaseMigrationProgress.ts`, `initializeV2Database.ts`, `reconcileV2PreviewMigration.ts`, `OrchestrationEventStore.ts`, `OrchestrationCommandReceipts.ts`, `DatabaseStorage.ts`, `DatabaseMaintenance.ts`, and `Migrations/` 001–133 (in full except 025–054 and 110, which were skimmed)
  - `apps/server/src/orchestration-v2/`: `ProjectionMaintenance.ts`, `EventStore.ts`, `CommandReceiptStore.ts`, `messageSearchIndex.ts` and `TurnItemPositionStore.ts` in full. Partial reads:
    - `EventSink.ts` lines 290–700 and 780–1240
    - `EffectOutbox.ts` lines 140–480 and 640–873
    - `ProjectionStore.ts`: the interface, lines ~1520–1640, ~2780–2940 and ~3400–3570
    - `ShellStream.ts` lines 47–95
    - `ThreadSearch.ts` and `threadHistoryPaging.ts`: constants only
  - `packages/shared/src/nodeSqliteClient.ts` and `packages/shared/src/databaseMigrationLog.ts`
  - `apps/server/src/config.ts`, `attachmentPaths.ts`, `attachmentStore.ts`, `serverOwnership.ts` lines 172–310, `cloud/servicePreflight.ts` (preflight section), and `ws.ts` around lines 1452, 1498, 1544, 1604 and 1915–1935
  - `docs/internals/00_glossary.md`, `docs/internals/01_architecture.md`
- Pass: first pass (most of ProjectionStore.ts query code was not read)

Paths in this note are relative to the upstream repo root. Anything not confirmed by reading code is marked **(inferred)**. "Live DB" means a real user's `~/.t3/userdata/statev2.sqlite`, opened read-only with `sqlite3 -readonly`. Only schema, pragmas, row counts and `dbstat` sizes were read from it, never row contents.

The full DDL of the live DB is in [`schema-head-133.sql`](./schema-head-133.sql), next to this note. It has 72 tables, 146 indexes, 13 triggers and 1 FTS5 virtual table. It contains only `CREATE` statements; the only DML in it is inside trigger bodies.

---

## 1. Summary

- **The live store is one SQLite file, `~/.t3/userdata/statev2.sqlite`.** The live DB is at migration head 133 (`StripStoredToolOutputImageBytes`), the same as the pinned commit.
  - The file is about 6.2 GB with a 129 MB WAL. About 1.5 GB of it is free pages.
  - `auto_vacuum` is 0 (NONE), so this DB has never been compacted by `t3 doctor`.
  - Most of the space is projection data, not the event log: `orchestration_v2_projection_turn_items` alone is 2.15 GB.
- **There is one event log, `orchestration_events`, shared by project events and V2 thread events.** V2 thread rows have `application_event_version = 2`.
  - The tables `orchestration_v2_events` and `orchestration_v2_command_receipts` exist but are dead (0 rows live). Migration 055 copied their data into the shared tables.
- **Each command commits in one `BEGIN IMMEDIATE` transaction.** That transaction writes the receipt placeholder, appends events, normalizes them, applies projections, writes the projection checkpoint, enqueues outbox effects and finalizes the receipt.
  - Events are published to PubSub only after commit, under a publish-lane semaphore.
  - All writes go through one writer connection. Up to 4 read-only connections serve reads.
- **The event log keeps a bounded replay window of about one day**, using a two-step "prune mark" scheme. A client cursor older than `prunedThroughSequence` gets a snapshot instead of a replay. Some rows are never pruned:
  - V1 events
  - `thread.created`
  - `run.updated` with status running
  - each stream's newest row
  - prompt-anchor rows that kept rows point to
- **Rust can open an existing DB at head 133, under conditions.**
  - The SQLite build needs FTS5 with the trigram tokenizer, `remove_diacritics` and `contentless_delete`, plus JSON1. It must be SQLite ≥ 3.43, or ≥ 3.51 to also run the checkpoint worker.
  - The port must reproduce rowid semantics, the exact ISO timestamp format, the Effect-Schema JSON payload shapes, the triggers, and the exact predicates of the expression and partial indexes.
  - Running migrations 1–132 from Rust is optional if the Rust server only accepts DBs that are already at 133.

---

## 2. Schema

### 2.1 Core tables (verbatim from the live DB)

```sql
CREATE TABLE IF NOT EXISTS "effect_sql_migrations" (
  migration_id integer PRIMARY KEY NOT NULL,
  created_at datetime NOT NULL DEFAULT current_timestamp,
  name VARCHAR(255) NOT NULL
);

CREATE TABLE orchestration_events (
  sequence INTEGER PRIMARY KEY AUTOINCREMENT,
  event_id TEXT NOT NULL UNIQUE,
  aggregate_kind TEXT NOT NULL,          -- 'project' | 'thread'
  stream_id TEXT NOT NULL,
  stream_version INTEGER NOT NULL,
  event_type TEXT NOT NULL,
  occurred_at TEXT NOT NULL,
  command_id TEXT,
  causation_event_id TEXT,
  correlation_id TEXT,
  actor_kind TEXT NOT NULL,
  payload_json TEXT NOT NULL,
  metadata_json TEXT NOT NULL
, application_event_version INTEGER NOT NULL DEFAULT 1);

CREATE UNIQUE INDEX idx_orch_events_stream_version ON orchestration_events(aggregate_kind, stream_id, stream_version);
CREATE INDEX idx_orch_events_stream_sequence ON orchestration_events(aggregate_kind, stream_id, sequence);
CREATE INDEX idx_orch_events_command_id ON orchestration_events(command_id);
CREATE INDEX idx_orchestration_events_application_sequence ON orchestration_events(application_event_version, sequence);
CREATE INDEX idx_orchestration_events_application_high_water ON orchestration_events(sequence)
  WHERE aggregate_kind = 'project' OR (application_event_version = 2 AND aggregate_kind = 'thread');
CREATE INDEX idx_orchestration_events_agent_stream_sequence ON orchestration_events(stream_id, sequence)
  WHERE application_event_version = 2 AND aggregate_kind = 'thread';
CREATE INDEX orchestration_events_v2_created_threads_idx ON orchestration_events(stream_id)
  WHERE application_event_version = 2 AND aggregate_kind = 'thread' AND event_type = 'thread.created';
-- the correlation_id index was dropped in migration 078

CREATE TABLE orchestration_command_receipts (
  command_id TEXT PRIMARY KEY,
  aggregate_kind TEXT NOT NULL,
  aggregate_id TEXT NOT NULL,
  accepted_at TEXT NOT NULL,
  result_sequence INTEGER NOT NULL,
  status TEXT NOT NULL,                  -- 'accepted' | 'rejected'
  error TEXT
, command_type TEXT NOT NULL DEFAULT 'legacy');
CREATE INDEX idx_orch_command_receipts_aggregate ON orchestration_command_receipts(aggregate_kind, aggregate_id);
-- the result_sequence index was dropped in migration 132

CREATE TABLE IF NOT EXISTS "orchestration_v2_effect_outbox" (
  effect_id TEXT PRIMARY KEY,
  command_id TEXT NOT NULL,
  thread_id TEXT NOT NULL,
  effect_type TEXT NOT NULL,
  payload_json TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('pending','running','succeeded','failed','cancelled')),
  attempt_count INTEGER NOT NULL DEFAULT 0,
  available_at TEXT NOT NULL,
  lease_owner TEXT,
  lease_expires_at TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  completed_at TEXT,
  last_error TEXT
);
CREATE INDEX orchestration_v2_effect_outbox_claim_idx ON orchestration_v2_effect_outbox(status, available_at, lease_expires_at, created_at);
CREATE INDEX orchestration_v2_effect_outbox_command_idx ON orchestration_v2_effect_outbox(command_id, effect_id);
CREATE INDEX orchestration_v2_effect_outbox_thread_status_idx ON orchestration_v2_effect_outbox(thread_id, status, effect_type);

CREATE TABLE orchestration_v2_turn_item_positions (
  thread_id TEXT NOT NULL, turn_item_id TEXT NOT NULL, ordinal INTEGER NOT NULL,
  PRIMARY KEY (thread_id, turn_item_id), UNIQUE (thread_id, ordinal));

CREATE TABLE orchestration_v2_projection_metadata (
  projection_name TEXT PRIMARY KEY, schema_version INTEGER NOT NULL,
  last_sequence INTEGER NOT NULL, updated_at TEXT NOT NULL);

CREATE TABLE orchestration_v2_legacy_imports (
  thread_id TEXT PRIMARY KEY, source_updated_at TEXT NOT NULL, shell_imported_at TEXT NOT NULL,
  transcript_imported_at TEXT, imported_message_count INTEGER NOT NULL DEFAULT 0, last_error TEXT);
```

The live `orchestration_v2_projection_metadata` has four rows: `thread-projections`, `event-log-prune-mark`, `event-log-pruned-through` and `legacy-receipts-through`. All have `schema_version` 2.

### 2.2 V2 projection tables

Each table has typed index columns plus `payload_json TEXT NOT NULL`. See the SQL file for exact columns.

- `orchestration_v2_projection_threads`, with `provider_instance_id` and `fork_run_ids_json`.
- `..._runs`, with `UNIQUE(thread_id, ordinal)`.
- `..._run_attempts`, `..._nodes`.
- `..._provider_sessions`, `..._provider_threads`, `..._provider_turns`, each with driver and `provider_instance_id` columns.
- `..._runtime_requests`.
- `..._messages`, with `search_text`.
- `..._plans`.
- `..._turn_items`, with `inline_work_output`.
- `..._checkpoint_scopes`, `..._checkpoints`, `..._context_handoffs`, `..._context_transfers`.
- `..._subagents`, with `driver`, `provider_instance_id` and `completion_delivery_state`.
- `..._provider_session_bindings`, with `PK(provider_session_id, thread_id)`.
- `orchestration_v2_thread_launch_workflows`.
- `turn_item_counts` and `thread_item_counts` are `WITHOUT ROWID` and maintained **only by triggers**:
  - `turn_item_counts`: insert, update and delete triggers.
  - `thread_item_counts`: `count_insert`, `count_update`, `count_delete`, `run_insert` and `run_delete`.

Many indexes on these tables are partial, or are expression indexes over `json_extract(payload_json, ...)`. One example is `... ON orchestration_v2_projection_turn_items(thread_id, run_id) WHERE type = 'run_interrupt_request'`. See the SQL file for the rest.

### 2.3 Message search (FTS5)

```sql
CREATE VIRTUAL TABLE orchestration_v2_message_search USING fts5(
  text, content = '', contentless_delete = 1, tokenize = 'trigram remove_diacritics 1');
```

- The shadow tables are `_data`, `_idx`, `_docsize` and `_config`.
- FTS rowid = `orchestration_v2_projection_messages.rowid`.
- Five triggers keep it in sync: `..._insert`, `..._update` and `..._delete` on messages, and `..._thread_exclude` and `..._thread_include` on threads.

The insert trigger indexes a message only if all of these hold:

- `streaming = 0` and `json_valid(payload_json)`.
- The role is `assistant`, or the role is `user` with `COALESCE($.createdBy,'user') = 'user'`.
- The thread is not excluded. A thread is excluded when any of these is true:
  - `deleted_at` or `archived_at` is set
  - `$.lineage.relationshipToParent IS 'subagent'`
  - `$.lineage.sideChat IS 1`
  - `$.lineage.workflowStep IS 1`
  - `json_type($.delegatedFrom) IS 'object'`
  - `$.handoff.state IS 'departed'`
- The text, after stripping an `Ultrathink:` prefix (case-insensitive), is not the attachment-only placeholder prompt.

The indexed text is `COALESCE(search_text, $.text)`, with curly quotes `’` and `‘` replaced by `'`.

### 2.4 Legacy V1 tables still present

- `projection_projects` is **still the live project projection**, read and written through `ProjectStore`. Live: 21 rows.
- `provider_session_runtime` is still used by the agent session importer and scanner and by `serverSettings`. Live: 169 rows.
- `projection_threads`, `projection_thread_messages`, `projection_thread_sessions` and `projection_thread_pull_requests` are present but empty in the live DB.

### 2.5 Other application tables

- **Auth:**
  - `auth_pairing_links`: credential is `UNIQUE`, scopes are stored as JSON text. Other columns: `proof_key_thumbprint`, `requires_connect_approval`, `requested_client_json`, `connect_denied`.
  - `auth_sessions`: `session_id`, scopes as JSON, `client_*` fields, `proof_key_thumbprint`.
  - `auth_connect_devices`.
- **Scheduled tasks:** `scheduled_tasks` with partial index `idx_scheduled_tasks_due ... WHERE enabled = 1 AND next_run_at IS NOT NULL`, plus webhook deliveries, relay deliveries, replay keys and pending tables. The last two use FK `ON DELETE CASCADE`.
- **Other:**
  - `mcp_app_model_context`
  - `pull_request_files_viewed` and `pull_request_review_guides`, both `WITHOUT ROWID`
  - `peer_environment_links`
  - issue tracker bindings and accounts
  - `task_folders`, `agent_feedback`, `layout_command_approvals`, `pending_settle_scripts`
- **Workflows:** `workflow_runs`, `steps`, `waits`, `mail`, `marks`, `signals`, `triggers`, `hooks`, `store`, `run_references`, `pool_places` (AUTOINCREMENT), `opened_run_receipts`, `run_result_previews` (FK CASCADE).
  - The Effect cluster workflow engine also creates its own journal tables lazily. Their names are **(inferred)** to be `cluster_*`, and the engine reads them with SafeIntegers (BigInt).
  - No `cluster_*` tables exist in the live DB; workflows were never enabled there.
- **SQLite internals:** `sqlite_stat1` and `sqlite_sequence`.

### 2.6 Live DB sizes and counts

The pragmas and the `sqlite3` version were read from the live DB and the local CLI:

- `page_size` 4096, `page_count` 1,520,728, `freelist_count` 394,634 (about 1.5 GB reclaimable).
- `journal_mode` WAL, `auto_vacuum` 0.
- The local `sqlite3` CLI is 3.50.6.

Largest objects, from `dbstat`:

| Object | Size |
|---|---|
| `orchestration_v2_projection_turn_items` | 2154 MB |
| `orchestration_v2_projection_nodes` | 732 MB |
| `orchestration_events` | 232 MB |
| `orchestration_v2_projection_messages` | 114 MB |
| each turn-item index | 40–78 MB |
| `orchestration_v2_turn_item_positions` plus its autoindexes | ~180 MB |
| FTS data | 46 MB |

Row counts:

| Table | Rows |
|---|---|
| `orchestration_events` | 69,457 (all `application_event_version=2`; sequence range 2..1,693,655; `sqlite_sequence` 1,693,673) |
| `orchestration_v2_events` | 0 |
| `orchestration_command_receipts` | 51,713 |
| `orchestration_v2_command_receipts` | 0 |
| `orchestration_v2_effect_outbox` | 2,437 succeeded, 1 failed |
| projection threads / turn_items / messages / nodes / runs | 3,345 / 330,436 / 56,040 / 242,574 / 9,319 |
| turn_items `payload_json` size | average ≈ 5,010 bytes, max 1,776,360 bytes |
| `orchestration_v2_legacy_imports` | 0 |
| `effect_sql_migrations` | 133 |

Other files in the live `userdata/`:

- `state.sqlite` (V1): 286 KB.
- `server-owner.sqlite`: 0 bytes, plus a `-journal` file.
- `attachments/`: 488 files, 209 MB.

---

## 3. Encoding

- **JSON payloads.** `payload_json` and `metadata_json` are Effect Schema `fromJsonString(...)` encodings of the domain schemas. Projections encode with `fromJsonString(...JsonSchema)`, and their index columns are taken from the encoded payload.
  - A Rust serializer must produce the same shapes. Exact byte equality is probably unnecessary, except where an expression index or trigger reads `json_extract` paths **(inferred)**.
- **Timestamps.** `DateTimeUtcFromString`: ISO-8601 UTC with milliseconds and `Z` (`2026-01-01T00:00:00.000Z`). Outbox claiming compares `available_at` and `lease_expires_at` **as strings**.
- **Integers.** The driver reads with `setReadBigInts(false)`, so values are JS numbers and must stay below 2^53.
  - Results with no columns (`changes`, `last_insert_rowid`) are read as BigInt and converted. A `last_insert_rowid` above 2^53 throws.
- **Columns computed in JS at write time.** Rust must recompute these identically.
  - `messages.search_text` = `readableSearchText(text)` when that differs from `text`, otherwise NULL.
  - `turn_items.inline_work_output` is set by a regex over the payload. It matches an `htmlRender` key, an MCP-app key, `"viewedImagePath"`, `sentMessage`, or `toolName` equal to `delegate_task` or `send_to_user`.
  - `threads.fork_run_ids_json` is filled when a fork is created.
- **Turn-item ordinals** (`TurnItemPositionStore.ts`). `ordinal = runOrdinal * 1_000_000 + n`. Items with no run use 0–999,999. A `run_start` placement takes the run's first unused slot.
- **Event row fields** (`OrchestrationEventStore.ts`):
  - `stream_version` is computed as `MAX(stream_version)+1` inside the INSERT.
  - `actor_kind` is `'server'`, or `'provider'` when `rawEventId` is set.
  - `command_id` and `correlation_id` both hold the command id.
  - `metadata_json` carries `runId`, `nodeId`, `driver`, `providerInstanceId` and `rawEventId`.
- **Prompt dedupe.** For `subagent.updated` and `turn-item.updated`, a prompt that repeats an earlier row's prompt is stored as `prompt: ""` plus `promptSequence: <anchor sequence>`.
  - On read, SQL `json_set` restores the prompt from the anchor row.
  - An in-memory hint map of up to 4,096 entries speeds up dedupe.
- **Event reads** page 500 rows at a time and use forced `INDEXED BY` hints.
- **Synthetic event ids** written by migrations and imports: `migration:39:project:<id>:baseline` (from 055) and the prefix `migration:v1` (V1 import).
- **Projection schema version.** `ORCHESTRATION_V2_PROJECTION_SCHEMA_VERSION = 2`.
- **Upserts.** Projection writes use `INSERT ... ON CONFLICT DO UPDATE`, which keeps rowids. Do not use `INSERT OR REPLACE`.

---

## 4. Migrations

### 4.1 Runner (`apps/server/src/persistence/Migrations.ts`)

- Effect `Migrator`, ledger table `effect_sql_migrations`. There are 133 entries, and `FIRST_V2_MIGRATION_ID = 55`.
- **`hasPendingMigrations`** is true when `MAX(migration_id) < 133`, or when an `OrchestrationV2` row is recorded at id 53 or 54.
- **`runMigrations`**, in order:
  1. Log `DATABASE_MIGRATIONS_STARTED_MESSAGE` (from `packages/shared/src/databaseMigrationLog.ts`).
  2. If anything is pending, run `reconcileV2PreviewMigration`.
  3. Run `assertV2MigrationsCanRun`. The Migrator skips every id up to the highest recorded one regardless of name **(inferred** from Effect internals; the guard exists for this reason). So if an id ≥ 55 is recorded under a name that differs from this build's, it fails with a BadState error.
  4. Run each pending migration **in its own transaction**, so a restart resumes after the last migration that finished. Progress is kept in a `Ref {current,total}` (`DatabaseMigrationProgress.ts`) and logged as "Upgrading database (i of n)". **The desktop app parses these log lines.**
  5. Warn if the recorded history diverges from this build's list.
- **Newer databases.** A DB with ids above the build's head still starts. However, `apps/server/src/cloud/servicePreflight.ts` blocks recorded ids above `BUILD_MIGRATION_HEAD`.
- **Wire field.** `databaseMigrationHead.ts` provides the head that is sent on the wire as `ExecutionEnvironmentDescriptor.databaseMigration`.
- **Ownership.** `Sqlite.ts` `layerCliConfig` runs migrations only while holding the server-ownership lock; otherwise it fails with `ServerOwnsDatabaseError`. `layerConfig` calls `initializeV2Database(dbPath)` first.

### 4.2 Classification

| Kind | Migrations |
|---|---|
| TypeScript data transforms (read and rewrite JSON) | 016, 024, 026, 044, 046, 055, 064, 066, 081, 085, 102, 130, 133 |
| …of which rewrite stored **event payloads** | 011, 016, 064, 066, 133 (133 strips image bytes from stored tool output) |
| Everything else | DDL or index changes |

- **055 `OrchestrationV2`** consists of the sub-migrations Foundation, ApplicationEventSource, EffectCancellation, LegacyV1ImportState, ShellIndexes, RecoveryIndexes, ScheduledTasks, Subagents, ProviderSessionBindings, ThreadLaunchWorkflows and ApplicationEventSequenceIndexes. The last seven were only skimmed.
  - It copies V2 events into `orchestration_events`, writes project baseline events (ids `migration:39:project:<id>:baseline`), and copies receipts.
- **069** creates the FTS table. If that fails with SQLITE_ERROR (errcode 1), it logs and skips, and search falls back to a scan.
- **078** drops the events correlation index. **132** drops the receipts sequence index.

### 4.3 `reconcileV2PreviewMigration.ts`

Preview builds recorded `OrchestrationV2` at id 53 or 54. In **one transaction**, this:

1. renumbers that row to 55;
2. moves `RemoveRedundantProjectionIndexes` from 55 to 56;
3. runs and records migrations 53 and 54 if they are missing.

### 4.4 `initializeV2Database.ts`

This runs when `statev2.sqlite` is missing and V1 `state.sqlite` exists:

1. A worker runs `PRAGMA auto_vacuum=INCREMENTAL; VACUUM INTO` a temp file inside a `.v2-import-<pid>-XXXXXX` directory.
2. It hard-links the temp file to `statev2.sqlite`. The link never overwrites an existing file.
3. It removes abandoned temp copies.

The V1 tables carried over this way are imported lazily, thread by thread, by `LegacyV1ThreadImporter`. Progress is tracked in `orchestration_v2_legacy_imports`, and the imported events use the id prefix `migration:v1`.

---

## 5. Event log and retention

### 5.1 Appending events (`EventSink.ts`, `OrchestrationEventStore.ts`)

- **`commitThenPublishNow`** runs `sql.withTransaction(tx)`. It takes the `publishLane` semaphore **inside** the transaction and publishes after commit. The whole step is uninterruptible.
- **What the transaction does**, in order:
  1. `insertIfAbsent` the receipt with `resultSequence 0`.
  2. Append the events.
  3. Normalize them, including turn-item ordinal allocation.
  4. Apply projections serially.
  5. Write `last_sequence` to metadata `thread-projections`.
  6. Enqueue outbox rows with `ON CONFLICT DO NOTHING`.
  7. Upsert the receipt with the final sequence.
- **Duplicate command id.** The existing receipt and its events are returned via `readByCommandId`.
- **Provider batch coordinator.** Many writes share one transaction, each in its own savepoint. It retries a LockTimeout twice, and only before the body starts.
- **Conditional writes:** `writeIfRunCurrent`, `writeIfProviderThreadOwner`, `writeIfStoredPayloadMatches`.
- **`publishCommitted`** records the change in ShellChangeLog, then publishes to PubSub.
- **`prunedThroughSequence`** is read from metadata row `event-log-pruned-through`.

### 5.2 Pruning (`orchestration-v2/ProjectionMaintenance.ts`, `pruneEventStore`)

- **Schedule.** Every 6 h. The first run is between 1 minute and 6 h after start, timed from the `compacted-at-v2` file. It runs at a 10% duty cycle.
- **History kept.** `RETAINED_EVENT_HISTORY = 1 day`.
- **Mark scheme.**
  1. When the `event-log-prune-mark` row is at least 1 day old, the pass prunes through `min(mark.last_sequence, projected sequence)`, never below the current pruned-through value.
  2. It **publishes the new `event-log-pruned-through` boundary first**, then deletes.
  3. It then rewrites the mark to the current head.
- **Rows never pruned:**
  - `application_event_version = 1` rows
  - `thread.created`
  - `run.updated` with status `running` (needed by Codex usage history)
  - each stream's newest row, which keeps `stream_version` and high-water correct
  - prompt anchors that kept rows reference
- **Deletes** go in pages of 50, one transaction per page.
- **Deleted threads.** The same pass purges them:
  - the thread becomes a tombstone titled "Deleted thread";
  - content tables are deleted in batches of 50;
  - events are trimmed and the outbox is scrubbed.
- **Imported V1 data.** The pass prunes imported legacy V1 events and receipts (tracked by `legacy-receipts-through`).
- **Receipts** are otherwise kept forever, for idempotency. A receipt's `result_sequence` may point to an event that has been pruned.
- **Outbox** (`EffectOutbox.pruneSettled`). Runs hourly and deletes `succeeded` or `cancelled` rows older than 7 days, 500 per batch. `failed` rows are kept.
- **AUTOINCREMENT** keeps `sequence` monotonic across deletes. The live DB has 69k rows spanning 1.69M sequence numbers.

### 5.3 Resume and replay

- **`planShellResume`** (`orchestration-v2/ShellStream.ts:60–95`). `SHELL_RESUME_MAX_GAP = 1_000` (line 47) and `SHELL_REPLAY_PAYLOAD_BUDGET_BYTES = 8 MiB` (line 49).
  - A cursor equal to the head replays nothing, even if pruning has passed the head.
  - A negative gap gets a snapshot.
  - A gap of at most 1,000 is replayed if the cursor is at or above `prunedThroughSequence` and the replay's raw payload is at most 8 MiB.
  - Otherwise `shellChangesAfter(afterSequence)` returns one current row per changed project or thread.
- **Thread replay** (`ws.ts` ~1544).
  - If `afterSequence > highWater`, or `afterSequence < highWater && afterSequence < prunedThrough`, the client gets a snapshot, then the live stream.
- **Shell replay** (`ws.ts` ~1915–1935). It reads with `skipUnknownEventTypes: true`, then checks `prunedThroughSequence` again: a prune that runs during the read publishes its boundary first, so the second check catches deleted rows.
- **Strict decoding.** `skipUnknownEventTypes` is used only for client replay (`ws.ts` ~1452 and ~1924). Every other read decodes strictly.

---

## 6. Transactions and concurrency

### 6.1 Driver (`packages/shared/src/nodeSqliteClient.ts`)

- Built on `node:sqlite` `DatabaseSync`. Requires Node ≥ 22.16, 23.11 or 24.
- **Writer:** one worker thread with one connection, a 200-entry LRU statement cache, and `Semaphore(1)`.
- **Readers:** a pool of 4 read-only worker connections, used only inside `NodeSqliteClient.readOnly`.
  - A reader refuses a non-WAL DB (`ERR_SQLITE_NOT_WAL`), and the read falls back to the writer.
  - Reader startup times out after 10 s, with retry backoff from 1 s to 1 min.
- **Results** stream from workers in batches of 16,384 rows or 8 MB.
- **Statement cache.** A statement whose bindings exceed 64 KB is not cached, because SQLite retains the bindings. A statement that errors is evicted.
- **Transactions** use `BEGIN IMMEDIATE`; read-only transactions use `BEGIN`. Savepoints are named `SAVEPOINT effect_sql_N` and are created at the next statement, not immediately.
- **Checkpoint worker.** A separate connection runs `wal_checkpoint(PASSIVE)` at 1,000 frames or after 100 ms idle.
  - It counts frames with `wal_checkpoint(NOOP)`, which needs SQLite ≥ 3.51. On older SQLite there is no worker, and only the writer's autocheckpoint runs.
  - While the worker runs, the writer's `wal_autocheckpoint` is 10,000.
- **Close.** Closing the writer checkpoints and removes the WAL.

### 6.2 Connection pragmas (`apps/server/src/persistence/Sqlite.ts`), in order

```
PRAGMA busy_timeout = 5000
PRAGMA foreign_keys = ON
PRAGMA auto_vacuum = INCREMENTAL      -- only when the DB has no tables yet
PRAGMA journal_mode = WAL
PRAGMA synchronous = NORMAL
PRAGMA checkpoint_fullfsync = ON
PRAGMA temp_store = MEMORY
PRAGMA journal_size_limit = 134217728 -- 128 MiB
-- migrations run here
-- if sqlite_stat1 exists: DELETE FROM sqlite_stat1; ANALYZE sqlite_schema
```

**Damaged DB.** When `errcode & 0xff` is 11 (CORRUPT) or 26 (NOTADB), the server shows a recovery message telling the user to move `statev2.sqlite`, `-wal` and `-shm` aside.

### 6.3 Outbox (`orchestration-v2/EffectOutbox.ts`)

- **Claim** is a single statement:
  ```sql
  UPDATE ... WHERE effect_id = (SELECT ... ORDER BY available_at, created_at, effect_id LIMIT 1) RETURNING *
  ```
- **Per-thread lane.** A candidate waits while the same thread has an earlier pending effect (`active.rowid < candidate.rowid`) or a running effect. `thread-title.generate` has its own lane, and there are a few other exemptions.
- **After process loss**, `PROCESS_BOUND_EFFECT_TYPES` are cancelled and `REPLAY_SAFE_EFFECT_TYPES_AFTER_PROCESS_LOSS` are claimed again.
- **Unknown effects.** An effect this build cannot decode is marked failed.

### 6.4 Single-server ownership (`apps/server/src/serverOwnership.ts` 172–310)

- `userdata/server-owner.sqlite` is an empty SQLite file held under `BEGIN EXCLUSIVE` (busy_timeout 250) for the server's lifetime.
- The server checks the file's inode every 5 s.
- Never unlink it.

---

## 7. Maintenance

- **`DatabaseStorage.ts`**
  - Every 1 min, when `auto_vacuum = 2`, it runs `incremental_vacuum` one page per step, up to 1,024 pages per pass.
  - It publishes a status stream.
  - `requestReclaim` writes a `reclaim-requested` file and restarts the server. On exit, `runRequestedReclaim` runs the compaction.
- **`DatabaseMaintenance.ts` (`t3 doctor`)**
  - **Exclusive-lock check:** `busy_timeout=0`, `locking_mode=EXCLUSIVE`, `BEGIN EXCLUSIVE`. If that fails, the DB is in use.
  - **Compaction steps:**
    1. prune
    2. `auto_vacuum=INCREMENTAL`
    3. `VACUUM`
    4. **rebuild message search**, because VACUUM can renumber rowids
    5. `wal_checkpoint(TRUNCATE)`
  - **Free-space check:** needs 2.2× the live bytes when the DB and the temp directory are on the same device. The temp directory follows SQLite's search order: `SQLITE_TMPDIR`, `TMPDIR`, `/var/tmp`, `/usr/tmp`, `/tmp`.
  - **`removeLegacyDatabase`** deletes `state.sqlite` only after an `ATTACH` check shows no records exist only in V1.
  - **Failures** are written to a `reclaim-failed` file.
  - No `integrity_check` and no backup routine were found.
- **Hot queries and budgets** (from the ProjectionStore interface and `threadHistoryPaging.ts`).
  - `getThreadSnapshot` loads a whole thread. Callers: `ws.ts:1498`, `http.ts:159`, Orchestrator, ThreadManagementService.
  - `getThreadSnapshotWindow` and `getThreadHistoryPage` are windowed. Their budgets:

    | Policy | User turns | Items | Turn items | Bytes |
    |---|---|---|---|---|
    | Default page | 10 | 75 | 500 | 1 MB |
    | Older pages | 40 | 150 | 1,000 | 2 MB |
    | Jump | – | 4,000 | – | 8 MB |
    | Live stream | – | 1,000 | – | 8 MB |

  - `ThreadSearch.ts`: FTS `MATCH` ordered by `rowid DESC` (newest first). The hit limit is 2,000, the candidate limit 10,000, and the scan fallback covers up to 20,000 messages.

---

## 8. On-disk layout outside SQLite

`baseDir` is `~/.t3`, or a dev folder when a dev URL is set (`apps/server/src/config.ts`). `stateDir` is `baseDir/userdata`; it has mode 0700 and is marked No-COW before the DB is created.

| Path (under `userdata/` unless noted) | Contents |
|---|---|
| `statev2.sqlite` (+`-wal`, `-shm`) | Main DB |
| `state.sqlite` | V1 DB, source for the V2 copy and the lazy import |
| `server-owner.sqlite` | Ownership lock file (§6.4) |
| `server-runtime.json` | Runtime descriptor of the running server |
| `settings.json`, `keybindings.json` | Atomic write: temp file in a temp dir, fsync, rename; symlink targets are preserved |
| `keybindings-migrations` | Keybinding migration state |
| `attachments/` | Flat files `<threadSegment>-<uuid>[-ext].<ext>` (`attachmentPaths.ts`). `pending-` ids expire after 24 h, `.part` files after 1 h |
| `secrets/<name>.bin` | Raw bytes, mode 0600. `set` writes temp + rename; `create` uses link. Plaintext **(inferred)** |
| `logs/` | `server.trace.ndjson` rotated `.1`–`.10`, `provider/events.log`, `terminals/` |
| `browser-artifacts/`, `themes/` | |
| `anonymous-id`, `environment-id` | Identity files |
| `compacted-at-v2`, `reclaim-requested`, `reclaim-failed` | Maintenance marker files |
| `baseDir/caches/` (incl. `worktree-checkouts`), `baseDir/worktrees/`, `baseDir/workflows/` | Outside `userdata/` |

`storageCleanup.ts` handles retention for worktrees, logs and browser artifacts. Only its header and grep hits were read.

---

## 9. Opening an existing database from Rust

This is feasible with `rusqlite` / `libsqlite3-sys` bundled, or `sqlx` with a bundled SQLite. Build SQLite ≥ 3.51 with FTS5 and JSON1. Trigram, `remove_diacritics` and `contentless_delete` are part of stock FTS5 at that version **(inferred)**.

**Requirements:**

1. **Ledger check.** Accept only a DB whose `effect_sql_migrations` has exactly ids 1–133 with the expected names. Otherwise refuse, or port the migrations.
   - Also handle the preview ledger (rows at 53/54) and V1-only users (no `statev2.sqlite`), or refuse them explicitly.
2. **Locking and pragmas.** Hold the `server-owner.sqlite` lock. Apply the pragmas from §6.2 in that order, and keep `foreign_keys=ON`.
3. **Rowids.** Preserve them: use upserts, never `INSERT OR REPLACE`.
4. **Encoding.** Write the same JSON shapes and the same timestamp format.
5. **Computed columns.** Recompute `search_text`, `inline_work_output`, `fork_run_ids_json` and turn-item ordinals exactly as the TS code does.
6. **Triggers.** Leave the FTS index and the count tables to the triggers. Rust writes nothing to them.
7. **Prompt anchors.** Restore prompt anchors on read, and keep anchor rows when pruning.
8. **Index predicates.** Copy the partial and expression index predicates verbatim into queries so the planner uses them. The TS code forces `INDEXED BY` in event reads.
9. **Decoding.** Decode every retained event and projection payload shape. Migrations 064, 066 and 133 rewrote stored events, and decoding is strict except during client replay.
10. **Wire and logs.** Report `databaseMigrationHead` on the wire. If Rust runs migrations, emit the "Upgrading database (i of n)" log line the desktop parses.
11. **Downgrade.** A Rust server that writes the same schema stays readable by the TS build. If Rust adds migration 134 or later, the TS preflight blocks the DB.

The main risk is not SQLite. It is decoding every payload shape produced across 133 migrations and many event types.

---

## 10. Traps

1. **Rowid carries meaning.** FTS keys, outbox lane order and search recency all depend on it. `VACUUM` renumbers it, so message search must be rebuilt after a VACUUM.
2. **Timestamps compare as strings.** The `.sssZ` format must be exact.
3. **Index predicates must match.** If a query's text differs from a partial or expression index's predicate, the planner silently skips the index.
4. **Foreign keys.** `foreign_keys=ON` is required for the CASCADE deletes in scheduled-task and workflow tables.
5. **POSIX locks.** Closing *any* file descriptor on the DB or lock-file inode releases SQLite's locks. Never open those files outside SQLite.
6. **Integer range.** JS readers break on integers above 2^53.
7. **Prune ordering.** Pruning publishes its boundary before deleting, so readers must check `prunedThroughSequence` again after a read.
8. **Dangling receipts.** Receipts can point to pruned events. Duplicate-command handling must still return the receipt.
9. **Ownership file.** Never unlink `server-owner.sqlite`; the server checks its inode.
10. **Prompt anchors.** `promptSequence` rows must survive pruning and be resolved on read.
11. **SQLite version.** Functions in use include `octet_length` (≥ 3.43) and `unixepoch(..., 'subsec')`. The NOOP checkpoint needs ≥ 3.51. The local CLI is 3.50.6.
12. **Dead tables.** Do not read `orchestration_v2_events` or `orchestration_v2_command_receipts`.
13. **Disk pressure.** The live DB has about 1.5 GB of free pages with `auto_vacuum=NONE`, so incremental vacuum does nothing until doctor runs. Doctor's 2.2× rule means about 13 GB free.
14. **Progress log text.** The migration progress log text is effectively part of the protocol.
15. **FTS may be missing.** If migration 069 failed, the FTS table does not exist and search must fall back to scanning.

---

## 11. What a Rust port needs (components, size, order)

Sizes are **(inferred)** estimates.

1. **Connection layer** (~1k LOC): writer actor, reader pool, pragmas, WAL checkpoint task, damaged-DB errors.
2. **Ownership lock and on-disk paths** (~400 LOC), including atomic JSON writes and secrets.
3. **Migration ledger check** against head 133 (small). A full migration port is large and optional.
4. **Event store** (~1.5k LOC): append, paged reads, prompt dedupe, high-water, `prunedThroughSequence`, replay stats, `shellChangesAfter`.
5. **Receipts, EventSink transaction and publish lane** (~1.5k LOC).
6. **ProjectionStore.** The TS version is 12.3k lines, so this is the bulk of the work: upserts, snapshot, window, history paging and the budgets in §7.
7. **Outbox** (~800 LOC).
8. **Retention and pruning, storage, doctor** (~1.5k LOC).
9. **Search:** FTS query plus scan fallback.
10. **Optional:** `initializeV2Database` and the V1 importer, if V1 users must be supported.

---

## 12. Open questions

- How large tool outputs can get before they are stored. The largest live turn-item payload is 1.78 MB, and no size cap was found **(inferred)**.
- The table names and BigInt columns of the cluster workflow engine's lazily created journal tables.
- The full ProjectionStore query set (~12k lines, read only in part).
- Whether exact JSON key order matters to any client or `json_extract` consumer.
- Whether the port must support V1 `state.sqlite` migration and the preview ledger (ids 53/54).
- Whether a Rust build may ever add migration 134+, given that the TS preflight blocks newer heads.

---

## 13. Coverage

All paths are relative to the upstream repo root.

**Read fully:**

- `apps/server/src/persistence/`: `Sqlite.ts`, `Migrations.ts`, `databaseMigrationHead.ts`, `DatabaseMigrationProgress.ts`, `initializeV2Database.ts`, `reconcileV2PreviewMigration.ts`, `OrchestrationEventStore.ts`, `OrchestrationCommandReceipts.ts`, `DatabaseStorage.ts`, `DatabaseMaintenance.ts`.
- `apps/server/src/persistence/Migrations/`: 001–024; 055 with its Foundation, ApplicationEventSource, EffectCancellation and LegacyV1ImportState sub-migrations; 056–133 except 110.
- `packages/shared/src/nodeSqliteClient.ts`, `packages/shared/src/databaseMigrationLog.ts`.
- `apps/server/src/orchestration-v2/`: `ProjectionMaintenance.ts`, `EventStore.ts`, `CommandReceiptStore.ts`, `messageSearchIndex.ts`, `TurnItemPositionStore.ts`.
- `apps/server/src/config.ts`, `attachmentPaths.ts`, `attachmentStore.ts`.
- `docs/internals/00_glossary.md`, `docs/internals/01_architecture.md`.
- `apps/server/src/serverOwnership.ts` lines 172–310, and the preflight section of `apps/server/src/cloud/servicePreflight.ts`.

**Read partially:**

- `orchestration-v2/EventSink.ts` (290–700, 780–1240) and `orchestration-v2/EffectOutbox.ts` (140–480, 640–873).
- `orchestration-v2/ProjectionStore.ts`: the interface, ~1520–1640 (codecs), ~2780–2940 and ~3400–3570 (apply).
- `orchestration-v2/ThreadSearch.ts` (grep), `threadHistoryPaging.ts` (policy constants), `ShellStream.ts` (47–95).
- `apps/server/src/ws.ts`: around 1452, 1498, 1544, 1604 and 1915–1935.
- Migrations 025–054 and 110 (skimmed), and the 055 sub-migrations ShellIndexes, RecoveryIndexes, ScheduledTasks, Subagents, ProviderSessionBindings, ThreadLaunchWorkflows and ApplicationEventSequenceIndexes (skimmed).
- `auth/ServerSecretStore.ts`, `settingsSecrets.ts`, `serverSettings.ts`, `keybindings.ts`, `storageCleanup.ts` (grep or header only).
- The AuthPairingLinks, AuthSessions and ProviderSessionRuntime stores (headers only).
- `workflows/WorkflowEngine.ts` and `workflows/WorkflowRuntime.ts` (layer sections).
- LegacyV1ThreadImporter (header only).
- Tests: names only, except the body of `apps/server/src/persistence/Migrations.test.ts` lines 110–147.

**Not read:**

- `ProjectStore.ts` beyond grep hits, `ThreadFind`, `http.ts`.
- `PendingSettleScripts`, `AuthConnectDevices`, `IssueTrackerBindings`, `PullRequestFilesViewed`, `PullRequestReviewGuides`.
- `Errors.ts`, the rest of `secrets/`.
- `KeepAwake`, `FeedbackStore`, `KnownWorkspaces`, `CodexUsageHistory`.
- `WorkflowStore`, `mobile-database.ts`, `scripts/migrate-dev-db.ts`.

**Live DB:** only `.schema`, pragmas, row counts and `dbstat` sizes were read, strictly read-only. No row contents were printed.
