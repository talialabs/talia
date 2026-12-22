// The batches upstream's `terminalOutputStream` hands a client, and after how
// long, under a test clock. Output is pushed while nobody reads, or one event
// at a time under a waiting read: what a read takes of several events pushed
// under it is the scheduler's choice. Run by regenerate.sh, on stdin, in
// upstream's apps/server.
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";
import { terminalOutputStream } from "./src/terminal/OutputProtocol.ts";

let seed = 11;
const random = (below) => {
  seed = (seed * 48271) % 2147483647;
  return seed % below;
};

// An event is written down as its type, terminal, sequence and the runs of its
// text: `[["a", 3], ["b", 1]]` for "aaab".
const sizes = [0, 1, 3, 40, 200, 5_000, 30_000, 70_000];
const makeEvent = (sequence) => {
  const types = ["output", "output", "output", "output", "output", "activity", "error", "cleared", "snapshot"];
  const type = types[random(types.length)];
  return {
    type,
    terminal: random(6) === 0 ? "b" : "a",
    sequence,
    text: [["abcdefg"[random(7)], sizes[random(type === "activity" ? 4 : sizes.length)]]],
  };
};
const full = ({ type, terminal, sequence, text }) => {
  const data = text.map(([c, n]) => c.repeat(n)).join("");
  const base = { type, threadId: "t", terminalId: terminal, sequence };
  if (type === "output") return { ...base, data };
  if (type === "error") return { ...base, message: data };
  if (type === "activity") return { ...base, label: data, hasRunningSubprocess: true };
  if (type === "cleared") return { ...base, pendingControlSequence: data };
  const snapshot = {
    threadId: "t", terminalId: terminal, history: data, cwd: "/w", worktreePath: null,
    label: "Terminal 1", sessionGeneration: "g",
  };
  return { type, snapshot };
};
const runs = (data) => {
  const found = [];
  for (const c of data) {
    if (found.at(-1)?.[0] === c) found.at(-1)[1] += 1;
    else found.push([c, 1]);
  }
  return found;
};
const written = (event) =>
  event.type === "snapshot"
    ? [event.type, event.snapshot.terminalId, null, runs(event.snapshot.history)]
    : [
        event.type,
        event.terminalId,
        event.sequence,
        runs(event.data ?? event.message ?? event.label ?? event.pendingControlSequence),
      ];

const settle = Effect.gen(function* () {
  for (let turn = 0; turn < 50; turn += 1) yield* Effect.yieldNow;
});

const RESYNC = { type: "snapshot", terminal: "a", sequence: 0, text: [["r", 9]] };

const scenario = (steps, limit) =>
  Effect.gen(function* () {
    let listener;
    const subscribe = (first) => (next, registerCleanup) =>
      Effect.gen(function* () {
        listener = next;
        registerCleanup(() => {});
        if (first) yield* next(first);
        return () => {};
      });
    const stream = terminalOutputStream(subscribe(null), subscribe(full(RESYNC)), limit);
    const pull = yield* Stream.toPull(stream);
    const read = pull.pipe(
      Effect.map((batch) => batch.map(written)),
      Effect.forkChild,
    );
    // The batch and the milliseconds it took, or null when none came.
    const finish = (fiber) =>
      Effect.gen(function* () {
        for (let waited = 0; waited <= 20; waited += 1) {
          yield* settle;
          const done = fiber.pollUnsafe();
          if (done) return [waited, done.value];
          yield* TestClock.adjust(1);
        }
        yield* Fiber.interrupt(fiber);
        return null;
      });
    const seen = [];
    for (const step of steps) {
      if (step.push) {
        yield* Effect.forEach(step.push, (event) => listener(full(event)), { discard: true });
        seen.push(null);
      } else if (step.advance) {
        yield* TestClock.adjust(step.advance);
        seen.push(null);
      } else if (step.wait) {
        const fiber = yield* read;
        yield* settle;
        const early = fiber.pollUnsafe();
        yield* listener(full(step.wait));
        seen.push(early ? [0, early.value] : yield* finish(fiber));
      } else {
        seen.push(yield* finish(yield* read));
      }
    }
    return { limit, steps, seen };
  }).pipe(Effect.scoped, Effect.provide(TestClock.layer()));

const cases = [];
for (let index = 0; index < 120; index += 1) {
  let sequence = 0;
  const next = () => {
    sequence += 1;
    return makeEvent(sequence);
  };
  // The stream subscribes at its first read, so that read comes first.
  const steps = [{ wait: next() }];
  for (let step = 3 + random(14); step > 0; step -= 1) {
    const kind = random(7);
    if (kind === 0) steps.push({ advance: [1, 5, 9, 10, 11, 25][random(6)] });
    else if (kind === 1) steps.push({ wait: next() });
    else if (kind <= 3) {
      const push = [];
      for (let event = 1 + random(random(4) === 0 ? 12 : 3); event > 0; event -= 1) {
        push.push(next());
      }
      steps.push({ push });
    } else steps.push({ pull: true });
  }
  const limit = random(3) === 0 ? 20_000 + random(100_000) : 8 * 1024 * 1024;
  cases.push(await Effect.runPromise(scenario(steps, limit)));
}
process.stdout.write(`${JSON.stringify(cases)}\n`);
