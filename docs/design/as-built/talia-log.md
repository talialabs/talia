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
- Which log a client's place is of (`log_runs.rs`, `talia_kernel::LogRuns`, upstream's 7d8f43233, newer than the pin). Each
  start writes a row `event-log-run:<16 hex>` into `orchestration_v2_projection_metadata` with the head of the log, before
  anything is appended, and keeps the last 1,000. A place counts if the database knows the run that told it and it is not
  after the start of the next one. A client without a name is believed, as before; if the row cannot be written, no name is
  given and every client is believed, until the next start. Not noticed: a server from before these rows that ran on the
  restored database past the client's place (the run before it seems to have written that much), as in T3 Code.
- What the log deletes of threads that stay (`prune.rs`, all its deleting
  statements; `maintain.rs` says when). The conditions are upstream's:

  | What | Goes when | Stays |
  | --- | --- | --- |
  | events | a pass at least a day ago saw them, and the read tables have them | `thread.created`; `run.updated` with status `running`; the last one of each thread and project; one whose prompt a later one shows; version 1 |
  | version 1 events and `legacy` receipts of threads | the thread's old messages were imported | those of threads not imported, and of projects |
  | effects | done or cancelled a week ago | failed, waiting and running ones; the continuation an unfinished run goes on from |

- Old tool calls (`steps.rs`, upstream's `StepRetention.ts` of 82b9c8121 and its repairs, all after the pin), only where
  the setting `deleteOldToolCalls` is on and more than 1 GiB of the database is in use, at the end of the same pass. The
  setting is asked before every write; without a reader, a readable file or the key it is off, also when the file stops
  being readable while the server runs.

  | What | Goes when | Stays |
  | --- | --- | --- |
  | commands, file edits, searches, other tool calls, reasoning | their thread was not touched for 30 days, a subagent's for 2 | messages, answers, plans, checkpoints, failed and unfinished ones, what is shown inline, a stopped recording's call |
  | long input and output of commands and other tool calls (over 4 KiB) | 2 days after a compaction later in the same conversation | the call, how it ended, both ends of the input, the last 2,000 characters a command printed |

  Nothing goes from a thread at work, a side chat, a thread that a live fork or a waiting merge-back reads, or one whose
  row is damaged, and no step whose row is damaged (upstream deletes that). Upstream also deletes the nodes of finished calls in threads that go on, and makes them up again in
  every reader; talia keeps them. The mark `deleted-steps:<thread>` in `orchestration_v2_projection_metadata` tells
  `talia-timeline` that rows went, and `expired-output:<thread>` until where output did; both go with the thread. An
  import of T3 Code's settings leaves this one off. Upstream's limit of 128 KiB for each value of a new call is not here either.

  All other receipts stay for ever. A pass runs a minute after the start and
  every six hours (`compacted-at-v2` beside the database says when the last one
  ended, as upstream's does), effects every hour. A restart in the middle loses
  little: the next pass reads again what stays and goes on deleting.

## The pace of a pass

Upstream rests nine times as long as it worked, reading included
(`DatabaseStorage.ts:165-172`), and a first pass over a large home takes hours.
Here (`maintain.rs`):

- 50 rows a write. Reading never rests: a read holds nobody up.
- After writing it rests as long as the writes took.
- When 4,000 frames of the write-ahead log wait to be copied back, it waits for
  the checkpoint thread (a look every 20 ms, 1 s at most) and then copies what
  was written meanwhile, on the writer's connection. Without this the log
  reaches the 20,000 frames at which a person's commit copies it. Where a
  reader holds the log, the pass goes on and waits again after as much more.
- Each of the 20 writes of a purged thread is paced the same way.

At info level a walk says when its first row is about to go, how far it is every
five minutes (percent by sequence), whether it deletes or only reads, and at the
end the rows and seconds. A short walk with nothing to delete says nothing.
Events and receipts are not counted first, which took a walk of its own.

Measured on a made-up home of 1.5 GB (689,000 events, 662,000 of them to go),
release build without LTO, the database dropped from the file cache, a 16 core
machine at a load of 16 to 33, while somebody sent a message, opened a thread of
22 MB and listed, over and over. Middle and worst, in ms:

| | without a pass | during the first pass |
| --- | --- | --- |
| send | 38 / 239 | 34 / 270 |
| the turn after it | 219 / 845 | 234 / 1,470 |
| open the thread | 2,015 / 5,866 | 2,428 / 5,162 |
| list | 198 / 1,434 | 230 / 1,431 |

The pass took 292 s, so about 35 minutes for 11 GB (computed, by the number of
rows). The write-ahead log file grew to 83 MB with the pass and without. The
longest copy of the rest of the log held the writer 272 ms, the median 19 ms. A
walk over the same home once pruned, with 27,000 events left, took 3 s from disk
and 0.3 s from the cache.

## Proof

`upstream/record.mjs` runs `upstream/scenario.mjs` through upstream's sink and
outbox and writes `tests/fixtures/sink.json`. `tests/it/parity.rs` runs the
same steps here with the real fold and compares each step's result and then the
events, receipts, effect rows, positions and eight projection tables. Run the
script again when the pin moves:

    . scripts/upstream-env.sh && node crates/talia-log/upstream/record.mjs

Publishing is tested only against talia's own expectations, as are the fork of
a run that a live fork still shows and the unreadable effect.

`tests/upstream/prune.mjs` records upstream's maintenance on made-up rows over eight
days; `tests/it/prune.rs` compares every table after every step, also with each
pass broken off in the middle, and has a test for each condition that keeps
something. `upstream/prove-prune <talia> <example>` does it on a home that
upstream's server wrote, then opens every thread and goes on in them.

## Who read what is deleted

| Reader | Why it is safe |
| --- | --- |
| a client that comes back (`talia-thread-stream`, `talia-shell`) | `event-log-pruned-through` is written before the first delete; a cursor before it gets a snapshot |
| subscribers inside the server | they start at a sequence they have just read, and a day of events always stays |
| a command that comes twice | its receipt stays; the answer then has no events, as upstream's. A `clientRequestId` used again for another text is noticed only while the events are there, as upstream says of its own |
| the next event of a thread, snapshot sequences | the last event of each stream stays |
| recovery after a restart, queued messages, undo, forks, search, `talia import` | they read the read tables, and effects that wait or run |
| undone prompts of old steers (`first_steers`), the count of crashes of a continuation | without the effect the message goes last and the count starts at none, as upstream's |
| a settle that waits for its turn (`talia-mcp`) | it waits for a day at most |
| a launch or `create_threads` asked for again after a day | the receipt is there, `run.created` is not. Upstream then sends the prompt a second time; talia looks in the read tables for the run first (`talia-launch/src/launch.rs`, `talia-mcp/src/tools/threads/create.rs`) |
| usage history of Codex (upstream `usage/CodexUsageHistory.ts:110`, not built here yet) | it needs `run.updated` with status `running`, which stays |
| the import of old threads (`talia-import/src/legacy`, read, not run) | `transcript_imported_at` is its last write, after all messages. A thread imported half-way has none, so its version 1 events and `legacy` receipts stay. It reads the old tables and the read tables, never the log |
| migrations 64, 66 and 133 | upstream's own run on the same rows |

With that one lookup, talia needs no event, receipt or effect that upstream deletes.
The read tables are never built again from events, here or there.

Other calls repeated with their key after a day get upstream's odd answers:
`delegate_task`, a stop, `t3_thread_send` with another text, and a launch into a reused
thread whose message has no id ("accepted without a durable run"). None sends twice.

## What is missing

- Provider batches (`ProviderCommitBatch.ts`, `withProviderBatch`) and
  upstream's grouping of concurrent single-event writes into one transaction.
  The rows are the same without them. A batch would be several writes in one
  transaction, each in a savepoint: each write registers its own after-commit
  hook, which a rolled back savepoint drops.
- Project commands.
- Upstream also deletes in one go when it rewrites the database (`offline`);
  that is left out: `server.reclaimDatabaseSpace` here only rewrites it, and the
  passes delete the same rows.
- Outbox reads that the kernel trait does not have: `get`, `listByCommandId`,
  `listUnsettledSteerEffectIds`, `firstSteers`,
  `hasUnsettledCheckpointCapture`, `awaitSettled`; and the claim option
  `excludeRestartContinuations`.
- A bounded subscription delivers stored events, not upstream's trimmed wire
  form (`WireProjection`), which is for whoever serves the client.

## Where it differs on purpose

- One event larger than 8 MiB passes a bounded subscription that holds nothing
  else. Upstream fails it, and it would fail again on every resume.
- Replayed events do not count against that budget; they are read by pages.
- A cancellation takes the command's thread and the further ones it names, as
  the kernel's type says. Upstream takes the named ones instead of its own when
  there are any; its one caller includes its own.

- Where a row's JSON or date cannot be read, upstream's pass fails and deletes
  nothing older. Here the pass goes on and the row stays. If it is one that may
  borrow a prompt, every old event of its thread stays, older and newer.
- The purge of deleted threads passes over a damaged row since upstream's 8af222f42, after the pin: the other
  threads are purged, and a deleted thread whose own row is damaged stays whole. One thing more than upstream:
  a live fork whose row is damaged still keeps the deleted thread that it shows, by the transfer that made
  it. Upstream looks there only for the deleted forks in between, and would delete that thread's messages.
- The pace above.

## What surprised us

- A subagent prompt that repeats is stored as `""` with `promptSequence`, the
  row that holds the text, and put back on read.
- For upstream's sink a command that changes nothing is an error, unless it
  queues an effect; its dispatcher stores that receipt itself. Here
  `commit_command` stores it, if the plan cancels nothing either.
- Upstream takes a cancelled effect's running token from memory: after a
  restart there is none, and `reconcile_after_process_loss` settles the rows.
