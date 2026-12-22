# talia-timeline

One thread as a client reads it. Upstream: `ProjectionStore.ts` (reads),
`threadHistoryPaging.ts`, `WireProjection.ts`, `threadSnapshotBody.ts`.

## What exists

- `read.rs`, `records.rs`, `window.rs`, `visibility.rs`: the whole and the
  windowed reads of one thread, fork history included, and `thread_records`
  for the lists a caller names. The SQL is upstream's.
- `wire.rs`, `tool_output.rs`, `dedupe.rs`: what is cut before the wire, and
  the compact forms a client opts into.
- `bounded.rs`, `paging.rs`: the bounded projection, page selection, cursors.
- `response.rs`: `bounded_snapshot` and `full_snapshot`, the encoded items.
- `history.rs`: one page of the history before a cursor. It reads every item,
  run and attempt of the thread, but a command only by its columns
  (`records::item_index`); the commands of the page are then read in full.
  What commands printed is most of a long thread's bytes, and reading all of it
  from a disk that no longer had it cached took 1.5 s on a shared machine.
  Upstream reads an index of all rows and then the page's payloads; the other
  item types are still read in full here. A jump more than 1,000 rows up
  (`detach=1`) gets the page around its target alone (`readDetachedHistoryPage`).
- `detail.rs`: one item as it is when opened (`getTurnItem`): bodies bounded
  at 256 KiB, and the command of an old background notice found again.
- `transcript.rs`: the whole thread as a file for another one
  (`getThreadTranscript`), with upstream's two size checks.

`Item` is an `Arc`: `turnItems` and `visibleTurnItems` share one, which
omitting the local rows relies on, as upstream relies on object identity.

Compared with upstream through `talia-thread-stream`'s fixtures.

## Missing

- Deferred work and deferred turns: left out by the task. A client that
  accepts them gets the plain window.
- Search.
- Hydrating a migrated (V1) thread's transcript before the first read.

## What surprised

- Upstream writes `progress: null` on every subagent item that has none,
  because the wire projection sets the key to `undefined`.
- Byte budgets count the stored form (absent keys left out), not the wire
  form: `talia_contracts::stored::with`.
- Upstream's notification source kind `command` is `background_command` in
  the talia contract types.
