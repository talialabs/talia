# talia-rpc

The server side of Effect RPC (effect 4.2.0, JSON) over WebSocket.

## What exists

- `Router`: handlers by method name, `guard` for authorization. `unary`
  returns a value, `stream` a stream of values, and `push` sends through a
  `Sink` whose `send` waits for the client's `Ack`s. A handler gets the raw
  payload and a `RequestContext` (`ConnectionContext` values by type, headers,
  trace, id) and may fail with `Failure::Fail` (typed error), `Die` or
  `Interrupt`. A panic ends its own request as a defect.
- `Connection` + `Outbound`: the engine without I/O. Envelopes, batches,
  request ids, `Eof`, interrupts, upstream's output window and `ackWindow`,
  frame parts, the 20 s `Pong`, close codes. Time is a `talia_prims::Clock`.
- `RpcUpgrade` (axum extractor) → `on_upgrade` → `RpcSocket::serve(router,
  context, clock, close)`. The 426 for another orchestration protocol, the 400
  for a bad handshake, and our own RFC 6455/7692 codec (axum's WebSocket has no
  `permessage-deflate`), behaving as `ws` does.

For `talia-server`: authenticate between extracting `RpcUpgrade` and
`on_upgrade`; call `compression(false)` for a `desktop-bootstrap` session; make
`close` resolve to `close_code::NORMAL` when the session is revoked and
`GOING_AWAY` on shutdown. A handler runs on the connection's task until it
first waits, so it must not block; it is dropped on interrupt or disconnect.

To copy `talia_app::RpcTable` in (for each name of its contract): a one-shot
method is a `unary` that calls `table.call`, a stream a `push` whose `RpcSink`
forwards to `Sink::send`; hold a `CancellationToken::drop_guard` in the handler
for `RpcRequest::cancelled`. `RpcError::Die(text)` is
`Failure::Die(Value::String(text))`.

## What is missing

- Terminal output's source-side coalescing and 8 MiB queue
  (`terminalOutputStream`): the terminal crate's.
- `ws` answers a malformed `Sec-WebSocket-Protocol` with a 400; we do not check.
- A `server_max_window_bits=8` connection is accepted but sent uncompressed
  (zlib cannot write that window).

## Where it differs

- An interrupt exit carries `fiberId` 0; upstream sends a real fiber id, which
  no client reads.
- Each handler is a tokio task, so how many items a stream is pulled around an
  `Ack` or `Interrupt` can differ by a few from Node's single thread. With one
  `Ack` per chunk on an `ackWindow` of 4, a slow reader was 84 chunks ahead
  here and 92 upstream. Upstream's own session batches its acks and is not
  affected.
- Compressed bytes are zlib-rs's at level 3, not zlib's at 6; the content is the same. 5 MB of a thread: 45 ms for
  1.31 MB instead of 84 ms for 1.23 MB (zlib: 111 ms).
- `talia_json`'s limits: nesting over 1000 is refused as bad JSON.

## What surprised us

- A terminal's window is newer than the pin (upstream 88c8676e4): it starts at
  64 KiB and follows the line up to 1 MiB or 64 chunks, with at most 60 ms of
  queue. After a quiet moment it is measured anew. The most in memory for one
  follower is the 1 MiB and the chunk that reached it. Over 100 Mbit/s, worked
  out with a simulated line: 12.5 MB/s at 0 and 50 ms and 7.1 at 150, before
  12.5, 2.4 and 0.8.
- A count window charges nothing for size; only the terminal streams are
  byte-charged. Note 11 says count-windowed streams are charged 128 bytes an
  event: not so at this pin.
- A request's output window is opened before the server looks at the request,
  so an unknown method's `Exit` also drops the window of a running request with
  the same id.
- `Eof` leaves the socket open, and some messages after it close it with 1001.

## Proof

- `tests/interop/record.sh` records upstream's own `makeWsRoute` with toy
  methods into `tests/fixtures/`: 66 conversations, the handshake, frame-level
  and compression behaviour, and `splitSocketFrame`. `cargo test` replays them.
- `tests/interop/window.sh` records upstream's newer output window over a clock
  that the script moves; only that one file is not of the pin.
- `tests/interop/run-live.sh`: upstream's `RpcClient` against upstream's route
  and against this crate, with equal reports, and upstream's `RpcSession`.
- `tests/interop/check-real-server.sh`: upstream's whole server answers the
  protocol-level recordings as the recorded route does.
