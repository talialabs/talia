// Builds a database with upstream's projection store, makes a list of reads
// on it, and returns the rows and the answers.
import { Contracts, Effect, ProjectionStore, Schema, SqlClient, withStore } from "./lib.mjs";

/** The tables the reads look at, in the order their rows are inserted again. */
const TABLES = [
  "orchestration_v2_projection_threads",
  "orchestration_v2_projection_runs",
  "orchestration_v2_projection_run_attempts",
  "orchestration_v2_projection_nodes",
  "orchestration_v2_projection_subagents",
  "orchestration_v2_projection_provider_sessions",
  "orchestration_v2_projection_provider_session_bindings",
  "orchestration_v2_projection_provider_threads",
  "orchestration_v2_projection_provider_turns",
  "orchestration_v2_projection_runtime_requests",
  "orchestration_v2_projection_messages",
  "orchestration_v2_projection_plans",
  "orchestration_v2_projection_turn_items",
  "orchestration_v2_projection_checkpoint_scopes",
  "orchestration_v2_projection_checkpoints",
  "orchestration_v2_projection_context_handoffs",
  "orchestration_v2_projection_context_transfers",
  "orchestration_v2_effect_outbox",
];

const text = (schema) => Schema.encodeSync(Schema.fromJsonString(schema));

/** How upstream stores each kind of record: without its undefined keys. */
const ENCODERS = {
  thread: text(Contracts.OrchestrationV2AppThreadJson),
  runs: text(Contracts.OrchestrationV2RunJson),
  attempts: text(Contracts.OrchestrationV2RunAttemptJson),
  nodes: text(Contracts.OrchestrationV2ExecutionNodeJson),
  subagents: text(Contracts.OrchestrationV2SubagentJson),
  providerSessions: text(Contracts.OrchestrationV2ProviderSessionJson),
  providerThreads: text(Contracts.OrchestrationV2ProviderThreadJson),
  providerTurns: text(Contracts.OrchestrationV2ProviderTurnJson),
  runtimeRequests: text(Contracts.OrchestrationV2RuntimeRequestJson),
  messages: text(Contracts.OrchestrationV2ConversationMessageJson),
  plans: text(Contracts.OrchestrationV2PlanArtifact),
  turnItems: text(Contracts.OrchestrationV2TurnItemJson),
  checkpointScopes: text(Contracts.OrchestrationV2CheckpointScopeJson),
  checkpoints: text(Contracts.OrchestrationV2CheckpointJson),
  contextHandoffs: text(Contracts.OrchestrationV2ContextHandoffJson),
  contextTransfers: text(Contracts.OrchestrationV2ContextTransferJson),
};

export const FIELDS = Object.keys(ENCODERS).filter((field) => field !== "thread");

const decodeEvent = Schema.decodeUnknownEffect(Contracts.OrchestrationV2DomainEventJson);

const isNotFound = (error) => error?._tag === "ProjectionStoreThreadNotFoundError";

/**
 * Every record is kept once, in `strings`; an answer names it by its index, so
 * that the many reads of one database stay small.
 */
function pool() {
  const strings = [];
  const index = new Map();
  return {
    strings,
    of(value) {
      if (!index.has(value)) {
        index.set(value, strings.length);
        strings.push(value);
      }
      return index.get(value);
    },
  };
}

function encodeRecords(records, strings) {
  return Object.fromEntries(
    Object.entries(records).map(([field, value]) => [
      field,
      field === "thread"
        ? strings.of(ENCODERS.thread(value))
        : value.map((record) => strings.of(ENCODERS[field](record))),
    ]),
  );
}

/** One read; `call.read` names it. */
const answer = Effect.fn("answer")(function* (store, sql, call, strings) {
  const record = (field) => (value) =>
    value === null || value === undefined ? null : strings.of(ENCODERS[field](value));
  switch (call.read) {
    case "threadRecords": {
      const records = yield* store.getThreadRecords(call.threadId, call.fields, call.filter);
      return encodeRecords(records, strings);
    }
    case "hasProviderThread":
      return yield* store.hasProviderThread(call.threadId, call.providerThreadId);
    case "liveNestedThreads":
      return (yield* store.listLiveNestedThreads(call.threadId)).map((each) => [
        each.threadId,
        each.parentThreadId,
      ]);
    case "threadsToRecover":
      return yield* store.getRecoveryThreadIds("runtime");
    // The `createdAt` of `EffectOutbox.get`'s effect, which the column holds.
    case "effectCreatedAt": {
      const rows = yield* sql`
        SELECT created_at FROM orchestration_v2_effect_outbox WHERE effect_id = ${call.effectId}
      `;
      return rows[0]?.created_at ?? { error: "missing" };
    }
    case "messageCount":
      return yield* store.getMessageCount(call.threadId);
    // What `EffectOutbox.get` and `listByCommandId` are asked for. Their rows
    // carry payloads this database does not have, so the SQL is repeated here.
    case "effectIsUnsettled": {
      const rows = yield* sql`
        SELECT 1 FROM orchestration_v2_effect_outbox
        WHERE effect_id = ${call.effectId} AND status IN ('pending', 'running')
      `;
      return rows.length > 0;
    }
    case "commandHasUnsettledEffects": {
      const rows = yield* sql`
        SELECT 1 FROM orchestration_v2_effect_outbox
        WHERE command_id = ${call.commandId} AND status IN ('pending', 'running')
      `;
      return rows.length > 0;
    }
    case "findThread":
      return record("thread")(yield* store.findThread(call.threadId));
    case "turnStart": {
      const { omittedCompletedRuns, hasConversation, routableSubagents, ...records } =
        yield* store.getTurnStartContext(call.threadId, call.runId);
      return {
        omittedCompletedRuns,
        hasConversation,
        routableSubagents,
        records: encodeRecords(records, strings),
      };
    }
    case "turnItem":
      return record("turnItems")(
        yield* store.getTurnItem({ threadId: call.threadId, itemId: call.itemId }),
      );
    case "nextTurnItemOrdinal":
      return yield* store.getNextTurnItemOrdinal(call.threadId);
    case "appOwnedChildren":
      return yield* store.listAppOwnedChildThreadIds(call.threadId);
    case "hasUnsettledCapture": {
      // `hasUnsettledCheckpointCapture`, `EffectOutbox.ts:605-624`.
      const rows = yield* sql`
        SELECT 1 FROM orchestration_v2_effect_outbox
        WHERE thread_id = ${call.threadId} AND status IN ('pending', 'running')
          AND effect_type = 'checkpoint.capture'
        LIMIT 1
      `;
      return rows.length > 0;
    }
    default:
      throw new Error(`unknown read ${call.read}`);
  }
});

const insertOutbox = (sql, effect) => sql`
  INSERT INTO orchestration_v2_effect_outbox (
    effect_id, command_id, thread_id, effect_type, payload_json, status, attempt_count,
    available_at, created_at, updated_at
  ) VALUES (
    ${effect.effectId}, ${`command:${effect.effectId}`}, ${effect.threadId}, ${effect.type},
    '{}', ${effect.status}, 0, ${"1970-01-01T00:00:00.000Z"},
    ${effect.createdAt ?? "1970-01-01T00:00:00.000Z"}, ${"1970-01-01T00:00:00.000Z"}
  )
`;

const dump = Effect.fn("dump")(function* (sql) {
  const tables = {};
  for (const table of TABLES) {
    // Generated columns are computed again on insert.
    const columns = (yield* sql.unsafe(`PRAGMA table_xinfo(${table})`))
      .filter((column) => column.hidden === 0)
      .map((column) => column.name);
    const rows = yield* sql.unsafe(`SELECT ${columns.join(", ")} FROM ${table} ORDER BY rowid`);
    if (rows.length === 0) continue;
    tables[table] = { columns, rows: rows.map((row) => columns.map((column) => row[column])) };
  }
  return tables;
});

export const run = (scenario) =>
  withStore(
    Effect.gen(function* () {
      const store = yield* ProjectionStore.ProjectionStoreV2;
      const sql = yield* SqlClient.SqlClient;
      for (const [index, event] of scenario.events.entries()) {
        const decoded = yield* decodeEvent(event).pipe(
          Effect.mapError((cause) => new Error(`${scenario.name} event ${index}: ${cause}`)),
        );
        yield* store.apply(decoded);
      }
      for (const effect of scenario.outbox ?? []) yield* insertOutbox(sql, effect);
      const tables = yield* dump(sql);
      const strings = pool();
      const calls = [];
      for (const call of scenario.calls) {
        const expect = yield* answer(store, sql, call, strings).pipe(
          Effect.catchIf(isNotFound, () => Effect.succeed({ error: "notFound" })),
        );
        calls.push({ ...call, expect });
      }
      return { tables, strings: strings.strings, calls };
    }),
  );
