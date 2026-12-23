// Runs commands through upstream's own orchestrator and writes down what each
// decision read and what it produced. README.md describes the cases and the
// output. run.sh feeds this file to Node on stdin from upstream's server
// package.
//
// The orchestrator is built from the layers of upstream's story tests
// (`testkit/ProviderReplayHarness.ts`, `testkit/story/`): the real stores on an
// in-memory database, a stub for the agents, and no effect worker except in a
// `work` step.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeUrl from "node:url";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import {
  OrchestrationV2Command,
  OrchestrationV2DomainEvent,
  OrchestratorMcpCapabilitiesInput,
  OrchestratorMcpCapabilitiesResult,
  OrchestratorMcpDelegateTaskInput,
  OrchestratorMcpDelegateTaskResult,
  OrchestratorMcpTaskCancelInput,
  OrchestratorMcpTaskCancelResult,
  OrchestratorMcpTaskStatusInput,
} from "@t3tools/contracts";
import * as IdAllocator from "@t3tools/provider-core/server/IdAllocator";
import { ProviderAdapterTurnStartError } from "@t3tools/provider-core/server/ProviderAdapter";
import { turnScopedSelectionTransition } from "@t3tools/provider-core/server/selectionTransition";
import * as Quiescence from "@t3tools/shared/Quiescence";
import * as Cause from "effect/Cause";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as SqlClient from "effect/sql/SqlClient";
import { TestClock } from "effect/testing";

import * as McpInvocationContext from "./src/mcp/McpInvocationContext.ts";
import * as OrchestratorMcpService from "./src/mcp/OrchestratorMcpService.ts";
import * as ThreadAccess from "./src/mcp/threadAccess.ts";
import { ClaudeProviderCapabilities } from "./src/orchestration-v2/Adapters/ClaudeAdapterSupport.ts";
import { CodexProviderCapabilities } from "./src/orchestration-v2/Adapters/CodexAdapterSupport.ts";
import { DispatchModeLimit } from "./src/orchestration-v2/DispatchModeLimit.ts";
import * as BackgroundCompactionService from "./src/orchestration-v2/BackgroundCompactionService.ts";
import * as CommandReceiptStore from "./src/orchestration-v2/CommandReceiptStore.ts";
import * as EffectWorker from "./src/orchestration-v2/EffectWorker.ts";
import * as EventSink from "./src/orchestration-v2/EventSink.ts";
import * as Orchestrator from "./src/orchestration-v2/Orchestrator.ts";
import * as ProviderAdapterRegistry from "./src/orchestration-v2/ProviderAdapterRegistry.ts";
import * as DelegatedTaskQuestionReactor from "./src/orchestration-v2/DelegatedTaskQuestionReactor.ts";
import * as ProviderRuntimeRecoveryService from "./src/orchestration-v2/ProviderRuntimeRecoveryService.ts";
import * as ProviderSessionManager from "./src/orchestration-v2/ProviderSessionManager.ts";
import * as RuntimePolicy from "./src/orchestration-v2/RuntimePolicy.ts";
import * as RuntimeLayer from "./src/orchestration-v2/runtimeLayer.ts";
import * as ThreadLaunchService from "./src/orchestration-v2/ThreadLaunchService.ts";
import * as ThreadManagementService from "./src/orchestration-v2/ThreadManagementService.ts";
import * as RemoteDelegation from "./src/peer/RemoteDelegation.ts";
import * as SqlitePersistence from "./src/persistence/Sqlite.ts";
import * as ProjectService from "./src/project/ProjectService.ts";
import * as ProviderRegistryMock from "./src/provider/testUtils/providerRegistryMock.ts";
import * as ScheduledTaskService from "./src/scheduledTasks/ScheduledTaskService.ts";
import * as SecretRequests from "./src/secrets/SecretRequests.ts";
import * as ServerSettings from "./src/serverSettings.ts";
import * as GitVcsDriver from "./src/vcs/GitVcsDriver.ts";
import { provideDeterministicTestRuntime } from "./testkit/DeterministicRuntime.ts";
import { layerWithRegistry } from "./testkit/ProviderReplayHarness.ts";
import { ProviderEvents } from "./testkit/story/ProviderEvents.ts";
import * as StubAdapter from "./testkit/story/StubAdapter.ts";

const EVENTS = "orchestration_events";
const EFFECTS = "orchestration_v2_effect_outbox";
const RECEIPTS = "orchestration_command_receipts";
/** Warnings of the orchestrator go to stderr, its notices nowhere. */
const logger = Logger.make(({ logLevel, message }) => {
  if (logLevel === "Info" || logLevel === "Debug" || logLevel === "Trace") return;
  console.error(`[${logLevel}]`, ...(Array.isArray(message) ? message : [message]));
});
/** The threads' folder has a random name; this stands for it in the output. */
const WORKSPACE = "/workspace";
/** Scheduler turns without new work before a step counts as settled (`story/Runner.ts`). */
const QUIET_TURNS = 16;

const [casesPath, outDir, ...flags] = process.argv.slice(2);
const only = flags.flatMap((flag, i) => (flag === "--only" ? [flags[i + 1]] : []));

// Ids are random (UUIDs from `getRandomValues`); a fixed stream that starts
// again for each case makes them the same in every run.
let seed = 0;
const reseed = () => (seed = 0x1234_5678);
globalThis.crypto.getRandomValues = (array) => {
  const bytes = new Uint8Array(array.buffer, array.byteOffset, array.byteLength);
  for (let i = 0; i < bytes.length; i += 1) {
    seed = (seed + 0x6d2b_79f5) | 0; // mulberry32
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    bytes[i] = (t ^ (t >>> 14)) >>> 24;
  }
  return array;
};

const clientTypes = new Set(
  OrchestrationV2Command.members.map(({ fields }) => fields.type.literal),
);
const decodeCommand = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationV2Command));
const decodeEvent = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationV2DomainEvent));

/** JSON as upstream stores it: dates as ISO text, no undefined keys. */
const plain = (value) =>
  value === undefined
    ? null
    : JSON.parse(
        JSON.stringify(value, (_key, inner) =>
          typeof inner === "bigint"
            ? Number(inner)
            : inner instanceof Map
              ? [...inner]
              : inner instanceof Set
                ? [...inner]
                : inner,
        ),
      );

const innermost = (error) => (error?.cause === undefined ? error : innermost(error.cause));

const describeError = (error) => {
  const { _tag: tag, cause, ...fields } = error;
  return {
    tag,
    message: error.message,
    ...(cause === undefined
      ? {}
      : {
          cause:
            typeof cause === "object" && cause !== null && "message" in cause
              ? {
                  tag: cause._tag ?? cause.name,
                  message: cause.message,
                  // Without words of its own, the user is shown what it wraps.
                  ...(cause.message === "" ? { cause: plain(innermost(cause)) } : {}),
                }
              : plain(cause),
        }),
    fields: plain(fields),
  };
};

const DEFAULT_CAPABILITIES = {
  claudeAgent: ClaudeProviderCapabilities,
  codex: CodexProviderCapabilities,
};

/** The agents' tools a case can call: the schemas of input and result, and the method of `OrchestratorMcpService`. */
const TOOLS = {
  orchestrator_capabilities: [OrchestratorMcpCapabilitiesInput, OrchestratorMcpCapabilitiesResult, (service, scope, input) => service.capabilities(scope, input)],
  delegate_task: [OrchestratorMcpDelegateTaskInput, OrchestratorMcpDelegateTaskResult, (service, scope, input) => service.delegateTask(scope, input)],
  task_status: [OrchestratorMcpTaskStatusInput, OrchestratorMcpDelegateTaskResult, (service, scope, input) => service.taskStatus(scope, input.taskId)],
  task_cancel: [OrchestratorMcpTaskCancelInput, OrchestratorMcpTaskCancelResult, (service, scope, input) => service.cancelTask(scope, input)],
};

/** `overrides` are per section: `{ turns: { supportsActiveSteering: false } }`. */
const capabilitiesOf = (driver, overrides = {}) => {
  const base = DEFAULT_CAPABILITIES[driver] ?? CodexProviderCapabilities;
  const merged = { ...base };
  for (const [section, value] of Object.entries(overrides)) {
    merged[section] = { ...base[section], ...value };
  }
  return merged;
};

const runCase = Effect.fn("runCase")(function* (testCase) {
  const quiescence = Quiescence.makeController();
  const turns = new Map();
  // Every call to an agent succeeds at once, but for a turn that a `refuse` step
  // named. Those made while `log` is set are written down for a case that asks.
  const agentCalls = [];
  const refused = new Map();
  let refusals = 0;
  const calls = {
    suspend: (call, view) => {
      if (log !== undefined) agentCalls.push({ call, ...plain(view) });
      const why = call === "startTurn" ? refused.get(view.threadId) : undefined;
      if (why === undefined) return Effect.succeed(undefined);
      refusals += 1;
      return Effect.fail(
        new ProviderAdapterTurnStartError({
          driver: view.driver,
          threadId: view.threadId,
          providerThreadId: view.providerThreadId,
          runId: view.runId,
          cause: new Error(why),
        }),
      );
    },
  };
  const adapters = Object.entries(testCase.providers ?? { claudeAgent: {} }).map(
    ([key, config]) => {
      const driver = config.driver ?? key;
      const capabilities = capabilitiesOf(driver, config.capabilities);
      const stub = StubAdapter.make({
        key,
        config: {
          driver,
          capabilities,
          reportsSteerAcceptance: config.reportsSteerAcceptance === true,
          planSelectionTransition: () =>
            Effect.succeed(config.selectionTransition ?? turnScopedSelectionTransition()),
          ...(config.needsOwnTurn === undefined
            ? {}
            : { needsOwnTurn: () => Effect.succeed(config.needsOwnTurn) }),
          ...(config.backgroundWork === true
            ? { hasPendingBackgroundWork: Effect.succeed(true) }
            : {}),
        },
        calls,
        turns,
      });
      return {
        ...stub,
        // The stub fills gaps with Codex's capabilities.
        getCapabilities: () => Effect.succeed(capabilities),
        openSession: (input) =>
          stub
            .openSession(input)
            .pipe(
              Effect.map((session) => ({
                ...session,
                // The stub cannot compact; here it is a turn like any other.
                compactThread: session.compactThread ?? session.startTurn,
                providerSession: { ...session.providerSession, capabilities },
              })),
            ),
      };
    },
  );

  // Instances with the same key continue each other's native threads.
  const continuationKeys = Object.fromEntries(
    Object.entries(testCase.providers ?? {}).flatMap(([key, { continuationKey }]) =>
      continuationKey === undefined ? [] : [[key, continuationKey]],
    ),
  );

  // Reads of the orchestrator, written down only while `log` is set.
  let log;
  const wrapProjectionStore = (store) =>
    Object.fromEntries(
      Object.entries(store).map(([method, read]) => [
        method,
        typeof read !== "function"
          ? read
          : (...args) => {
              const effect = read(...args);
              if (!Effect.isEffect(effect)) return effect;
              return Effect.suspend(() => {
                if (log === undefined) return effect;
                const entry = { method, args: plain(args) };
                log.push(entry);
                return effect.pipe(
                  Effect.tap((result) =>
                    Effect.sync(() => {
                      entry.result = plain(Option.isOption(result) ? Option.getOrNull(result) : result);
                    }),
                  ),
                  Effect.tapError((error) =>
                    Effect.sync(() => {
                      entry.error = describeError(error);
                    }),
                  ),
                );
              });
            },
      ]),
    );

  const settings = {
    providerInstances: Object.fromEntries(
      adapters.map(({ instanceId, driver }) => [instanceId, { driver, enabled: true }]),
    ),
    ...testCase.settings,
  };
  const database = SqlitePersistence.layerMemory;
  const runtime = yield* Layer.build(
    Layer.merge(
      database,
      layerWithRegistry(
        { name: "talia-decide" },
        ProviderAdapterRegistry.layerFromAdapters(adapters, { continuationKeys }),
        {
          databaseLayer: database,
          runEffectWorker: false,
          wrapProjectionStore,
          ...(testCase.managedPolicy === undefined
            ? {}
            : { managedPolicy: testCase.managedPolicy }),
          textGeneration: {
            generateThreadTitle: () => Effect.succeed({ title: "Generated title" }),
          },
          settings,
        },
      ),
    ).pipe(Layer.provide(Layer.succeed(Quiescence.Quiescence, quiescence.tracker))),
  );
  const orchestrator = Context.get(runtime, Orchestrator.OrchestratorV2);
  const eventSink = Context.get(runtime, EventSink.EventSinkV2);
  const worker = Context.get(runtime, EffectWorker.OrchestrationEffectWorkerV2);
  const policy = Context.get(runtime, RuntimePolicy.RuntimePolicyV2);
  const sql = Context.get(runtime, SqlClient.SqlClient);
  const workspace = (yield* policy.resolve({
    thread: { runtimeMode: "full-access", interactionMode: "default", worktreePath: null },
    modelSelection: { instanceId: adapters[0]?.instanceId, model: "" },
  })).cwd;

  // What the decision hands to the sink, before the sink places turn items and
  // stores it. Every service holds this same object.
  let plan;
  // What is stored without a command while `log` is set: reactions, effects.
  const writes = [];
  for (const [method, write] of Object.entries(eventSink)) {
    if (!method.startsWith("write") || typeof write !== "function") continue;
    eventSink[method] = (input, ...rest) => {
      if (log !== undefined) {
        writes.push({ method, readsBefore: log.length, ...plain(input) });
      }
      return write(input, ...rest);
    };
  }
  const { commitCommand } = eventSink;
  eventSink.commitCommand = (input) => {
    if (log !== undefined && input.commandId === testCase.command?.commandId) {
      const { events, effects, commandId: _c, threadId: _t, commandType: _y, acceptedAt: _a, ...rest } =
        input;
      plan = plain({ events, effects, ...rest });
    }
    return commitCommand(input);
  };

  const nowMillis = Effect.map(DateTime.now, DateTime.toEpochMillis);
  const claimable = Effect.gen(function* () {
    const next = yield* worker.nextClaimableAt();
    return Option.isSome(next) && DateTime.toEpochMillis(next.value) <= (yield* nowMillis);
  });
  const quiet = Effect.gen(function* () {
    const before = yield* eventSink.latestSequence();
    for (let turn = 0; turn < QUIET_TURNS; turn += 1) {
      yield* Effect.yieldNow;
      if (!quiescence.isIdle()) return false;
    }
    return before === (yield* eventSink.latestSequence());
  });
  /** Waits until the orchestrator's own reactions to stored events are done. */
  const settle = Effect.gen(function* () {
    do yield* quiescence.awaitIdle;
    while (!(yield* quiet));
  });

  const rows = (table, where = "1 = 1") =>
    Effect.map(sql.unsafe(`SELECT * FROM "${table}" WHERE ${where}`), (found) =>
      found.map((row) => plain({ ...row })),
    );

  /** The tables a decision may read, those without rows left out. */
  const stateTables = Effect.gen(function* () {
    const log = testCase.log === true ? ` OR name IN ('${RECEIPTS}', 'orchestration_events')` : "";
    const found = yield* sql.unsafe(`SELECT name FROM sqlite_master WHERE type = 'table'
      AND (name GLOB 'orchestration_v2_*' AND name NOT LIKE '%_search%' OR name = 'projection_projects'${log}) ORDER BY name`);
    const filled = [];
    for (const { name } of found) {
      if ((yield* sql.unsafe(`SELECT 1 FROM "${name}" LIMIT 1`)).length > 0) filled.push(name);
    }
    return filled;
  });

  /** The server's own commands have no exported schema, but their times are still `DateTime`s. */
  const withTimes = (value, key = "") => {
    if (typeof value === "string") return key.endsWith("At") ? DateTime.makeUnsafe(value) : value;
    if (Array.isArray(value)) return value.map((entry) => withTimes(entry));
    if (value === null || typeof value !== "object") return value;
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, withTimes(v, k)]));
  };
  /** A command of the client is decoded; the server's own have no exported schema. */
  const commandOf = (wire) => {
    if (clientTypes.has(wire.type)) return decodeCommand(wire);
    // A guest share keeps its times as text.
    return wire.type.startsWith("thread.guest-") ? wire : withTimes(wire);
  };
  const dispatch = (wire, limit) =>
    orchestrator
      .dispatch(commandOf(wire))
      .pipe((effect) =>
        limit === undefined
          ? effect
          : Effect.provideService(effect, DispatchModeLimit, limit),
      );

  // Stores into the same database, but the orchestrator does not hear of it.
  const layerUnheardSink = Layer.fresh(RuntimeLayer.layerEventSink).pipe(
    Layer.provide(Layer.succeed(SqlClient.SqlClient, sql)),
    Layer.provide(NodeCrypto.layer),
  );
  const unheard = Context.get(yield* Layer.build(layerUnheardSink), EventSink.EventSinkV2);
  const recovery = Context.get(
    yield* Layer.build(
      ProviderRuntimeRecoveryService.layer.pipe(
        Layer.provide(
          Layer.mergeAll(
            layerUnheardSink,
            Layer.succeedContext(runtime),
            ServerSettings.layerTest(settings),
            IdAllocator.layer.pipe(Layer.provide(NodeCrypto.layer)),
          ),
        ),
      ),
    ),
    ProviderRuntimeRecoveryService.ProviderRuntimeRecoveryService,
  );
  const questions = Context.get(
    yield* Layer.build(DelegatedTaskQuestionReactor.layer.pipe(Layer.provide(Layer.succeedContext(runtime)))),
    DelegatedTaskQuestionReactor.DelegatedTaskQuestionReactor,
  );

  const heard = [];
  let given = 0;
  let messages = 0;
  const steps = {
    /** Moves the clock, in milliseconds. */
    advance: (millis) => TestClock.adjust(Duration.millis(millis)),
    /** A command that must succeed, or `mayFail: true` beside it. */
    dispatch: (command, { limit, mayFail }) =>
      dispatch(command, limit).pipe(mayFail ? Effect.ignore : (effect) => effect),
    /** Domain events stored as they are. `id` and `occurredAt` may be left out. With `unheard: true` beside them the orchestrator does not react. */
    events: (events, step = {}) =>
      Effect.gen(function* () {
        const now = DateTime.formatIso(yield* DateTime.now);
        yield* (step.unheard === true ? unheard : eventSink).write({
          events: events.map((event) =>
            decodeEvent({ id: `event:given:${(given += 1)}`, occurredAt: now, ...event }),
          ),
        });
      }),
    /** The server stopped, and starts again: what it repairs before anything runs. */
    restart: () => recovery.recover,
    /** What it does then for delegated tasks, or for one thread: `[threadId, { sourceRunId | completedRunId }]`. */
    recover: (one) =>
      one === true
        ? orchestrator.recoverDelegatedTasks
        : orchestrator.recoverDelegatedTask(one[0], one[1]),
    /** The reactor to questions of delegated tasks hears the last stored event of this type. */
    hear: (type) =>
      Effect.gen(function* () {
        const row = (yield* rows(EVENTS, `event_type = '${type}'`)).at(-1);
        if (row === undefined) throw new Error(`no ${type} is stored`);
        const event = decodeEvent({
          ...JSON.parse(row.metadata_json),
          id: row.event_id,
          type: row.event_type,
          threadId: row.stream_id,
          occurredAt: row.occurred_at,
          payload: JSON.parse(row.payload_json),
        });
        heard.push(row);
        yield* questions.handle(event);
      }),
    /** A run is stored again with other fields: `[threadId, runId, changes]`, times as ISO text. */
    run: ([threadId, runId, changes], step) =>
      Effect.gen(function* () {
        const { runs } = yield* orchestrator.getThreadProjection(threadId);
        const run = runs.find(({ id }) => id === runId);
        if (run === undefined) throw new Error(`${threadId} has no ${runId}`);
        yield* steps.events([{ type: "run.updated", threadId, runId, payload: { ...plain(run), ...changes } }], step);
      }),
    /** The same for a task: `[threadId, taskId, changes]`. */
    task: ([threadId, nodeId, changes], step) =>
      Effect.gen(function* () {
        const { subagents } = yield* orchestrator.getThreadProjection(threadId);
        const task = subagents.find(({ id }) => id === nodeId);
        if (task === undefined) throw new Error(`${threadId} has no ${nodeId}`);
        yield* steps.events([{ type: "subagent.updated", threadId, runId: task.runId, nodeId, payload: { ...plain(task), ...changes } }], step);
      }),
    /** Runs the effects that are due, and those they lead to, or only the first so many. */
    work: (most) =>
      Effect.gen(function* () {
        for (let done = 0; (most === true || done < most) && (yield* claimable); done += 1) {
          yield* worker
            .runOnce()
            .pipe(Effect.provideService(Quiescence.Quiescence, quiescence.tracker));
          yield* settle;
        }
        const failed = yield* rows(EFFECTS, "last_error IS NOT NULL AND status != 'cancelled'");
        if (failed.length > refusals) {
          throw new Error(
            `effects failed: ${failed.map((row) => `${row.effect_type}: ${row.last_error}`).join("; ")}`,
          );
        }
      }),
    /** The agent of a thread's latest turn says something: `[name, threadId, ...args]`. */
    emit: ([name, threadId, ...args]) =>
      Effect.gen(function* () {
        const turn = turns.get(threadId);
        if (turn === undefined) throw new Error(`no turn has started on ${threadId}`);
        const builder = ProviderEvents[name];
        if (builder === undefined) throw new Error(`ProviderEvents has no ${name}`);
        const built = yield* builder(threadId, ...args).build(turn, {
          orchestrator,
          nextMessageId: (prefix) => `message:given:${prefix}:${(messages += 1)}`,
        });
        const after = yield* eventSink.latestSequence();
        yield* Queue.offerAll(turn.session, built.events);
        if (built.end === "eof") yield* Queue.end(turn.session);
        else if (built.end !== undefined) yield* Queue.fail(turn.session, built.end);
        if (built.ingested === undefined) return;
        // The provider's stream is read by a fiber `settle` cannot see.
        for (;;) {
          const stored = yield* rows(EVENTS, `sequence > ${after}`);
          const events = stored.map((row) => ({
            type: row.event_type,
            threadId: row.stream_id,
            payload: JSON.parse(row.payload_json),
          }));
          if (events.some(built.ingested)) return;
          yield* TestClock.withLive(Effect.sleep("2 millis"));
        }
      }),
    /** The agent of a thread takes no turn, for this reason, until `why` is `null`: `[threadId, why]`. */
    refuse: ([threadId, why]) =>
      Effect.sync(() => (why === null ? refused.delete(threadId) : refused.set(threadId, why))),
    /** The row of a project whose folder is the threads' folder. */
    project: (projectId) => sql`
      INSERT INTO projection_projects
        (project_id, title, workspace_root, scripts_json, created_at, updated_at)
      VALUES (${projectId}, ${projectId}, ${workspace}, '[]',
        '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z')
    `,
    /** For what no command or event reaches. */
    sql: (text) => sql.unsafe(text),
    /** A background compaction of the thread's session is being made. */
    holdCompaction: (threadId) =>
      Effect.gen(function* () {
        const compactions = Context.get(runtime, BackgroundCompactionService.BackgroundCompactions);
        const { thread, providerSessions } = yield* orchestrator.getThreadProjection(threadId);
        const start = { appThreadId: thread.id, providerThreadId: thread.activeProviderThreadId };
        yield* compactions.reserve(start);
        yield* compactions.begin(start, { ...start, providerSessionId: providerSessions.at(-1).id });
      }),
  };
  const perform = Effect.fn("perform")(function* (step, index) {
    const kind = Object.keys(steps).find((name) => name in step);
    if (kind === undefined) throw new Error(`unknown step ${JSON.stringify(step)}`);
    yield* steps[kind](step[kind], step).pipe(
      Effect.andThen(settle),
      Effect.raceFirst(
        TestClock.withLive(Effect.sleep("20 seconds")).pipe(
          Effect.andThen(Effect.die(new Error("not finished after 20 seconds"))),
        ),
      ),
      Effect.catchCause((cause) => {
        const error = Cause.squash(cause);
        const why = error.cause === undefined ? "" : ` (${error.cause?.message ?? error.cause})`;
        return Effect.die(new Error(`step ${index + 1} (${kind}): ${error.message ?? error}${why}`));
      }),
    );
  });

  /** The service behind the tools, on the case's database; what tools of tasks never call is absent. */
  const callTool = Effect.fn("callTool")(function* ({ name, arguments: args, caller = {} }) {
    const [schema, answer, method] = TOOLS[name];
    const absent = (tag) => Layer.succeed(tag, {});
    const layerThreads = ThreadManagementService.layer.pipe(
      Layer.provide(CommandReceiptStore.layer),
      Layer.provideMerge(
        Layer.mergeAll(
          Layer.succeed(SqlClient.SqlClient, sql),
          Layer.succeed(Orchestrator.OrchestratorV2, orchestrator),
          Layer.succeed(
            ProviderSessionManager.ProviderSessionManagerV2,
            Context.get(runtime, ProviderSessionManager.ProviderSessionManagerV2),
          ),
          ServerSettings.layerTest(settings),
        ),
      ),
    );
    const context = yield* Layer.build(
      OrchestratorMcpService.layer.pipe(
        Layer.provideMerge(
          Layer.mergeAll(
            layerThreads,
            NodeCrypto.layer,
            ProviderRegistryMock.layer(testCase.catalog ?? []),
            ProviderAdapterRegistry.layerFromAdapters(adapters, { continuationKeys }),
            Layer.succeed(ProjectService.ProjectService, {
              getById: () => Effect.succeedSome({ workspaceRoot: workspace }),
              workspaceScanDirectory: (cwd) => Effect.succeed(cwd),
            }),
            absent(ThreadLaunchService.ThreadLaunchService),
            absent(GitVcsDriver.GitVcsDriver),
            absent(ScheduledTaskService.ScheduledTaskService),
            absent(SecretRequests.SecretRequests),
            // Nobody there answers.
            Layer.succeed(RemoteDelegation.RemoteDelegation, { runStatus: () => Effect.succeed(null) }),
          ),
        ),
      ),
    );
    const scope = {
      environmentId: "environment:here",
      capabilities: new Set(caller.capabilities ?? ["orchestration"]),
      issuedAt: 0,
      requestNamespace: "credential:1",
      thread: {
        threadId: caller.threadId ?? "thread:parent",
        providerSessionId: "credential:1",
        providerInstanceId: caller.providerInstanceId ?? "claudeAgent",
      },
      client: undefined,
    };
    const service = Context.get(context, OrchestratorMcpService.OrchestratorMcpService);
    // `McpToolAccess.actsAsCaller`, then the tool.
    return yield* ThreadAccess.loadCaller().pipe(
      Effect.tap(ThreadAccess.assertLiveCaller),
      Effect.andThen(Schema.decodeUnknownEffect(schema)(args)),
      Effect.flatMap((input) => method(service, scope, input)),
      Effect.flatMap(Schema.encodeUnknownEffect(answer)),
      Effect.map((ok) => ({ ok: plain(ok) })),
      Effect.catch((error) => Effect.succeed({ error: { code: error.code, message: error.message } })),
      Effect.provideService(McpInvocationContext.McpInvocationContext, scope),
      Effect.provide(context),
    );
  });

  yield* settle;
  for (const [index, step] of (testCase.prepare ?? []).entries()) yield* perform(step, index);

  const threadRows = yield* rows("orchestration_v2_projection_threads");
  const threads = {};
  for (const row of threadRows) {
    const { visibleTurnItems: _visible, updatedAt: _updatedAt, ...records } =
      yield* orchestrator.getThreadProjection(row.thread_id);
    threads[row.thread_id] = plain(records);
  }
  const tables = {};
  for (const table of testCase.tables === "all" ? yield* stateTables : (testCase.tables ?? [])) {
    tables[table] = yield* rows(table);
  }
  const sequence = yield* eventSink.latestSequence();
  const effectsBefore = new Map((yield* rows(EFFECTS)).map((row) => [row.effect_id, row]));
  const now = DateTime.formatIso(yield* DateTime.now);

  const providersOut = Object.fromEntries(
    Object.entries(testCase.providers ?? { claudeAgent: {} }).map(([key, config], i) => [
      key,
      {
        ...config,
        driver: adapters[i].driver,
        capabilities: capabilitiesOf(adapters[i].driver, config.capabilities),
      },
    ]),
  );

  log = [];
  if (testCase.tool !== undefined) {
    const call = yield* Effect.forkChild(callTool(testCase.tool));
    yield* settle;
    for (const [index, step] of (testCase.during ?? []).entries()) yield* perform(step, index);
    const result = yield* Fiber.join(call);
    yield* settle;
    const output = {
      name: testCase.name,
      now,
      ...(testCase.settings === undefined ? {} : { settings: testCase.settings }),
      providers: providersOut,
      catalog: testCase.catalog ?? [],
      tool: testCase.tool,
      during: testCase.during ?? [],
      before: { sequence, ...(testCase.threads === false ? {} : { threads }), ...(testCase.tables === undefined ? {} : { tables }) },
      result,
      writes,
      events: yield* rows(EVENTS, `sequence > ${sequence}`),
      effects: (yield* rows(EFFECTS)).filter((row) => !effectsBefore.has(row.effect_id)),
    };
    return JSON.stringify(output, null, 1).replaceAll(workspace, WORKSPACE);
  }
  if (testCase.watch !== undefined) {
    heard.length = 0;
    for (const [index, step] of testCase.watch.entries()) yield* perform(step, index);
    const output = {
      name: testCase.name,
      now,
      ...(testCase.settings === undefined ? {} : { settings: testCase.settings }),
      providers: providersOut,
      watch: testCase.watch,
      before: { sequence, ...(testCase.threads === false ? {} : { threads }), ...(testCase.tables === undefined ? {} : { tables }) },
      reads: testCase.reads === false ? undefined : log,
      writes,
      ...(testCase.agentCalls === true ? { agentCalls } : {}),
      ...(heard.length === 0 ? {} : { heard }),
      events: yield* rows(EVENTS, `sequence > ${sequence}`),
      effects: (yield* rows(EFFECTS)).filter((row) => !effectsBefore.has(row.effect_id)),
    };
    return JSON.stringify(output, null, 1).replaceAll(workspace, WORKSPACE);
  }
  const result = yield* dispatch(testCase.command, testCase.limit).pipe(
    Effect.map((done) => ({
      ok: { sequence: done.sequence, replayed: done.replayed === true },
    })),
    Effect.catch((error) => Effect.succeed({ error: describeError(error) })),
  );
  const reads = log;
  log = undefined;

  const id = String(testCase.command.commandId).replaceAll("'", "''");
  const events = yield* rows(EVENTS, `sequence > ${sequence} AND command_id = '${id}'`);
  const effects = yield* rows(EFFECTS, `command_id = '${id}'`);
  const cancelled = (yield* rows(EFFECTS)).filter((row) => {
    const old = effectsBefore.get(row.effect_id);
    return old !== undefined && old.status !== row.status && row.status === "cancelled";
  });
  const [receipt] = yield* rows(RECEIPTS, `command_id = '${id}'`);
  yield* settle;
  const mine = new Set(events.map((row) => row.sequence));
  const mineEffects = new Set(effects.map((row) => row.effect_id));
  const later = {
    events: (yield* rows(EVENTS, `sequence > ${sequence}`)).filter((row) => !mine.has(row.sequence)),
    effects: (yield* rows(EFFECTS)).filter(
      (row) => !effectsBefore.has(row.effect_id) && !mineEffects.has(row.effect_id),
    ),
  };

  const output = {
    name: testCase.name,
    now,
    ...(testCase.settings === undefined ? {} : { settings: testCase.settings }),
    ...(testCase.managedPolicy === undefined ? {} : { managedPolicy: testCase.managedPolicy }),
    providers: providersOut,
    command: testCase.command,
    ...(testCase.limit === undefined ? {} : { limit: testCase.limit }),
    before: { sequence, ...(testCase.threads === false ? {} : { threads }), ...(testCase.tables === undefined ? {} : { tables }) },
    reads: testCase.reads === false ? undefined : reads,
    result,
    plan: plan ?? null,
    events,
    effects,
    cancelled,
    receipt: receipt ?? null,
    later,
  };
  return JSON.stringify(output, null, 1).replaceAll(workspace, WORKSPACE);
});

const loaded = casesPath.endsWith(".json")
  ? JSON.parse(NodeFS.readFileSync(casesPath, "utf8"))
  : (await import(NodeUrl.pathToFileURL(casesPath).href)).default;
const cases = only.length === 0 ? loaded : loaded.filter(({ name }) => only.includes(name));
if (cases.length === 0) throw new Error("no cases");
if (new Set(loaded.map(({ name }) => name)).size !== loaded.length) {
  throw new Error("two cases have the same name");
}

let failures = 0;
for (const testCase of cases) {
  reseed();
  try {
    const text = await Effect.runPromise(
      runCase(testCase).pipe(
        Effect.scoped,
        Effect.provide(Logger.layer([logger])),
        provideDeterministicTestRuntime,
      ),
    );
    NodeFS.writeFileSync(NodePath.join(outDir, `${testCase.name}.json`), `${text}\n`);
    const { result, events, effects } = JSON.parse(text);
    const outcome =
      result !== undefined && result.ok === undefined
        ? `${result.error.tag ?? result.error.code}: ${result.error.cause?.message ?? result.error.cause ?? result.error.message}`
        : `${events.length} events, ${effects.length} effects`;
    console.log(`${testCase.name}: ${outcome}`);
  } catch (error) {
    failures += 1;
    console.error(`${testCase.name}: FAILED: ${error.stack ?? error}`);
  }
}
process.exit(failures === 0 ? 0 : 1);
