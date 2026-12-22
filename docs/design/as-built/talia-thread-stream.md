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
  (the pages before the window, jumps to an entry or to the start, the
  conversation view) and `/transcript` (the whole thread uncut, refused past
  50 MiB), behind `SessionCheck`. CORS and compression are the
  server's `talia_web::around_routes`, as for every feature route.
  `threadSnapshotPagination` is advertised.
- The scripts in `upstream/` record what upstream's own code answers;
  `tests/it` compares values, key order and, for the routes, bytes, status and
  headers. The sessions in the route recordings are ones upstream issued.

## Missing

- `deferWork` and `deferTurns` are not looked at: finished work comes in full.
- Detached pages: a jump with `detach=1` gets every row on the way.
- The search route.
- Nothing sends `AdapterEvent::CommandOutput` yet: `talia-claude` has no
  `tailClaudeTaskOutput`, so a Claude command shows its output when it ends.
- The `cause` field of `OrchestrationV2GetThreadProjectionError`, which both
  unary methods fail with. A failed
  subscription's `message` also carries the cause's text, which upstream's
  does not.
- Preloading the thread's provider adapter.
- A live stream budget: the bound is the `EventSink`'s.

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
