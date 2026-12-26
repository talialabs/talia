# talia-fold

Upstream's two folds of the event log, and the positions of turn items.

## What exists

- `apply(tx, events, now)`: the SQL fold (`ProjectionStore.ts`, `apply` and
  `applyStoredEvents`) for every event type, inside the caller's transaction:
  the `orchestration_v2_projection_*` tables, session bindings,
  `fork_run_ids_json`, `pending_settle_scripts`, `search_text`, `cjk_bigrams`,
  `inline_work_output` and the projection's last applied sequence. `now` stamps
  that last one, as upstream's clock does.
- `place(tx, events, move_to_end)` and `allocate(tx, allocation)`: turn item
  positions (`TurnItemPositionStore.ts`). `place` rewrites the ordinals in the
  events, so it comes before they are stored.
- `MemoryOverlay`, the kernel's `Overlay` (`applyToProjection`): takes only the
  events of the records' own thread. `apply_to_records` takes any event.
- `Fold`, the feature that provides `dyn Overlay`.

A commit is: `place`, append to the log, `apply`.

A wait that needs the user keeps the time it was first marked at, as upstream, but
only while it asks for the same (`userAction`): another thing to do is another wait,
which is told anew.

## Proof

`tests/fixtures/*.json` are what upstream's `EventSink` and `applyToProjection`
did under Node with the events in `upstream/*.mjs`. The test compares every
projection table row, the search vocabulary, the positions and the records.
Regenerate:

    . scripts/upstream-env.sh && scripts/heavy node crates/talia-fold/upstream/make-fixtures.mjs

The test includes talia-store's `tests/it/dump.rs` by path, and the script its
`upstream/dump.mjs`.

## Missing

- `prepareProgress`, the prepared statements for progress events, and provider
  batches (a thread touch put off to the end of the batch).
- Retained windows (`ProjectionStore.ts` 4247-5013).
- Upstream drops its cached timeline index at the start of `apply`. There is no
  such cache here; whoever adds one has to drop it on commit.
- What `EventSink.ts` does to events before they are folded
  (`guardRequestCancellations`, `keepRecordedAnswer`, `keepNewerContextUsage`,
  `updateDelegatedCompletionOnly`) belongs to `talia-log`.
- No fixture has a lone surrogate, or a streaming message or running turn item
  over 32 Ki UTF-16 units (upstream writes those with a different statement).

## Surprises

- The two folds differ in places, and the differences are kept. Notes 16,
  section 5, lists them.
- Triggers count and index what the statements touch, so the shape of the
  upsert matters, not only the row it leaves.
- A linked pull request is equal to another by what its URL means on each
  forge, so the fold needs upstream's URL reading (`pull_request.rs`).
