// Writes tests/command_output/scenarios.json: what upstream's own
// `CommandOutputHub` sends its subscribers, step by step. Its event sink and
// projection store are stand-ins that the steps feed. tests/it/command_output.rs
// takes talia through the same steps.
//
//   . scripts/upstream-env.sh
//   node crates/talia-thread-stream/upstream/make-command-output-fixtures.mjs
//
// The steps of a scenario run on upstream's real clock, with a pause after
// each, so that its frames are complete before the next one.
import { createHash } from "node:crypto";
import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

import { Effect, Layer, server, upstreamModule } from "../../talia-store/upstream/lib.mjs";

const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const out = NodePath.join(here, "../tests/command_output/scenarios.json");
const requireFromServer = createRequire(NodePath.join(server, "package.json"));
const importPackage = (name) =>
  import(NodeURL.pathToFileURL(requireFromServer.resolve(name)).href);

const Fiber = await importPackage("effect/Fiber");
const PubSub = await importPackage("effect/PubSub");
const Schema = await importPackage("effect/Schema");
const Stream = await importPackage("effect/Stream");
const contracts = await upstreamModule("../../packages/contracts/src/orchestrationV2.ts");
const Hub = await upstreamModule("src/orchestration-v2/CommandOutputHub.ts");
const EventSink = await upstreamModule("src/orchestration-v2/EventSink.ts");
const ProjectionStore = await upstreamModule("src/orchestration-v2/ProjectionStore.ts");

const decodeItem = Schema.decodeUnknownSync(Schema.toCodecJson(contracts.OrchestrationV2TurnItem));
const threadId = "thread:output";
const esc = "\u001b";
const text = (parts) => parts.map(([part, times]) => part.repeat(times)).join("");
const kept = (value) =>
  value.length <= 500
    ? value
    : { units: value.length, sha256: createHash("sha256").update(value).digest("hex") };

/** A command row as it is stored. */
const command = (id, { status = "running", output, driver, startedAt } = {}) => ({
  id,
  threadId,
  runId: null,
  nodeId: null,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: driver ? { driver, nativeId: id, strength: "strong" } : null,
  parentItemId: null,
  ordinal: 1,
  status,
  title: null,
  startedAt: startedAt ?? "2026-12-20T10:00:00.000Z",
  completedAt: status === "running" ? null : "2026-12-20T10:00:05.000Z",
  updatedAt: "2026-12-20T10:00:05.000Z",
  type: "command_execution",
  input: "make",
  ...(output === undefined ? {} : { output }),
});
const note = (id) => ({
  id,
  threadId,
  runId: null,
  nodeId: null,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal: 2,
  status: "completed",
  title: null,
  startedAt: "2026-12-20T10:00:00.000Z",
  completedAt: "2026-12-20T10:00:05.000Z",
  updatedAt: "2026-12-20T10:00:05.000Z",
  type: "reasoning",
  text: "thinking",
  streaming: false,
});

// A row whose output is too long to write out: `output` repeats a text into it.
// Steps: put (store a row), update (store and announce it), append, finish,
// subscribe (a viewer, by name) and read (`withLiveOutput` of a stored row).
const put = (item) => ({ step: "put", item });
const update = (item) => ({ step: "update", item });
const append = (id, chunk, extra = {}) => ({ step: "append", id, chunk: [[chunk, 1]], ...extra });
const flood = (id, parts, extra = {}) => ({ step: "append", id, chunk: parts, ...extra });
const finish = (id) => ({ step: "finish", id });
const subscribe = (viewer, id) => ({ step: "subscribe", viewer, id });
const read = (id) => ({ step: "read", id });
const done = (id, output, extra = {}) =>
  update(command(id, { status: "completed", output, ...extra }));

const scenarios = {
  settled: [
    put(command("a", { status: "completed", output: "parity" })),
    subscribe("v", "a"),
    read("a"),
  ],
  "settled with escapes": [
    put(command("a", { status: "failed", output: `10%\r50%\r100%\n${esc}[31mred${esc}[0m\tend\n` })),
    subscribe("v", "a"),
  ],
  "settled with a long output": [
    { ...put(command("a", { status: "completed" })), output: [["line of output\n", 20000]] },
    subscribe("v", "a"),
  ],
  "settled with no output and no tail": [
    put(command("a", { status: "completed" })),
    subscribe("v", "a"),
  ],
  "not a command": [put(note("a")), subscribe("v", "a"), subscribe("w", "missing")],
  "from empty to settled": [
    put(command("a")),
    subscribe("v", "a"),
    append("a", "compiling\n"),
    append("a", `${esc}[32mok`),
    append("a", ""),
    append("a", "\nwarnings: 2\r"),
    read("a"),
    finish("a"),
    done("a", "compiling\nok\nwarnings: 2\n"),
    read("a"),
  ],
  "subscribing late": [
    put(command("a")),
    append("a", `one\ntwo\n${esc}7${esc}[1;33mthree`),
    subscribe("v", "a"),
    append("a", " four"),
    subscribe("w", "a"),
    append("a", `${esc}8!\n`),
    done("a", "one\ntwo\n"),
  ],
  "a viewer that falls behind": [
    put(command("a")),
    subscribe("v", "a"),
    flood("a", [["0123456789\n", 2000]]),
    append("a", "after\n"),
    flood("a", [["x", 16384]]),
    flood("a", [["y", 16385]]),
    flood("a", [["long line of text\n", 8000]]),
  ],
  "replacing the output": [
    put(command("a")),
    subscribe("v", "a"),
    append("a", "abc\n"),
    append("a", "xyz", { replace: true }),
    append("a", "w"),
  ],
  "an agent that reports snapshots": [
    put(command("a", { output: "one\n" })),
    subscribe("v", "a"),
    update(command("a", { output: "one\ntwo\n" })),
    update(command("a", { output: "one\ntwo\n" })),
    update(command("a")),
    update(note("b")),
    read("a"),
    done("a", "one\ntwo\nthree\n"),
  ],
  "settled without output keeps the tail": [
    put(command("a")),
    subscribe("v", "a"),
    append("a", `built\r\n${esc}[2mall${esc}[0m`),
    finish("a"),
    update(command("a", { status: "completed" })),
  ],
  "a finished tail": [
    put(command("a")),
    append("a", "partial"),
    finish("a"),
    finish("a"),
    read("a"),
    subscribe("v", "a"),
    append("a", "new tail"),
    read("a"),
  ],
  "too many finished tails": [
    put(command("a")),
    append("a", "first"),
    finish("a"),
    ...Array.from({ length: 16 }, (_, n) => [append(`f${n}`, "x"), finish(`f${n}`)]).flat(),
    read("a"),
    subscribe("v", "a"),
  ],
  "too many running commands": [
    put(command("a")),
    append("a", "first\n"),
    subscribe("v", "a"),
    ...Array.from({ length: 64 }, (_, n) => append(`f${n}`, "x")),
    read("a"),
    append("a", "again\n"),
  ],
  "an early Claude result": [
    put(
      command("a", {
        status: "completed",
        driver: "claudeAgent",
        startedAt: "2026-10-07T23:59:59.999Z",
        output: '{"stdout":"out","stderr":"err","interrupted":false}',
      }),
    ),
    subscribe("v", "a"),
    put(
      command("b", {
        status: "completed",
        driver: "claudeAgent",
        startedAt: "2026-10-08T00:00:00.000Z",
        output: '{"stdout":"out","stderr":"","interrupted":false}',
      }),
    ),
    subscribe("w", "b"),
    put(
      command("c", {
        status: "completed",
        driver: "codex",
        startedAt: "2026-10-01T00:00:00.000Z",
        output: '{"stdout":"out","stderr":"","interrupted":false}',
      }),
    ),
    subscribe("x", "c"),
    put(
      command("d", {
        status: "completed",
        driver: "claudeAgent",
        startedAt: "2026-10-01T00:00:00.000Z",
        output: ' {"stdout":"only out","stderr":" \\n","interrupted":true,"more":1}',
      }),
    ),
    subscribe("y", "d"),
    put(
      command("e", {
        status: "completed",
        driver: "claudeAgent",
        startedAt: "2026-10-01T00:00:00.000Z",
        output: '{"stdout":1}',
      }),
    ),
    subscribe("z", "e"),
  ],
};

const run = (name, steps) =>
  Effect.gen(function* () {
    const rows = new Map();
    const events = yield* PubSub.unbounded();
    let sequence = 0;
    const layer = Hub.layer.pipe(
      Layer.provide(
        Layer.mergeAll(
          Layer.mock(EventSink.EventSinkV2)({
            latestSequence: () => Effect.sync(() => sequence),
            stream: () => Stream.fromPubSub(events),
          }),
          Layer.mock(ProjectionStore.ProjectionStoreV2)({
            getTurnItem: ({ itemId }) => Effect.sync(() => rows.get(itemId) ?? null),
          }),
        ),
      ),
    );
    return yield* Effect.gen(function* () {
      const hub = yield* Hub.CommandOutputHub;
      const viewers = [];
      let frames = {};
      const taken = [];
      for (const step of steps) {
        if (step.step === "put" || step.step === "update") {
          const long = step.output === undefined ? {} : { output: text(step.output) };
          const item = decodeItem({ ...step.item, ...long });
          rows.set(item.id, item);
          if (step.step === "update") {
            sequence += 1;
            yield* PubSub.publish(events, {
              sequence,
              event: { type: "turn-item.updated", payload: item },
            });
          }
        } else if (step.step === "append") {
          yield* hub.append({
            threadId,
            itemId: step.id,
            chunk: text(step.chunk),
            ...(step.replace === undefined ? {} : { replace: step.replace }),
          });
        } else if (step.step === "finish") {
          yield* hub.finish({ threadId, itemId: step.id });
        } else if (step.step === "subscribe") {
          const seen = (frame) => (frames[step.viewer] ??= []).push(frame);
          viewers.push(
            yield* hub.subscribe({ threadId, itemId: step.id }).pipe(
              Stream.runForEach((frame) =>
                Effect.sync(() => seen({ ...frame, text: kept(frame.text) })),
              ),
              Effect.andThen(Effect.sync(() => seen("end"))),
              Effect.catch((error) =>
                Effect.sync(() =>
                  seen({ error: { _tag: error._tag, threadId: error.threadId, message: error.message } }),
                ),
              ),
              Effect.forkChild,
            ),
          );
        }
        let output;
        if (step.step === "read") {
          const item = yield* hub.withLiveOutput(rows.get(step.id));
          output = item.output === undefined ? null : kept(item.output);
        }
        // Longer than the wait after a viewer fell behind.
        if (step.step !== "put") yield* Effect.sleep("650 millis");
        taken.push({ ...step, frames, ...(step.step === "read" ? { output } : {}) });
        frames = {};
      }
      yield* Effect.forEach(viewers, Fiber.interrupt, { discard: true });
      return { name, steps: taken };
    }).pipe(Effect.provide(layer), Effect.scoped);
  });

const recorded = await Effect.runPromise(
  Effect.forEach(Object.entries(scenarios), ([name, steps]) => run(name, steps), {
    concurrency: "unbounded",
  }),
);
NodeFS.mkdirSync(NodePath.dirname(out), { recursive: true });
NodeFS.writeFileSync(out, `${JSON.stringify(recorded, null, 1)}\n`);
console.log(`${recorded.length} scenarios, ${NodeFS.statSync(out).size} bytes`);
