// How upstream's effect worker ends an attempt: every effect type, attempts
// 1 to 7, for a success, plain failures and the special ones. The outbox and the
// executor are fakes that record and answer. Run by regenerate.sh, on stdin, in
// upstream's apps/server.
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";
import * as Option from "effect/Option";
import * as TestClock from "effect/testing/TestClock";
import * as Fiber from "effect/Fiber";
import * as EffectOutbox from "./src/orchestration-v2/EffectOutbox.ts";
import * as EffectWorker from "./src/orchestration-v2/EffectWorker.ts";

const interruptTexts = [
  "Turn x Is Not Active.",
  "Hard teardown is already in progress",
  "treating as already interrupted",
  "treating as already stopped",
];

const session = { providerSessionId: "s" };
const turn = { ...session, providerThreadId: "pt", providerTurnId: "u" };
const requests = [
  { type: "provider-runtime.continue", sourceRunId: "r" },
  { type: "provider-session.detach", ...session },
  { type: "provider-session.detach", ...session, handoffRunId: "r" },
  { type: "provider-session.apply-thread-title", title: "T" },
  { type: "provider-turn.start", runId: "r" },
  { type: "provider-turn.interrupt", ...turn },
  { type: "provider-turn.steer", ...turn, messageId: "m" },
  { type: "provider-turn.restart", ...turn, interruptedAttemptId: "a", runId: "r" },
  { type: "runtime-request.respond", ...session, requestId: "q" },
  { type: "checkpoint.capture", runId: "r", scopeId: "c" },
  { type: "terminal.cleanup" },
  { type: "thread-title.generate", kind: { type: "regenerate" } },
  { type: "delegated-tasks.stop" },
];

const attempt = (request, attemptCount, outcome) =>
  Effect.gen(function* () {
    const calls = [];
    const record = (ending) => (input) =>
      Effect.sync(() => {
        calls.push({ ending, delayMs: input.delayMs, error: input.error });
        return true;
      });
    const effect = {
      id: "e",
      commandId: "c",
      threadId: "t",
      request,
      status: "running",
      attemptCount,
      availableAt: "1970-01-01T00:00:00.000Z",
      createdAt: "1970-01-01T00:00:00.000Z",
    };
    let willRetry;
    const outbox = Layer.succeed(EffectOutbox.EffectOutboxV2, {
      claimNext: () => Effect.succeed(Option.some(effect)),
      get: () => Effect.succeed(Option.some(effect)),
      awaitCancellation: () => Effect.never,
      clearCancellation: () => Effect.void,
      succeed: record("succeed"),
      fail: record("fail"),
      retry: record("retry"),
    });
    const executor = Layer.succeed(EffectWorker.OrchestrationEffectExecutorV2, {
      execute: (_effect, options) => {
        willRetry = options.willRetry;
        if (outcome.type === "success") return Effect.void;
        if (outcome.type === "hang") return Effect.never;
        return Effect.fail(
          new EffectWorker.OrchestrationEffectExecutionError({
            effectId: "e",
            effectType: request.type,
            cause: outcome.message,
          }),
        );
      },
    });
    yield* Effect.gen(function* () {
      const worker = yield* EffectWorker.OrchestrationEffectWorkerV2;
      const running = yield* Effect.forkChild(worker.runOnce());
      if (outcome.type === "hang") yield* TestClock.adjust("30 seconds");
      yield* Fiber.join(running);
    }).pipe(
      Effect.provide(EffectWorker.layer.pipe(Layer.provide(Layer.merge(outbox, executor)))),
    );
    if (calls.length !== 1) throw new Error(`${calls.length} settlements`);
    const [{ ending, delayMs, error }] = calls;
    const timedOut = error?.match(/Timed out after [^\n"]*?\./)?.[0];
    return { request, attempt: attemptCount, outcome, willRetry, ending, delayMs, timedOut };
  });

const cases = [];
const run = (...input) => attempt(...input).pipe(Effect.map((done) => cases.push(done)));
const program = Effect.gen(function* () {
  for (const request of requests) {
    yield* run(request, 1, { type: "success" });
    for (let count = 1; count <= 7; count++) {
      yield* run(request, count, { type: "failure", message: "boom" });
    }
    for (const message of interruptTexts) {
      yield* run(request, 1, { type: "failure", message });
      yield* run(request, 5, { type: "failure", message });
    }
  }
  for (const count of [10, 40]) {
    yield* run({ type: "provider-turn.start", runId: "r" }, count, {
      type: "failure",
      message: "boom",
    });
  }
  yield* run({ type: "delegated-tasks.stop" }, 1, { type: "hang" });
});
await Effect.runPromise(
  program.pipe(Effect.provide(Layer.merge(TestClock.layer(), Logger.layer([])))),
);
console.log(`[\n${cases.map((one) => `  ${JSON.stringify(one)}`).join(",\n")}\n]`);
