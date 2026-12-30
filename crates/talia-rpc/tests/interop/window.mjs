// Records upstream's `withOutputWindow` for terminals over a clock that the
// script moves. A stream with chunks without end stands behind it, and does
// what Effect's RpcServer does: it sends the next one after each `Ack` it gets.
import { writeFileSync } from "node:fs";

import * as Effect from "effect/Effect";
import * as TestClock from "effect/testing/TestClock";

import { withOutputWindow } from "newer:OutputProtocol.ts";

const text = (size) => "x".repeat(size);
const output = (size) => ({ type: "output", threadId: "t", terminalId: "d", data: text(size) });
const accents = "é".repeat(10_000);

/** `chunks` go round; `steps` are `[milliseconds, acks]`. */
const cases = [];
const add = (name, chunks, steps, { tag = "terminal.attach", ackWindow = 1 } = {}) =>
  cases.push({ name, tag, ackWindow, chunks, steps });
const times = (count, step) => Array.from({ length: count }, () => step);

for (const ackWindow of [1, 4]) {
  for (const tag of ["terminal.attach", "terminal.observe"]) {
    for (const size of [1, 20_000, 70_000]) {
      add(`${tag}, ${size} bytes, ackWindow ${ackWindow}`, [[output(size)]], times(12, [40, 1]), {
        tag,
        ackWindow,
      });
    }
  }
}
// Upstream's `queuedSize`, by event type.
for (const item of [
  { type: "output", threadId: "t", terminalId: "d", data: accents },
  { type: "error", message: accents },
  { type: "activity", label: accents },
  { type: "cleared", pendingControlSequence: accents },
  {
    type: "snapshot",
    snapshot: {
      threadId: "t",
      terminalId: "d",
      history: accents,
      cwd: "/",
      worktreePath: null,
      label: "l",
      sessionGeneration: "g",
    },
  },
  { type: "started", snapshot: { history: accents } },
  { type: "restarted", snapshot: { cwd: accents } },
  { type: "closed", threadId: accents, terminalId: "d" },
  { type: "exited", note: accents },
]) {
  add(`charge: ${item.type}`, [[item]], [[1000, 1], [1000, 1]]);
}
add("charge: several events in a chunk", [Array.from({ length: 40 }, () => output(100))], [
  [1000, 1],
  [1000, 1],
]);
// Lines: near, distant, slow, one that changes, and pauses.
for (const delay of [0, 0.25, 1, 10, 50, 150, 400]) {
  add(`all acked after ${delay} ms`, [[output(32_768)]], times(12, [delay, "all"]));
  add(`one ack every ${delay} ms`, [[output(32_768)], [output(500)]], times(40, [delay, 1]));
}
add("the line gets slow, then fast", [[output(32_768)]], [
  ...times(6, [10, "all"]),
  ...times(3, [1000, "all"]),
  ...times(6, [10, "all"]),
]);
add("more acks than chunks", [[output(32_768)]], [...times(4, [10, "all"]), [10, 500], [200, 1]]);

const run = ({ tag, ackWindow, chunks, steps }) =>
  Effect.gen(function* () {
    let sent = 0;
    let acked = 0;
    let write;
    let open = true;
    let turns = 0;
    const protocol = withOutputWindow(
      {
        clientIds: Effect.succeed(new Set([0])),
        run: (receive) =>
          Effect.sync(() => {
            write = receive;
          }),
        send: () => Effect.void,
      },
      { ackWindow },
    );
    yield* protocol.run((_, message) =>
      Effect.sync(() => {
        if (message._tag === "Ack") open = true;
      }),
    );
    yield* write(0, { _tag: "Request", id: "0", tag, payload: null, headers: [] });
    const flow = Effect.gen(function* () {
      const before = sent;
      while (open) {
        if (++turns > 100_000) throw new Error("the window never fills");
        open = false;
        const values = chunks[sent % chunks.length];
        sent += 1;
        yield* protocol.send(0, { _tag: "Chunk", requestId: "0", values });
      }
      return sent - before;
    });
    const released = [yield* flow];
    for (const [delay, acks] of steps) {
      yield* TestClock.adjust(delay);
      const count = acks === "all" ? sent - acked : acks;
      let step = 0;
      for (let index = 0; index < count; index += 1) {
        acked = Math.min(acked + 1, sent);
        yield* write(0, { _tag: "Ack", requestId: "0" });
        step += yield* flow;
      }
      released.push(step);
    }
    return released;
  }).pipe(Effect.provide(TestClock.layer()));

const recorded = [];
for (const entry of cases) {
  const released = await Effect.runPromise(run(entry));
  // Long texts as `{ "$repeat": [unit, count] }`, which the test expands.
  const chunks = JSON.parse(JSON.stringify(entry.chunks), (_, value) =>
    typeof value === "string" && value.length >= 100
      ? { $repeat: [value[0], value.length] }
      : value,
  );
  recorded.push({ ...entry, chunks, released });
}
writeFileSync(
  new URL("../fixtures/window.json", import.meta.url),
  `${JSON.stringify(
    {
      about: "Made by ../interop/window.sh: chunks that upstream's output window let through.",
      upstreamCommit: process.env.WINDOW_COMMIT,
      cases: recorded,
    },
    null,
    1,
  )}\n`,
);
console.log(`${recorded.length} cases`);
