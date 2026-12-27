# talia-run

One turn, from the prompt to the end of the run (upstream: `RunExecutionService.ts` 703-2778,
`ProviderEventIngestor.ts` 1-541, `assistantStreaming.ts`). It provides `RunExecutor`,
and `SessionEventStore` for what a session reports while no run listens: the same conversion, without
a guard, and with a run or node only where the record names one.

## The rule

Whoever starts a run ends it. `start_root_run` moves the run into a task of its own, so a caller
that goes away ends nothing. In that task every step catches panics, and each way out except "the
server is stopping" goes through a write that ends the run or finds that somebody else has. If the
end of a failed run cannot be stored, it is tried again, one second later and then up to every
thirty, for as long as the server lives; an attempt that would repeat with the same data (a panic, a
unique violation) leaves out the turn's snapshot, then everything else the agent sent.
One caller that goes away does matter: when its run was stopped before the agent began the turn, the
start is given up, so the agent never gets the prompt (`withdrawn` in `executor.rs`). It can have
begun the turn at that very moment, with its first event still on the way. So once the agent has been
asked, the run goes on listening for that event (`Turn::begins_late`), without keeping the session,
and then stores and stops the turn as upstream's detached consumer does. Before, nobody knew of such
a turn and it refused every later message of the thread.
`tests/it/ends.rs` makes every call into the rest of the server panic, fail or hang, at every place
where it is made.

A stopping server writes nothing: the recovery at the next start settles those runs. **Register
`RunFeature` after the feature that provides `Sessions`.** Stop hooks run in reverse, and sessions
that close first look like agents that died.

## Files

- `executor.rs`: prepares, subscribes, prompts, and decides who ends the run.
- `turn.rs`: follows the events; the end the agent reports; the end after an error.
- `job.rs`: what does not change during a run, and the write that is repeated.
- `finish.rs`: the last events. `work.rs`: children and commands still at work.
- `pictures.rs`: a finished answer gets the sizes of the pictures it shows from the `MediaSizes`
  port (`talia-files`), within two seconds or not at all. `hub.rs`: a turn that failed at a limit
  without a reset time gets the one the hub names (`HubResets`), when its instance works through one.
- `routing.rs`: which events belong to this run. `streaming.rs`: which text is written now.
- `ingest.rs`: one adapter event into stored events. `bounds.rs`: limits on what is stored. A thread
  is stored as upstream's decoder leaves it, with `pendingBackgroundTasks`, `goal` and the other keys
  that have a default; the run's own copy stays as the adapter sent it, as upstream's does. A turn, or
  a native subagent, that ends on a usage limit asks `ProviderSnapshots` to read the account's limits
  again at once.
  A native subagent that is taken up again takes its thread out of the settled list, unless it was
  settled during that work (the thread has no run whose start would do it). The thread made for a
  subagent in a worktree asks `VcsStatusRefresh` which branch is checked out, because a rename can
  have run while the thread was made.

## What others have to do

- The caller of `fork_baseline` does not call it for a side chat (`lineage.sideChat`): a snapshot
  would capture the parent's edits.
- `EventSink::reserve_turn_item` must be built (`TurnItemPositionStore.allocate` with only thread,
  item and run): held-back text asks for its place with it. Its default is an error, and that error
  fails the run.
- `Reads::thread_records` needs the filters `provider_turn_ids`, `runtime_request_statuses`,
  `node_ids`, `subagent_ids`, `turn_item_types` and `turn_item_statuses`.
- Without a `CheckpointScopes` service no `checkpoint.capture` effect is written, because nothing
  would take it and it would hold back the next run.
- A conversation the agent rewound itself (`retainedNativeTurnIds`; only Pi does that): the runs
  whose turns are gone become `rolled_back` and their ready checkpoints stale (`rewind.rs`, checked
  against upstream's function on 300 made-up threads and by scenario `59-pi-undo-fork`).

- After the run has ended, a write that the storage refuses (a full disk, a lock) is tried again until it
  succeeds, up to every 30 seconds, and the events behind it wait; one that can never succeed is passed over
  (upstream af6c27959, after the pin). Otherwise nobody would hear that a subagent ended. What is written
  after such a wait does not open work that ended meanwhile (`Guard::NotEndedAfter`). Upstream also tries
  at each new event; here the time alone decides.

## Not built

- Nothing provides `HubResets` yet: it comes with the hub sources of `talia-usage`.
- Usage is written with every report, as upstream does for a thread somebody looks at. Upstream
  holds it back for the others. Upstream also puts several events into one commit; here each is one.
- Analytics, preview
  activity, MCP liveness, app context, the start of a background compaction, `refreshAfterTurn`,
  renaming a child's model when it changes, and the texts for single SQLite errors (the general text
  is used).

## Different on purpose

- A start that fails and cannot be recorded returns only when it is recorded. Upstream gives up after
  one attempt and returns an error.
- After a unique violation without the turn's snapshot upstream gives up; here the attempts go on.
- Interrupting the turn of a failed run may take 30 seconds. Upstream waits for ever.

## Surprises

- A turn that reports only `turn.terminal`, without a `provider_turn.updated` before it, is not
  recognised as this run's turn, so the terminal is dropped and the run stays open.
- `run.updated` leaves out `delegatedCompletion`: the copy from the start would undo what was
  acknowledged since.

## Tests

`tests/upstream/record.sh` plays scripts to upstream's own services and records every write in
`run.json`; `tests/it/upstream.rs` plays the same scripts here and compares the writes one by one,
with their guards and effects.
