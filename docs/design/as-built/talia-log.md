# talia-log

The event log: upstream's `EventSink`, command receipts and effect outbox. It
implements the kernel's `EventSink` and `Outbox`; `LogFeature` provides both
and needs the `Store` and the `Env`.

## What exists

- A write is one transaction: checks, rewrites, turn item positions, events,
  read tables (`talia-fold`), effect rows, receipt. Its events, cancellations
  and wake-ups go out from the writer thread after the commit, in commit order.
- `commit_command` and `commit_rejected`, with a repeated command id answered
  from the receipt, and the refused fork or merge-back of a missing source.
- Every guard and rewrite of `write`: the run, provider thread and record
  conditions, the unchanged node, the owned native session, the merged
  delegated completion, the stale request cancellation, the recorded answer and
  the newer context usage.
- `reserve_turn_item`.
- Subscriptions: stored events then live ones. A bounded one fails at 1,000
  events or 8 MiB.
- The outbox: four lanes, claim, succeed, retry, fail, cancel, and the
  reconcile after a lost process. An effect this build cannot decode is failed,
  so that it does not block its thread.

- The purge of deleted threads (`purge.rs`, `ProjectionMaintenance.ts`): the
  effect `thread-content.purge` removes a deleted thread's messages, runs, turn
  items, other text and events, and leaves its row as a tombstone named
  "Deleted thread". A sweep a minute after the start and every 6 hours takes
  what was left. Content that a live fork shows, a waiting merge-back reads or
  a live parent's open task needs stays until that ends.
  `tests/upstream/purge.mjs` records upstream's purge on made-up rows, and
  `tests/it/purge.rs` compares every table after every step.
  Not built: the rest of `pruneEventStore` (old events of live threads and old
  receipts), and reclaiming the file's free pages.

## Proof

`upstream/record.mjs` runs `upstream/scenario.mjs` through upstream's sink and
outbox and writes `tests/fixtures/sink.json`. `tests/it/parity.rs` runs the
same steps here with the real fold and compares each step's result and then the
events, receipts, effect rows, positions and eight projection tables. Run the
script again when the pin moves:

    . scripts/upstream-env.sh && node crates/talia-log/upstream/record.mjs

Publishing is tested only against talia's own expectations, as are the fork of
a run that a live fork still shows and the unreadable effect.

## What is missing

- Provider batches (`ProviderCommitBatch.ts`, `withProviderBatch`) and
  upstream's grouping of concurrent single-event writes into one transaction.
  The rows are the same without them. A batch would be several writes in one
  transaction, each in a savepoint: each write registers its own after-commit
  hook, which a rolled back savepoint drops.
- Project commands, and pruning of settled effects and old events.
- Outbox reads that the kernel trait does not have: `get`, `listByCommandId`,
  `listUnsettledSteerEffectIds`, `firstSteers`,
  `hasUnsettledCheckpointCapture`, `awaitSettled`; and the claim options
  `delegateFilter` and `excludeRestartContinuations`.
- A bounded subscription delivers stored events, not upstream's trimmed wire
  form (`WireProjection`), which is for whoever serves the client.

## Where it differs on purpose

- One event larger than 8 MiB passes a bounded subscription that holds nothing
  else. Upstream fails it, and it would fail again on every resume.
- Replayed events do not count against that budget; they are read by pages.
- A cancellation takes the command's thread and the further ones it names, as
  the kernel's type says. Upstream takes the named ones instead of its own when
  there are any; its one caller includes its own.

## What surprised us

- A subagent prompt that repeats is stored as `""` with `promptSequence`, the
  row that holds the text, and put back on read.
- For upstream's sink a command that changes nothing is an error, unless it
  queues an effect; its dispatcher stores that receipt itself. Here
  `commit_command` stores it, if the plan cancels nothing either.
- Upstream takes a cancelled effect's running token from memory: after a
  restart there is none, and `reconcile_after_process_loss` settles the rows.
