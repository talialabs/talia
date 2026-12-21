# talia-thread-stream

`orchestration.subscribeThread`. Upstream: `ws.ts` (the subscription),
`ThreadStream.ts`, `ThreadLiveEventCoalescer.ts`.

## What exists

- A snapshot (bounded or whole) or a replay after `afterSequence`, with
  `synchronized` in the first chunk, then the thread's events from the
  `EventSink`, coalesced over 50 ms.
- Text deltas, body dedupe and body compaction per subscription.
- `upstream/make-fixtures.mjs`: fills databases with upstream's event sink and
  records what upstream's own `subscribeThread` sends. `tests/it` compares
  values and key order.

## Missing

- `orchestration.getThreadProjection` and the HTTP routes
  (`/api/orchestration/threads/...`). The web app falls back to the socket
  snapshot when the bounded route fails; older history needs `/history`.
- The `cause` field of `OrchestrationV2GetThreadProjectionError`, and its
  `message` carries the cause's text, which upstream's does not.
- Preloading the thread's provider adapter.
- A live stream budget: the bound is the `EventSink`'s.

## Notes

- Live events are cut for the wire here; upstream's sink does it.
- `replay.rs` reads `orchestration_events` itself. `talia-log`'s private
  `events::read` has the same prompt restoring SQL and could be shared.
