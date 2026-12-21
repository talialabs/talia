// Upstream's own RPC client (effect's RpcClient over its WebSocket, with the
// frame-part joining upstream's session adds) against a server with the toy
// methods. run-live.sh runs it against upstream's route and against talia's,
// and the two reports must be the same.
//
//   node --import ./register.mjs client.mjs <port> [extra query]
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Latch from "effect/Latch";
import * as Layer from "effect/Layer";
import * as Schedule from "effect/Schedule";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import { Rpc, RpcClient, RpcSerialization } from "effect/rpc";
import * as Socket from "effect/socket/Socket";

import { joinSocketFrameParts } from "upstream:packages/shared/src/socketFrameParts.ts";

import { group } from "./toy.mjs";

const [port, query = ""] = process.argv.slice(2);
const url = `ws://127.0.0.1:${port}/ws?orchestrationProtocol=2${query}`;

// A method neither server has.
const clientGroup = group.add(
  Rpc.make("test.unregistered", { success: Schema.Unknown, error: Schema.Unknown }),
);

const connect = (protocolOptions = { retryTransientErrors: false, retryPolicy: Schedule.recurs(0) }) =>
  Effect.gen(function* () {
    const socket = Layer.effect(
      Socket.Socket,
      Effect.map(Effect.service(Socket.Socket), joinSocketFrameParts),
    ).pipe(
      Layer.provide(Socket.layerWebSocket(url)),
      Layer.provide(Socket.layerWebSocketConstructorGlobal),
    );
    const protocol = RpcClient.layerProtocolSocket(protocolOptions).pipe(
      Layer.provide(Layer.mergeAll(socket, RpcSerialization.layerJson)),
    );
    const context = yield* Layer.build(protocol);
    return yield* RpcClient.make(clientGroup).pipe(Effect.provide(context));
  });

const describe = (value) => {
  if (value instanceof Error) return { name: value.name, message: value.message };
  if (typeof value === "string" && value.length > 100) {
    return { length: value.length, start: value.slice(0, 20), end: value.slice(-20) };
  }
  return value;
};

/** How a call ended, as the client saw it. */
const outcome = (effect) =>
  Effect.map(Effect.exit(effect), (exit) => {
    if (Exit.isSuccess(exit)) return { success: describe(exit.value) };
    return {
      failure: exit.cause.reasons.map((reason) => {
        if (reason._tag === "Die") return { die: describe(reason.defect) };
        if (reason._tag === "Interrupt") return { interrupt: true };
        const error = reason.error;
        return error?._tag === "RpcClientError"
          ? { clientError: error.reason._tag }
          : { fail: error };
      }),
    };
  });

const report = {};
const check = (condition, message, detail) => {
  if (!condition) throw new Error(`check failed: ${message}: ${JSON.stringify(detail)}`);
};

/** Waits for the server to say `wanted` of its stats. */
const statsWhen = (client, wanted) =>
  Effect.gen(function* () {
    for (let attempt = 0; attempt < 200; attempt++) {
      const stats = yield* client["test.stats"]({});
      if (wanted(stats)) return stats;
      yield* Effect.sleep("10 millis");
    }
    return yield* client["test.stats"]({});
  });

const program = Effect.gen(function* () {
  const client = yield* connect();
  const echo = (value, options) => client["test.echo"]({ value, headerNames: ["x-live"] }, options);

  report.unary = yield* outcome(echo({ a: [1, "é€😀", null, 1.5e300] }));
  report.void = yield* outcome(client["test.void"](null));
  report.headers = yield* outcome(echo(1, { headers: { "x-live": "yes" } }));
  report.typedError = yield* outcome(
    client["test.fail"]({ error: { _tag: "ToyError", message: "expected" } }),
  );
  report.defect = yield* outcome(client["test.die"]({ defect: { deep: ["boom"] } }));
  report.defectError = yield* outcome(client["test.dieError"]({ message: "bad" }));
  report.thrown = yield* outcome(client["test.throw"]({ message: "thrown" }));
  report.unknownMethod = yield* outcome(client["test.unregistered"]());
  report.large = yield* outcome(
    Effect.map(echo("é€😀x".repeat(40_000)), (result) => result.payload),
  );
  report.concurrent = yield* Effect.map(
    Effect.all(
      Array.from({ length: 200 }, (_, index) => echo(index)),
      { concurrency: "unbounded" },
    ),
    (results) => results.every((result, index) => result.payload === index),
  );

  const collected = (stream) => Effect.map(Stream.runCollect(stream), (items) => [...items]);
  report.chunks = yield* outcome(collected(client["test.chunks"]({ chunks: [[1, 2, 3], [4], [5, 6]] })));
  report.emptyStream = yield* outcome(collected(client["test.count"]({ count: 0 })));
  report.fastReader = yield* outcome(
    Effect.map(collected(client["test.produce"]({ count: 500 })), (items) => ({
      count: items.length,
      ordered: items.every((item, index) => item === index),
    })),
  );
  report.windowedStream = yield* outcome(
    Effect.map(collected(client["orchestration.subscribeThread"]({ count: 100 })), (items) => items.length),
  );
  report.byteWindowedStream = yield* outcome(
    Effect.map(collected(client["terminal.attach"]({ count: 40, size: 9_000 })), (items) => items.length),
  );

  // A reader that stops taking: how far does the server go?
  const resume = yield* Latch.make();
  let taken = 0;
  const slow = yield* client["test.produce"]({ count: 200 }).pipe(
    Stream.runForEach(() =>
      Effect.suspend(() => {
        taken += 1;
        return taken === 5 ? resume.await : Effect.void;
      }),
    ),
    Effect.forkChild,
  );
  yield* Effect.sleep("500 millis");
  const held = yield* client["test.stats"]({});
  // This client acks every chunk, so with `ackWindow=4` each of its acks
  // stands for four and it lets the server further ahead.
  check(held.produced > 5 && held.produced < 150 && held.live === 1, "the stream waits", held);
  // With more than one chunk to an ack, how far ahead it gets also depends on
  // which of the next ack and the next chunk comes first, on either server.
  report.slowReaderHeld = query.includes("ackWindow") ? held.live : held;
  resume.openUnsafe();
  yield* Fiber.join(slow);
  report.slowReader = { taken, stats: yield* statsWhen(client, (stats) => stats.live === 0) };

  report.streamFailure = yield* outcome(
    collected(client["test.count"]({ count: 3, then: "fail", error: { _tag: "ToyError" } })),
  );
  report.streamDefect = yield* outcome(
    collected(client["test.count"]({ count: 3, then: "die", defect: "stream defect" })),
  );

  // Interrupting: by taking only some, and by interrupting a waiting fiber.
  report.takeSome = yield* outcome(
    collected(client["test.produce"]({ count: 1_000_000 }).pipe(Stream.take(5))),
  );
  const interrupted = yield* statsWhen(client, (stats) => stats.live === 0);
  check(interrupted.live === 0 && interrupted.produced < 100, "interrupt stops it", interrupted);
  // How many were pulled before the Interrupt arrived is a race on either side.
  report.afterTake = interrupted.live;
  const waiting = yield* client["test.never"]({}).pipe(Effect.forkChild);
  yield* Effect.sleep("50 millis");
  yield* Fiber.interrupt(waiting);
  report.interruptedCall = yield* outcome(echo("after interrupt"));

  // Another client leaves with a stream unread.
  yield* Effect.scoped(
    Effect.gen(function* () {
      const other = yield* connect();
      yield* other["test.produce"]({ count: 1_000_000 }).pipe(
        Stream.runForEach(() => Effect.never),
        Effect.forkScoped,
      );
      const stats = yield* statsWhen(client, (stats) => stats.live === 1);
      check(stats.live === 1, "the other client's stream runs", stats);
    }),
  );
  const left = yield* statsWhen(client, (stats) => stats.live === 0);
  check(left.live === 0, "leaving stops its streams", left);
  report.afterDisconnect = left.live;

  // The server closes the socket (a revoked session); the client reconnects.
  const durable = yield* connect({ retryTransientErrors: true });
  report.beforeReconnect = yield* outcome(durable["test.echo"]({ value: 1 }));
  const pending = yield* outcome(durable["test.never"]({})).pipe(Effect.forkChild);
  yield* Effect.sleep("50 millis");
  report.revoke = yield* outcome(durable["test.revoke"]({}));
  report.pendingAtClose = yield* Fiber.join(pending).pipe(
    Effect.timeoutOrElse({ duration: "3 seconds", orElse: () => Effect.succeed("still pending") }),
  );
  report.afterReconnect = yield* durable["test.echo"]({ value: 2 }).pipe(
    Effect.retry({ schedule: Schedule.spaced("50 millis"), times: 100 }),
    outcome,
  );
  check("success" in report.afterReconnect, "reconnected", report.afterReconnect);

  // The first connection was not touched by any of it.
  report.stillOpen = yield* outcome(echo("end"));
});

Effect.runPromise(Effect.scoped(program)).then(
  () => {
    console.log(JSON.stringify(report, null, 1));
    process.exit(0);
  },
  (error) => {
    console.error(error);
    console.error(JSON.stringify(report, null, 1));
    process.exit(1);
  },
);
