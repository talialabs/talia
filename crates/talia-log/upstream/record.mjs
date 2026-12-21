// Runs a scenario through upstream's EventSink and EffectOutbox and records what
// each step did to the database, for tests/it/parity.rs:
//
//   . scripts/upstream-env.sh && node crates/talia-log/upstream/record.mjs
//
// Besides the tables a commit writes, it records the read-table rows that
// upstream's sink checks, so that talia's test can put them there itself: what
// is compared is the sink and the outbox, not the fold.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

import { Effect, Layer, References, upstreamModule } from "../../talia-store/upstream/lib.mjs";
import { steps } from "./scenario.mjs";

const DateTime = await upstreamModule("node_modules/effect/dist/DateTime.js");
const Option = await upstreamModule("node_modules/effect/dist/Option.js");
const Schema = await upstreamModule("node_modules/effect/dist/Schema.js");
const TestClock = await upstreamModule("node_modules/effect/dist/testing/TestClock.js");
const SqlClient = await upstreamModule("node_modules/effect/dist/sql/SqlClient.js");
const Contracts = await upstreamModule("node_modules/@t3tools/contracts/src/index.ts");
const NodeCrypto = await upstreamModule("node_modules/@effect/platform-node/dist/NodeCrypto.js");
const Sqlite = await upstreamModule("src/persistence/Sqlite.ts");
const EventSink = await upstreamModule("src/orchestration-v2/EventSink.ts");
const EventStore = await upstreamModule("src/orchestration-v2/EventStore.ts");
const ProjectionStore = await upstreamModule("src/orchestration-v2/ProjectionStore.ts");
const EffectOutbox = await upstreamModule("src/orchestration-v2/EffectOutbox.ts");

/** Tables the sink reads to decide, by primary key. */
const CHECKED = {
  orchestration_v2_projection_threads: "thread_id",
  orchestration_v2_projection_runs: "run_id",
  orchestration_v2_projection_nodes: "node_id",
  orchestration_v2_projection_provider_threads: "provider_thread_id",
  orchestration_v2_projection_turn_items: "turn_item_id",
  orchestration_v2_projection_subagents: "subagent_id",
  orchestration_v2_projection_runtime_requests: "runtime_request_id",
  orchestration_v2_projection_context_transfers: "context_transfer_id",
};

/** Tables a commit writes. */
const WRITTEN = {
  orchestration_events: "sequence",
  orchestration_command_receipts: "command_id",
  orchestration_v2_effect_outbox: "effect_id",
  orchestration_v2_turn_item_positions: "thread_id, ordinal",
};

const decodeEvent = Schema.decodeUnknownSync(Contracts.OrchestrationV2DomainEventJson);
const events = (step) => (step.events ?? []).map((event) => decodeEvent(event));
const date = (text) => DateTime.makeUnsafe(text);
const effects = (step) => step.effects ?? [];
const storedSequences = (stored) => stored.map((event) => event.sequence);

const run = (step) =>
  Effect.gen(function* () {
    const sink = yield* EventSink.EventSinkV2;
    const outbox = yield* EffectOutbox.EffectOutboxV2;
    const commandId = step.commandId === undefined ? {} : { commandId: step.commandId };
    const cancel =
      step.cancel === undefined ? {} : { cancelUnsettledEffects: step.cancel };
    switch (step.op) {
      case "commit": {
        const result = yield* sink.commitCommand({
          commandId: step.commandId,
          threadId: step.threadId,
          commandType: step.commandType,
          acceptedAt: date(step.at),
          events: events(step),
          effects: effects(step),
          ...cancel,
          ...(step.delegatedRun === undefined
            ? {}
            : { updateDelegatedCompletionOnlyRunId: step.delegatedRun }),
        });
        return {
          committed: result.committed,
          status: result.receipt.status,
          sequences: storedSequences(result.storedEvents),
          cancelled: result.cancelledEffectCount,
        };
      }
      case "reject": {
        const receipt = yield* sink.commitRejectedCommand({
          commandId: step.commandId,
          threadId: step.threadId,
          commandType: step.commandType,
          rejectedAt: date(step.at),
          error: step.error,
        });
        return { status: receipt.status };
      }
      case "write": {
        const input = {
          ...commandId,
          events: events(step),
          ...(step.onlyIf === undefined ? {} : { onlyIf: Effect.succeed(step.onlyIf) }),
          ...(step.unlessNativeThreadOwned === undefined
            ? {}
            : { unlessNativeThreadOwned: step.unlessNativeThreadOwned }),
          ...(step.guardCancellations ? { guardPendingRequestCancellations: true } : {}),
        };
        const withEffects =
          step.effects !== undefined || step.delegatedOnly || step.keepContextUsage;
        const stored = withEffects
          ? yield* sink.writeWithEffects({
              ...input,
              effects: effects(step),
              ...(step.delegatedOnly ? { updateDelegatedCompletionOnly: true } : {}),
              ...(step.keepContextUsage ? { keepStoredContextUsage: true } : {}),
            })
          : yield* sink.write({
              ...input,
              ...(step.skipUnchangedNode ? { skipUnchangedNode: true } : {}),
              ...(step.moveTurnItemToEnd === undefined
                ? {}
                : { moveTurnItemToEnd: step.moveTurnItemToEnd }),
            });
        return { sequences: storedSequences(stored) };
      }
      case "writeIfRunCurrent": {
        const result = yield* sink.writeIfRunCurrent({
          ...commandId,
          ...cancel,
          threadId: step.threadId,
          runId: step.runId,
          activeAttemptId: step.attemptId,
          expectedStatus: step.status,
          ...(step.unlessInterrupt === undefined
            ? {}
            : { unlessInterruptRequested: step.unlessInterrupt }),
          events: events(step),
          effects: effects(step),
        });
        return { committed: result.committed, sequences: storedSequences(result.storedEvents) };
      }
      case "writeIfProviderThreadOwner": {
        const result = yield* sink.writeIfProviderThreadOwner({
          providerThreadId: step.providerThreadId,
          runId: step.runId,
          activeAttemptId: step.attemptId,
          expectedLastRunOrdinal: step.lastRunOrdinal,
          events: events(step),
        });
        return { committed: result.committed, sequences: storedSequences(result.storedEvents) };
      }
      case "writeIfUnchanged": {
        // The expected record, decoded as the payload of an event of its kind.
        const expected = decodeEvent({
          id: "event:expected",
          threadId: "thread:a",
          occurredAt: step.at,
          type: step.type,
          payload: step.expected,
        }).payload;
        const write = {
          "provider-thread.updated": sink.writeIfProviderThreadUnchanged,
          "turn-item.updated": sink.writeIfTurnItemUnchanged,
          "subagent.updated": sink.writeIfSubagentUnchanged,
        }[step.type];
        const result = yield* write({ expected, events: events(step) });
        return { committed: result.committed, sequences: storedSequences(result.storedEvents) };
      }
      case "claim": {
        const claimed = yield* outbox.claimNext({ lane: step.lane, workerId: step.worker });
        return Option.match(claimed, {
          onNone: () => ({ claimed: null }),
          onSome: (effect) => ({ claimed: effect.id, attempt: effect.attemptCount }),
        });
      }
      case "succeed":
        return { owned: yield* outbox.succeed({ effectId: step.id, workerId: step.worker }) };
      case "retry":
        return {
          owned: yield* outbox.retry({
            effectId: step.id,
            workerId: step.worker,
            error: step.error,
            delayMs: step.delayMs,
          }),
        };
      case "fail":
        return {
          owned: yield* outbox.fail({
            effectId: step.id,
            workerId: step.worker,
            error: step.error,
          }),
        };
      case "reconcile":
        return yield* outbox.reconcileAfterProcessLoss;
      default:
        throw new Error(`unknown step ${step.op}`);
    }
  });

const rows = (sql, table, key) => sql.unsafe(`SELECT * FROM ${table} ORDER BY ${key}`, []);

const record = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const seen = new Map();
  const recorded = [];
  for (const [index, step] of steps.entries()) {
    yield* TestClock.setTime(Date.parse(step.at));
    const result = yield* run(step).pipe(
      Effect.mapError((error) => new Error(`step ${index} (${step.op}): ${error.message ?? error}`)),
    );
    const changed = {};
    for (const [table, key] of Object.entries(CHECKED)) {
      for (const row of yield* rows(sql, table, key)) {
        const id = `${table}/${row[key]}`;
        const text = JSON.stringify(row);
        if (seen.get(id) === text) continue;
        seen.set(id, text);
        (changed[table] ??= []).push(row);
      }
    }
    const written = {};
    for (const [table, key] of Object.entries(WRITTEN)) {
      written[table] = yield* rows(sql, table, key);
    }
    recorded.push({ step, result, written, changed });
  }
  return recorded;
});

const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-log-record-"));
try {
  const stores = Layer.mergeAll(
    EventStore.layer,
    ProjectionStore.layer.pipe(Layer.provide(NodeCrypto.layerDigest)),
    EffectOutbox.layer,
  );
  const layer = EventSink.layer.pipe(
    Layer.provideMerge(stores),
    Layer.provideMerge(Sqlite.layerFromPath(NodePath.join(directory, "state.sqlite"))),
  );
  const nodeServices = await upstreamModule(
    "node_modules/@effect/platform-node/dist/NodeServices.js",
  );
  const recorded = await Effect.runPromise(
    record.pipe(
      Effect.provide(layer),
      Effect.provide(TestClock.layer()),
      Effect.provide(nodeServices.layer),
      Effect.provideService(References.MinimumLogLevel, "Error"),
      Effect.scoped,
    ),
  );
  // Only what changed since the step before, so that the file stays small.
  let previous = {};
  for (const entry of recorded) {
    const delta = {};
    for (const [table, all] of Object.entries(entry.written)) {
      const before = new Set((previous[table] ?? []).map((row) => JSON.stringify(row)));
      const rowsNow = all.filter((row) => !before.has(JSON.stringify(row)));
      if (rowsNow.length > 0) delta[table] = rowsNow;
    }
    previous = entry.written;
    entry.written = delta;
  }
  const fixture = NodePath.join(
    NodePath.dirname(NodeURL.fileURLToPath(import.meta.url)),
    "../tests/fixtures/sink.json",
  );
  NodeFS.mkdirSync(NodePath.dirname(fixture), { recursive: true });
  NodeFS.writeFileSync(
    fixture,
    `[\n${recorded.map((entry) => JSON.stringify(entry)).join(",\n")}\n]\n`,
  );
  console.log(`${recorded.length} steps`);
} finally {
  NodeFS.rmSync(directory, { recursive: true, force: true });
}
