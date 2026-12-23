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
- `history.rs`: one page of the history before a cursor. As upstream it reads
  an index of the rows first (`records::history_index`): a stand-in for each
  item made from its columns, of a message also the three fields that say which
  it is, and in full only the few kinds a choice asks more of. The page's rows
  are then read in full (`records::hydrate`). Of the thread's own runs and
  attempts only those that hide rows are read. A stand-in's kind is only as true
  as a choice needs (a reasoning row stands in as a command): what chooses a
  page must not look further into a row than that before `hydrate`. What
  commands printed is most of a long thread's bytes, and reading it all from a
  disk that no longer had it cached took 1.5 s on a shared machine. A jump more
  than 1,000 rows up (`detach=1`) gets the page around its target alone
  (`readDetachedHistoryPage`). A page of a thread that is no fork indexes the
  rows from its cursor down alone (`history/window.rs`, upstream's
  `selectHistoryPageInWindow`): 1,002 of them, then twice as many, until the
  page stops by itself; the rows further down are counted by upstream's
  ordinal buckets and asked three questions. A fork, a jump and a cursor whose
  row is gone read the whole index, and the `/history` route keeps the last
  eight until a thread they came from has a new event (`history/cache.rs`).
  `history::tests` cuts the pages of made-up threads both ways. Upstream also
  takes the window for some forks' pages; talia reads those whole.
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

## What the redesigned web app reads

- A command's output that is cut for the wire keeps its count of failed tests,
  and a file change without counts from the agent gets them from its diff or
  its texts (`counts.rs`, `tests/upstream/record.mjs`).
