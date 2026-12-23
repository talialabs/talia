# talia-thread-stream

One thread for a client. Upstream: `ws.ts` (the subscription and
`getThreadProjection`), `v2/http.ts`, `ThreadStream.ts`,
`ThreadLiveEventCoalescer.ts`, `CommandOutputHub.ts`,
`shared/terminalOutput.ts`.

## What exists

- `orchestration.subscribeThread`: a snapshot (bounded or whole) or a replay
  after `afterSequence`, with `synchronized` in the first chunk, then the
  thread's events from the `EventSink`, coalesced over 50 ms. Text deltas,
  body dedupe and body compaction per subscription.
- What a slow client was not sent yet is held at most to 1,000 events and 8 MiB,
  counted at the size that is sent, with the chunk on its way. Updates go on
  replacing each other while it waits (`backlog.rs`). Beyond that the stream fails
  and the client resumes; one event larger than that passes alone.
  A guest's stream (`shared.rs`) still counts events at their stored size, and merges only
  what arrives close together (`Paced`).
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
- The scripts in `upstream/` record what upstream's own code answers;
  `tests/it` compares values, key order and, for the routes, bytes, status and
  headers. The sessions in the route recordings are ones upstream issued.
- Counts who follows each thread (`ThreadViewers`), for `talia-sessions`. A
  linked environment that reads a thread is not counted, as upstream.

## Missing

- Deferred work (`deferWork`, `deferTurns`, `view=work`). The web app asks for
  it: `deferWork=1` and `deferTurns=1` on every `/bounded` and `/history`
  request, `acceptDeferredWork` and `acceptDeferredTurns` on `subscribeThread`,
  and `view=work` only when it opens a fold the server sent. talia does not
  look at them, so work comes in full and no fold is ever sent. A port needs
  upstream's `threadHistoryPaging.ts` 284-1000 and `shared/turnFoldReplies.ts`,
  and in `ProjectionStore.ts` the window (4250-4950) and the history read
  (10704-11602). `inline_work_output` is already maintained. Run status, the
  latest attempt of a row's root node, and the subagent's `workflow` are the
  other facts the fold needs.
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
