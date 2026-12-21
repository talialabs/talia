// Stops upstream's orchestrator in the middle of its work and writes down what
// upstream's own recovery does about it. run.sh feeds this file to Node on
// stdin from upstream's server package; cases.mjs has the cases.
//
// A step is `{ kind: input }` with a kind of `steps` below; an input that is a
// function gets the records of thread:one as they are then.
//
// A case is prepared on an in-memory database, with the layers of upstream's
// story tests and a stub for the agent. `kill` copies the database there, as
// a dead process leaves it. `orderly` first does what the server's finalizer
// does (`serverRuntimeStartup.ts:512-546`). A second runtime, with no memory
// of the first, then opens the copy and recovers twice.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeUrl from "node:url";

import { OrchestrationV2Command, OrchestrationV2DomainEvent } from "@t3tools/contracts";
import { turnScopedSelectionTransition } from "@t3tools/provider-core/server/selectionTransition";
import * as Quiescence from "@t3tools/shared/Quiescence";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Cause from "effect/Cause";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as SqlClient from "effect/sql/SqlClient";
import { TestClock } from "effect/testing";

import { ClaudeProviderCapabilities } from "./src/orchestration-v2/Adapters/ClaudeAdapterSupport.ts";
import * as EffectWorker from "./src/orchestration-v2/EffectWorker.ts";
import * as EventSink from "./src/orchestration-v2/EventSink.ts";
import * as Orchestrator from "./src/orchestration-v2/Orchestrator.ts";
import * as ProjectionStore from "./src/orchestration-v2/ProjectionStore.ts";
import * as ProviderAdapterRegistry from "./src/orchestration-v2/ProviderAdapterRegistry.ts";
import * as Recovery from "./src/orchestration-v2/ProviderRuntimeRecoveryService.ts";
import * as Sessions from "./src/orchestration-v2/ProviderSessionManager.ts";
import * as SqlitePersistence from "./src/persistence/Sqlite.ts";
import { provideDeterministicTestRuntime } from "./testkit/DeterministicRuntime.ts";
import { layerWithRegistry } from "./testkit/ProviderReplayHarness.ts";
import { ProviderEvents } from "./testkit/story/ProviderEvents.ts";
import * as StubAdapter from "./testkit/story/StubAdapter.ts";

const EFFECTS = "orchestration_v2_effect_outbox";
const LISTS = [
  "runs", "attempts", "nodes", "subagents", "providerSessions", "providerThreads",
  "providerTurns", "runtimeRequests", "messages", "turnItems",
];
/** Scheduler turns without new work before a step counts as settled (`story/Runner.ts`). */
const QUIET_TURNS = 16;

const [casesPath, outDir, tmpDir, ...only] = process.argv.slice(2);

// Ids are random; a fixed stream that starts again for each case makes them
// the same in every run.
let seed = 0;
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

const logger = Logger.make(({ logLevel, message }) => {
  if (logLevel === "Info" || logLevel === "Debug" || logLevel === "Trace") return;
  console.error(`[${logLevel}]`, ...(Array.isArray(message) ? message : [message]));
});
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
        JSON.stringify(value, (_key, inner) => (typeof inner === "bigint" ? Number(inner) : inner)),
      );

/** One server process on a database. */
const boot = Effect.fn("boot")(function* (testCase, database) {
  const quiescence = Quiescence.makeController();
  const turns = new Map();
  const stub = StubAdapter.make({
    key: "claudeAgent",
    config: {
      driver: "claudeAgent",
      capabilities: ClaudeProviderCapabilities,
      planSelectionTransition: () => Effect.succeed(turnScopedSelectionTransition()),
    },
    calls: { suspend: () => Effect.succeed(undefined) },
    turns,
  });
  const adapter = {
    ...stub,
    getCapabilities: () => Effect.succeed(ClaudeProviderCapabilities),
    openSession: (input) =>
      Effect.map(stub.openSession(input), (session) => ({
        ...session,
        providerSession: { ...session.providerSession, capabilities: ClaudeProviderCapabilities },
      })),
  };
  const runtime = yield* Layer.build(
    Layer.merge(
      database,
      layerWithRegistry(
        { name: "talia-recovery" },
        ProviderAdapterRegistry.layerFromAdapters([adapter]),
        {
          databaseLayer: database,
          runEffectWorker: false,
          settings: {
            providerInstances: { claudeAgent: { driver: "claudeAgent", enabled: true } },
            ...testCase.settings,
          },
        },
      ),
    ).pipe(Layer.provide(Layer.succeed(Quiescence.Quiescence, quiescence.tracker))),
  );
  const get = (tag) => Context.get(runtime, tag);
  const orchestrator = get(Orchestrator.OrchestratorV2);
  const eventSink = get(EventSink.EventSinkV2);
  const sql = get(SqlClient.SqlClient);
  const store = get(ProjectionStore.ProjectionStoreV2);

  // What reaches the sink, before it places turn items. Every service holds
  // this same object.
  let log;
  for (const method of ["commitCommand", "writeWithEffects", "write"]) {
    const original = eventSink[method];
    eventSink[method] = (input) => {
      log?.push({ method, ...plain(input) });
      return original(input);
    };
  }

  const nowIso = Effect.map(DateTime.now, DateTime.formatIso);
  const effectRows = Effect.map(sql.unsafe(`SELECT * FROM ${EFFECTS} ORDER BY rowid`), (rows) =>
    rows.map((row) => plain({ ...row })),
  );
  const settle = Effect.gen(function* () {
    for (;;) {
      yield* quiescence.awaitIdle;
      const before = yield* eventSink.latestSequence();
      let idle = true;
      for (let turn = 0; idle && turn < QUIET_TURNS; turn += 1) {
        yield* Effect.yieldNow;
        idle = quiescence.isIdle();
      }
      if (idle && before === (yield* eventSink.latestSequence())) return;
    }
  });
  /** Every thread's records, and what upstream's recovery reads of them. */
  const snapshot = Effect.gen(function* () {
    const rows = yield* sql.unsafe(
      "SELECT thread_id FROM orchestration_v2_projection_threads ORDER BY thread_id",
    );
    const threads = {};
    const recovery = {};
    /** Sessions their thread detached from: only the recovery's read finds them. */
    const detached = [];
    for (const { thread_id: threadId } of rows) {
      const { visibleTurnItems: _v, updatedAt: _u, ...records } =
        yield* orchestrator.getThreadProjection(threadId);
      threads[threadId] = plain(records);
      const state = yield* store.getRuntimeRecoveryProjection(threadId);
      recovery[threadId] = Object.fromEntries(
        LISTS.map((list) => [list, state[list].map(({ id }) => id)]),
      );
      const bound = new Set(records.providerSessions.map(({ id }) => id));
      detached.push(...plain(state.providerSessions.filter(({ id }) => !bound.has(id))));
    }
    return {
      now: yield* nowIso,
      threads,
      recovery,
      detached,
      toRecover: plain(yield* store.getRecoveryThreadIds("runtime")),
      effects: yield* effectRows,
    };
  });
  /** Runs one step of the recovery and returns what it wrote. */
  const watch = (work) =>
    Effect.gen(function* () {
      log = [];
      const now = yield* nowIso;
      const summary = plain(yield* work);
      const writes = log;
      log = undefined;
      return { now, summary, writes, effects: yield* effectRows };
    });
  return { orchestrator, eventSink, sql, turns, quiescence, settle, snapshot, watch, get };
});

const prepare = Effect.fn("prepare")(function* (server, testCase) {
  const { orchestrator, eventSink, sql, turns, quiescence, settle, get } = server;
  const worker = get(EffectWorker.OrchestrationEffectWorkerV2);
  let given = 0;
  let messages = 0;
  const steps = {
    /** Moves the clock, in milliseconds. */
    advance: (millis) => TestClock.adjust(Duration.millis(millis)),
    dispatch: (wire) =>
      orchestrator.dispatch(clientTypes.has(wire.type) ? decodeCommand(wire) : wire),
    /** Domain events stored as they are; `id` and `occurredAt` may be left out. */
    events: (events) =>
      Effect.gen(function* () {
        const now = DateTime.formatIso(yield* DateTime.now);
        yield* eventSink.write({
          events: events.map((event) =>
            decodeEvent({ id: `event:given:${(given += 1)}`, occurredAt: now, ...event }),
          ),
        });
      }),
    /** Changes one stored record: `[thread, list, id or index, event type, patch]`. */
    patch: ([threadId, list, which, type, patch]) =>
      Effect.gen(function* () {
        const projection = plain(yield* orchestrator.getThreadProjection(threadId));
        const record =
          list === "thread"
            ? projection.thread
            : typeof which === "number"
              ? projection[list].at(which)
              : projection[list].find((entry) => entry.id === which);
        if (record === undefined) throw new Error(`no ${list} ${which}`);
        yield* steps.events([{ type, threadId, payload: { ...record, ...patch } }]);
      }),
    /** Runs the effects that are due, and those they lead to. */
    work: () =>
      Effect.gen(function* () {
        for (;;) {
          const next = yield* worker.nextClaimableAt();
          const now = DateTime.toEpochMillis(yield* DateTime.now);
          if (Option.isNone(next) || DateTime.toEpochMillis(next.value) > now) return;
          yield* worker
            .runOnce()
            .pipe(Effect.provideService(Quiescence.Quiescence, quiescence.tracker));
          yield* settle;
        }
      }),
    /** The agent of a thread's latest turn says something: `[name, threadId, ...args]`. */
    emit: ([name, threadId, ...args]) =>
      Effect.gen(function* () {
        const turn = turns.get(threadId);
        if (turn === undefined) throw new Error(`no turn has started on ${threadId}`);
        const built = yield* ProviderEvents[name](threadId, ...args).build(turn, {
          orchestrator,
          nextMessageId: (prefix) => `message:given:${prefix}:${(messages += 1)}`,
        });
        const after = yield* eventSink.latestSequence();
        yield* Queue.offerAll(turn.session, built.events);
        while (built.ingested !== undefined) {
          const stored = yield* sql.unsafe(
            `SELECT * FROM orchestration_events WHERE sequence > ${after}`,
          );
          const events = stored.map((row) => ({
            type: row.event_type,
            threadId: row.stream_id,
            payload: JSON.parse(row.payload_json),
          }));
          if (events.some(built.ingested)) return;
          yield* TestClock.withLive(Effect.sleep("2 millis"));
        }
        // Nothing says when this one is stored.
        yield* TestClock.withLive(Effect.sleep("50 millis"));
      }),
    /** For what no command or event reaches. */
    sql: (text) => sql.unsafe(text),
  };
  yield* settle;
  yield* sql`
    INSERT INTO projection_projects
      (project_id, title, workspace_root, scripts_json, created_at, updated_at)
    VALUES ('project:one', 'One', '/workspace', '[]',
      '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z')
  `;
  for (const [index, step] of testCase.prepare.entries()) {
    const [kind] = Object.keys(step);
    yield* Effect.gen(function* () {
      const input = step[kind];
      if (typeof input !== "function") return yield* steps[kind](input);
      yield* steps[kind](input(plain(yield* orchestrator.getThreadProjection("thread:one"))));
    }).pipe(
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
  }
});

const runCase = Effect.fn("runCase")(function* (testCase) {
  const copy = NodePath.join(tmpDir, `${testCase.name}.sqlite`);
  const output = { name: testCase.name, settings: testCase.settings ?? {} };
  const first = Effect.gen(function* () {
    const server = yield* boot(testCase, SqlitePersistence.layerMemory);
    yield* prepare(server, testCase);
    if (testCase.stop === "orderly") {
      const recovery = server.get(Recovery.ProviderRuntimeRecoveryService);
      const sessions = server.get(Sessions.ProviderSessionManagerV2);
      const before = yield* server.snapshot;
      const prepared = yield* server.watch(recovery.prepareForShutdown);
      yield* sessions.shutdown;
      // The sessions' own writes are talia-sessions' work; recovery sees them here.
      const between = yield* server.snapshot;
      const reconciled = yield* server.watch(recovery.reconcile("shutdown"));
      output.shutdown = { before, prepared, between, reconciled };
    }
    yield* server.sql.unsafe(`VACUUM INTO '${copy}'`);
  });
  const second = Effect.gen(function* () {
    // Not `layerFromPath`: its workers inherit `--input-type` and refuse to start.
    const database = NodeSqliteClient.layer({ filename: copy });
    const server = yield* boot(testCase, database);
    const recovery = server.get(Recovery.ProviderRuntimeRecoveryService);
    yield* TestClock.adjust(Duration.millis(testCase.downtime ?? 5000));
    const before = yield* server.snapshot;
    const recovered = yield* server.watch(recovery.recover);
    yield* TestClock.adjust("1 second");
    const again = yield* server.watch(recovery.recover);
    const { threads } = yield* server.snapshot;
    output.startup = { before, recovered, again, after: { threads } };
    // The point of it all: the thread takes a new message.
    output.next = {};
    for (const threadId of testCase.send ?? ["thread:one"]) {
      const messageId = `message:next:${threadId}`;
      const sent = yield* server.orchestrator
        .dispatch(
          decodeCommand({
            type: "message.dispatch",
            commandId: `command:next:${threadId}`,
            threadId,
            messageId,
            text: "And now?",
            attachments: [],
            dispatchMode: { type: "start_immediately" },
            createdBy: "user",
            creationSource: "web",
          }),
        )
        .pipe(Effect.catch((error) => Effect.succeed({ error: String(error.cause ?? error) })));
      const { runs } = yield* server.orchestrator.getThreadProjection(threadId);
      output.next[threadId] =
        sent.error ?? runs.find((run) => run.userMessageId === messageId)?.status ?? "no run";
    }
  });
  yield* Effect.scoped(first);
  yield* Effect.scoped(second);
  return output;
});

const loaded = (await import(NodeUrl.pathToFileURL(casesPath).href)).default;
const known = new Set(loaded.map(({ name }) => `${name}.json`));
if (known.size !== loaded.length) throw new Error("two cases have the same name");
for (const file of NodeFS.readdirSync(outDir)) {
  if (!known.has(file)) console.error(`${file} belongs to no case; delete it`);
}
let failures = 0;
for (const testCase of loaded) {
  if (only.length > 0 && !only.includes(testCase.name)) continue;
  seed = 0x1234_5678;
  try {
    const output = await Effect.runPromise(
      runCase(testCase).pipe(
        Effect.provide(Logger.layer([logger])),
        provideDeterministicTestRuntime,
      ),
    );
    NodeFS.writeFileSync(
      NodePath.join(outDir, `${testCase.name}.json`),
      // The sessions' folder is the only thing with a random name.
      `${JSON.stringify(output).replace(/"[^"]*\/t3-orchestrator-v2-[^"\/]*/g, '"/workspace')}\n`,
    );
    const count = (step) => (step?.writes ?? []).flatMap(({ events }) => events ?? []).length;
    console.log(
      `${testCase.name}: ${count(output.shutdown?.reconciled)} events at stop, ` +
        `${count(output.startup.recovered)} at start, ${count(output.startup.again)} again; ` +
        `next ${JSON.stringify(output.next)}`,
    );
  } catch (error) {
    failures += 1;
    console.error(`${testCase.name}: FAILED: ${error.stack ?? error}`);
  }
}
process.exit(failures === 0 ? 0 : 1);
