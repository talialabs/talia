# talia-reads

`Reads` over the store, as upstream's `ProjectionStore.ts` and
`EffectOutbox.ts` answer on the same database. `ReadsFeature` needs
`talia_store::Store`; `SqlReads::new(store)` does the same without the app.
Each call is one snapshot.

## What exists

- Every method of `talia_kernel::Reads`. `tests/it/built.rs` fails when the
  trait gets a method that nobody built.
- `thread_records` with every list, and the filters some caller sets
  (`support.rs` names the others).
- Turn start, the recovery thread list and recovery records, and the outbox
  reads.
- `thread_attachment_ids` (`attachments.rs`), compared with upstream in
  `tests/it/attachments.rs` on the rows that `talia-log`'s
  `tests/upstream/purge.mjs` records.

- `orchestration.getNativeChildWork` (`native_children.rs`). Upstream reads
  children only for Antigravity; every other thread has none, and Claude's
  subagents are threads of their own. Antigravity's reading is missing.

SQL is upstream's, with its `INDEXED BY` hints. The partial indexes need the
same expressions, so do not tidy them.

## Proof

`upstream/make-fixtures.mjs` builds databases with upstream's projection store,
asks upstream and writes rows and answers to `tests/fixtures`. The test loads
the rows into a `talia-store` database and compares record by record in the
stored form. Regenerate with:

    . scripts/upstream-env.sh && scripts/heavy node crates/talia-reads/upstream/make-fixtures.mjs

Every answer comes from upstream's store or outbox; the script repeats none of
their SQL.

## What is missing

- These filters answer `NotBuilt`:
  `provider_threads_with_pending_background_tasks_only`,
  `provider_turn_attempt_id`,
  `monitor_notifications_only`, `delegated_task_messages_only`,
  `mailbox_delivery`,
  `include_restart_continuations`,
  `first_user_message_item_for_message_id`, `scheduled_run_message_id`,
  `latest_run_limit`, `running_provider_turns_only`. Delegation, scheduled
  tasks, handoff and the mailbox will want them. A test with a fake `Reads`
  does not notice: idle compaction asked for such a filter and never
  ran, and a handoff left out what a silent subagent had said last.
- `threads_to_recover` is upstream's `"runtime"` kind and
  `threads_with_unread_steers` its `"unread-steers"`. `queued-runs` and
  `restart-continuations` have no method yet. `threads_with_unsent_results` is
  `subagent-results`, `threads_with_open_wakes` is `delegated-completions`.
- Upstream reads with no method on the trait (handoff history, pending native
  requests, control contexts and so on): callers ask `thread_records` today.
- Shells, history pages and snapshots belong to the crates that serve them.
- Speed on a large database is not measured. A row that does not decode fails
  the whole read; what upstream does with one was not compared.

## Surprises

- `has_provider_thread` ignores its thread id, as upstream does.
- A `command` notification source is stored as `background_command`.
- Turn start reads the prompts of fresh runs without an `ORDER BY` and sorts
  them together with the run's items by ordinal and UTF-16 id.
- `verifier/expected` holds wire form: `null` for keys the database leaves out.
  `upstream/scenarios.mjs` turns it into stored form before using it.
