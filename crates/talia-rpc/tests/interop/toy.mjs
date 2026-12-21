// The toy methods the recorded conversations use. The Rust tests serve the
// same ones (../it/toy.rs), so what upstream answers is what Rust must answer.
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import { Rpc, RpcGroup } from "effect/rpc";

// The names upstream's flow-control configuration refers to.
export const COUNT_WINDOWED = [
  "subscribeServerConfig",
  "orchestration.subscribeShell",
  "orchestration.subscribeThread",
];
export const BYTE_WINDOWED = ["terminal.attach", "terminal.observe"];
const COUNTING_STREAMS = ["test.count", ...COUNT_WINDOWED, ...BYTE_WINDOWED];

const unary = (tag, success = Schema.Unknown) =>
  Rpc.make(tag, { payload: Schema.Unknown, success, error: Schema.Unknown });
const stream = (tag) =>
  Rpc.make(tag, {
    payload: Schema.Unknown,
    success: Schema.Unknown,
    error: Schema.Unknown,
    stream: true,
  });

export const group = RpcGroup.make(
  unary("test.echo"),
  unary("test.void", Schema.Void),
  unary("test.fail"),
  unary("test.die"),
  unary("test.dieError"),
  unary("test.throw"),
  unary("test.never"),
  unary("test.revoke"),
  // For client.mjs: how far a stream was pulled, and whether it still exists.
  unary("test.stats"),
  stream("test.produce"),
  stream("test.chunks"),
  ...COUNTING_STREAMS.map(stream),
);

// One output event per chunk, shaped like a terminal output event so that the
// byte window charges it.
const countingItem = (index, size) => ({
  type: "output",
  threadId: "thread-1",
  terminalId: "default",
  data: String(index).padEnd(size ?? 1, "x"),
});

const countingStream = (payload) => {
  // Given items instead of generated ones: one chunk each, or the chunks as given.
  if (payload?.items) return Stream.fromArrays(...payload.items.map((item) => [item]));
  if (payload?.chunks) return Stream.fromArrays(...payload.chunks);
  const count = payload?.count ?? 0;
  let items =
    count === 0
      ? Stream.empty
      : Stream.range(0, count - 1).pipe(
          Stream.map((index) => countingItem(index, payload?.size)),
          Stream.rechunk(1),
        );
  if (payload?.then === "fail") items = Stream.concat(items, Stream.fail(payload.error));
  if (payload?.then === "die") items = Stream.concat(items, Stream.die(payload.defect));
  if (payload?.then === "never") items = Stream.concat(items, Stream.never);
  return items;
};

// Kept in step with ../../examples/interop_server.rs.
const stats = { produced: 0, live: 0 };

const producedStream = (payload) => {
  stats.produced = 0;
  stats.live += 1;
  return Stream.range(0, payload.count - 1).pipe(
    Stream.rechunk(1),
    Stream.tap(() => Effect.sync(() => (stats.produced += 1))),
    Stream.ensuring(Effect.sync(() => (stats.live -= 1))),
  );
};

/** `revoke` is what `test.revoke` calls: the server's session is invalidated. */
export const makeHandlers = (revoke) =>
  group.toLayer({
    "test.echo": (payload, { headers }) =>
      Effect.succeed({
        payload: payload?.value ?? null,
        headers: Object.fromEntries(
          (payload?.headerNames ?? []).map((name) => [name, headers[name] ?? null]),
        ),
      }),
    "test.void": () => Effect.void,
    "test.fail": (payload) => Effect.fail(payload?.error ?? null),
    "test.die": (payload) => Effect.die(payload?.defect ?? null),
    "test.dieError": (payload) => Effect.die(new Error(payload?.message ?? "boom")),
    "test.throw": (payload) => {
      throw new Error(payload?.message ?? "boom");
    },
    "test.never": () => Effect.never,
    "test.revoke": () =>
      Effect.sync(() => {
        revoke();
        return null;
      }),
    "test.stats": () => Effect.sync(() => ({ ...stats })),
    "test.produce": producedStream,
    "test.chunks": (payload) => Stream.fromArrays(...(payload?.chunks ?? [])),
    ...Object.fromEntries(COUNTING_STREAMS.map((tag) => [tag, countingStream])),
  });
