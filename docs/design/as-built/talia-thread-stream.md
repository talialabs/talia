# talia-thread-stream

One thread for a client. Upstream: `ws.ts` (the subscription and
`getThreadProjection`), `v2/http.ts`, `ThreadStream.ts`,
`ThreadLiveEventCoalescer.ts`, `CommandOutputHub.ts`,
`shared/terminalOutput.ts`.

## What exists

- `orchestration.subscribeThread`: a snapshot (bounded or whole) or a replay
  after `afterSequence`, with `synchronized` in the first chunk, then the
  thread's events from the `EventSink`, coalesced over 50 ms. Text deltas,
  body dedupe and body compaction per subscription. A replay only where the log has the
  place that the client names (`eventLogId`, `talia-log`); `synchronized` and the bounded
  HTTP answer say the name, the latter outside of its ETag. Another machine that reads a
  thread (`talia-peers`) and a guest always get a snapshot first.
- What a slow client was not sent yet is held at most to 1,000 events and 8 MiB,
  counted at the size that is sent, with the chunk on its way. Updates go on
  replacing each other while it waits (`backlog.rs`). Beyond that the stream fails
  and the client resumes; one event larger than that passes alone.
  A guest's stream (`shared.rs`) has the same limits, filled by a task of its own,
  as `talia-guest` asks for one chunk at a time.
- `orchestration.getThreadProjection`: the named lists of a thread, or without
  `turnItems` and `messages` named, its bounded window. Never the whole of a
  long thread.
- `orchestration.getTurnItem`: one item with its bodies, or `item: null`. A
  running command shows what it has printed.
- `orchestration.subscribeCommandOutput` and `command_output/`: the tail of
  each running command, kept by a port of upstream's terminal screen, and the
  frames a viewer gets. The session pump feeds it through
  `talia_kernel::CommandOutput`. `commandOutputStreaming` is advertised.
- `GET /api/orchestration/threads/:id`, `/bounded` (ETag, 304), `/history`
  (the pages before the window, jumps to an entry or to the start, a detached
  page for a far jump, the conversation view) and `/transcript` (the whole thread uncut, refused past
  50 MiB), behind `SessionCheck`. CORS and compression are the
  server's `talia_web::around_routes`, as for every feature route.
  `threadSnapshotPagination` is advertised.
- Folded work and turns when a client asks: `deferWork=1` and `deferTurns=1` on
  `/bounded` and `/history`, `view=work` for the page that opens a fold, and
  `acceptDeferredWork` and `acceptDeferredTurns` for the snapshot in
  `subscribeThread`. Live events never fold, as upstream. A linked environment
  (`shared.rs`, `talia-peers`) gets everything whole: upstream folds nothing there,
  and its client sends a cursor alone. How it folds is in `talia-timeline.md`.
  `tests/it/fold.rs` puts each recorded thread together again from its folded
  opening, its folds and its older pages. The recordings of folds are packed.
  The world `kinds` has every kind of row a fold can hold or must keep, rows
  without a run, a side chat and a promoted run. The world `converted` has long
  threads in the old format that upstream's importer converted
  (`upstream/converted.mjs`), one imported from an agent's session, and turns after
  the import; what is special about them is in `talia-timeline.md`. The walk step
  "a thread of finished work, folded" opens folds in the web app, also with the line cut.
- The scripts in `upstream/` record what upstream's own code answers;
  `tests/it` compares values, key order and, for the routes, bytes, status and
  headers. The sessions in the route recordings are ones upstream issued.
- Counts who follows each thread (`ThreadViewers`), for `talia-sessions`. A
  linked environment that reads a thread is not counted, as upstream.

## Missing

- The search route.
- Nothing sends `AdapterEvent::CommandOutput` yet: `talia-claude` has no
  `tailClaudeTaskOutput`, so a Claude command shows its output when it ends.
- `cause` under `OrchestrationV2GetThreadProjectionError` names upstream's
  orchestrator and store errors; what SQLite said is only logged. The command
  output's errors have no `cause`.
- Preloading the thread's provider adapter.

## Notes

- `upstream/make-terminal-fixtures.mjs` also writes larger runs outside the
  repository (`TERMINAL_CASES`, `TERMINAL_SEED`, `TERMINAL_OUT`); 60,000
  random cases agreed with upstream. After a change to `command_output/`, run a
  large one.
- The screen leaves out upstream's in-place overwrite, which is only there for
  speed. A redraw of a very long line costs its length for every write.
- A chunk is a Rust string, so upstream's handling of half a surrogate pair is
  not ported.

- Live events are cut for the wire here; upstream's sink does it.
- `replay.rs` reads `orchestration_events` itself. `talia-log`'s private
  `events::read` has the same prompt restoring SQL and could be shared.
- The web app's first call for a thread it has not cached is the socket, with
  `acceptBoundedSnapshot`; `/bounded` is its second try.
- `throughStart` names the thread's first row by its item id, which a message
  row does not match, so it seldom widens the page. Upstream does the same.
- Upstream's router takes a path segment of at most 512 characters and answers
  404 beyond it. These routes have no limit.
- A query key the schema knows, given twice, is a 400 upstream.
