// Runs upstream's OrchestrationEffectExecutorV2, with its own
// ProviderTurnControlService and RuntimeRequestService, over scenarios.mjs.
// The services around them are fakes that note what they are asked.
import { appThread, at, scenarios } from "./scenarios.mjs";
import { contracts as C, core, dep, fake, server, v2 } from "./upstream.mjs";

const Clock = await dep("effect/Clock");
const Effect = await dep("effect/Effect");
const Fiber = await dep("effect/Fiber");
const Layer = await dep("effect/Layer");
const Option = await dep("effect/Option");
const { MinimumLogLevel } = await dep("effect/References");
const Queue = await dep("effect/Queue");
const Schema = await dep("effect/Schema");
const Stream = await dep("effect/Stream");
const TestClock = await dep("effect/testing/TestClock");
const Adapter = await core("ProviderAdapter");
const Worker = await v2("EffectWorker");
const Control = await v2("ProviderTurnControlService");
const Requests = await v2("RuntimeRequestService");
const { ThreadManagementService } = await v2("ThreadManagementService");
const { ProjectionStoreV2 } = await v2("ProjectionStore");
const { ProviderSessionManagerV2 } = await v2("ProviderSessionManager");
const { EventSinkV2 } = await v2("EventSink");
const { McpAppModelContext } = await server("mcpApps/McpAppModelContext");
const unused = [
  (await v2("RunFinalizationService")).RunFinalizationService,
  (await v2("CheckpointRollbackService")).CheckpointRollbackServiceV2,
  (await v2("ProviderTurnStartService")).ProviderTurnStartServiceV2,
  (await v2("ThreadTitleRegenerationService")).ThreadTitleRegenerationService,
  (await v2("ProjectionMaintenance")).ProjectionMaintenanceV2,
  (await server("serverSettings")).ServerSettingsService,
];

const LISTS = {
  attempts: C.OrchestrationV2RunAttempt,
  providerThreads: C.OrchestrationV2ProviderThread,
  providerTurns: C.OrchestrationV2ProviderTurn,
  runtimeRequests: C.OrchestrationV2RuntimeRequest,
};
const encode = (schema, value) =>
  JSON.parse(JSON.stringify(Schema.encodeSync(Schema.toCodecJson(schema))(value)));
const decode = (schema, value) => Schema.decodeUnknownSync(Schema.toCodecJson(schema))(value);
const plain = (value) => JSON.parse(JSON.stringify(value));

async function run(scenario) {
  const { request, agent = {}, live = true } = scenario;
  const calls = [];
  const commands = [];
  const records = { thread: decode(C.OrchestrationV2AppThread, scenario.records.thread) };
  for (const [list, schema] of Object.entries(LISTS))
    records[list] = (scenario.records[list] ?? []).map((row) => decode(schema, row));
  const listeners = [];
  let sequence = 7;

  // The agent's last events, as the run's own writer would store them.
  const end = ({ turn, attempt }) => {
    const types = [];
    const over = { status: "interrupted", completedAt: records.thread.createdAt };
    if (turn) {
      records.providerTurns = records.providerTurns.map((row) => ({ ...row, ...over }));
      types.push("provider-turn.updated");
    }
    if (attempt) {
      records.attempts = records.attempts.map((row) => ({ ...row, ...over }));
      types.push("run-attempt.updated");
    }
    for (const type of types) {
      sequence += 1;
      for (const listener of listeners)
        if (sequence > listener.after)
          Queue.offerUnsafe(listener.queue, { sequence, event: { type } });
    }
  };
  const ending = [...(scenario.ends ?? [])];

  const driver = "claudeAgent";
  const ids = { driver, providerThreadId: request.providerThreadId, providerTurnId: request.providerTurnId };
  const interruptFailure = (text) =>
    text === "timeout"
      ? new Adapter.ProviderAdapterInterruptTimeoutError({ ...ids, timeoutMs: 15_000 })
      : new Adapter.ProviderAdapterInterruptError({ ...ids, cause: new Error(text) });
  const session = {
    driver,
    interruptTurn: (input) =>
      Effect.suspend(() => {
        calls.push({
          call: "interruptTurn",
          providerThread: encode(C.OrchestrationV2ProviderThread, input.providerThread),
          providerTurnId: input.providerTurnId,
          requestRuntimeRestart: input.requestRuntimeRestart ?? false,
        });
        if (agent.interrupt !== undefined) return Effect.fail(interruptFailure(agent.interrupt));
        while (ending[0]?.at === 0) end(ending.shift());
        return Effect.void;
      }),
    respondToRuntimeRequest: (input) =>
      Effect.suspend(() => {
        calls.push({ call: "respond", ...plain(input) });
        return agent.respond === undefined
          ? Effect.void
          : Effect.fail(
              new Adapter.ProviderAdapterRuntimeRequestResponseError({
                driver,
                requestId: input.requestId,
                cause: new Error(agent.respond),
              }),
            );
      }),
    ...(agent.subagent === undefined
      ? {}
      : {
          stopSubagent: (input) =>
            Effect.suspend(() => {
              calls.push({
                call: "stopSubagent",
                providerThread: encode(C.OrchestrationV2ProviderThread, input.providerThread),
                nativeTaskId: input.nativeTaskId,
                requestedAt: plain(input.requestedAt),
              });
              if (typeof agent.subagent === "string")
                return Effect.fail(interruptFailure(agent.subagent));
              return Effect.succeed(agent.subagent ?? undefined);
            }),
        }),
  };

  const services = [
    [
      ThreadManagementService,
      {
        dispatch: (command) =>
          Effect.suspend(() => {
            commands.push(plain(command));
            return scenario.dispatchFails
              ? Effect.fail(new Error("the command was refused"))
              : Effect.void;
          }),
      },
    ],
    [
      ProjectionStoreV2,
      {
        // `ProjectionStore.ts:8728`, for one thread.
        getProviderControlContext: (_, target) =>
          Effect.sync(() => ({
            providerThread: records.providerThreads.find((r) => r.id === target.providerThreadId),
            providerTurn: records.providerTurns.find((r) => r.id === target.providerTurnId),
            attempt: records.attempts.find((r) => r.id === target.attemptId),
            message: undefined,
            run: undefined,
          })),
        getRuntimeRequest: (_, id) =>
          Effect.sync(() => records.runtimeRequests.find((r) => r.id === id)),
      },
    ],
    [
      ProviderSessionManagerV2,
      { get: () => Effect.sync(() => (live ? Option.some(session) : Option.none())) },
    ],
    [
      EventSinkV2,
      {
        latestSequence: () => Effect.sync(() => sequence),
        stream: ({ afterSequence }) =>
          Stream.unwrap(
            Effect.gen(function* () {
              const queue = yield* Queue.unbounded();
              listeners.push({ queue, after: afterSequence });
              return Stream.fromQueue(queue);
            }),
          ),
      },
    ],
    [McpAppModelContext, {}],
    ...unused.map((tag) => [tag, {}]),
  ];
  const fakes = Layer.mergeAll(
    ...services.map(([tag, methods]) => Layer.succeed(tag, fake(tag.key, methods))),
  );
  const layer = Worker.layerExecutor.pipe(
    Layer.provide(Layer.mergeAll(Control.layer, Requests.layer)),
    Layer.provide(fakes),
    Layer.provideMerge(TestClock.layer()),
  );
  const effect = {
    id: "effect:command:1:what",
    commandId: "command:1",
    threadId: records.thread.id,
    request,
    createdAt: at(7),
  };
  let took;
  const result = await Effect.runPromise(
    Effect.gen(function* () {
      const executor = yield* Worker.OrchestrationEffectExecutorV2;
      const fiber = yield* executor
        .execute(effect, { willRetry: scenario.willRetry ?? false })
        .pipe(
          Effect.result,
          Effect.tap(() => Effect.map(Clock.currentTimeMillis, (now) => (took = now))),
          Effect.forkChild({ startImmediately: true }),
        );
      for (let now = 0; now < 5000; now += 100) {
        yield* TestClock.adjust("100 millis");
        while (ending[0]?.at === now + 100) end(ending.shift());
        for (let turn = 0; turn < 20; turn++) yield* Effect.yieldNow;
      }
      return yield* Fiber.join(fiber);
    }).pipe(
      Effect.scoped,
      Effect.provide(layer),
      Effect.provideService(MinimumLogLevel, "None"),
    ),
  );
  // The sentence that says why, two levels down.
  const why = (error) => {
    const inner = error.cause;
    const text = (cause) => (cause instanceof Error ? cause.message : cause);
    return Requests.RuntimeRequestResponseExecutionError.prototype.isPrototypeOf(inner)
      ? inner.message
      : text(inner.cause ?? inner);
  };
  return {
    calls,
    commands,
    took,
    ...(result._tag === "Failure" ? { failed: why(result.failure) } : {}),
  };
}

export const record = async () => {
  const recorded = [];
  for (const { records, ...scenario } of scenarios) {
    const { thread: _, ...lists } = records;
    const upstream = await run({ records, ...scenario });
    recorded.push({ ...scenario, records: lists, upstream });
  }
  return { thread: appThread, scenarios: recorded };
};
