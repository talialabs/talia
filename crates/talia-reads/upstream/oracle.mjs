// Builds a database with upstream's projection store, makes a list of reads
// on it, and returns the rows and the answers.
import {
  Contracts,
  Effect,
  EffectOutbox,
  Option,
  ProjectionStore,
  Schema,
  SqlClient,
  withStore,
} from "./lib.mjs";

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

const encodeRequest = Schema.encodeSync(EffectOutbox.OrchestrationEffectRequestV2);

const storedEffect = (effect) => ({
  id: effect.id,
  threadId: effect.threadId,
  request: encodeRequest(effect.request),
  status: effect.status,
  attempts: effect.attemptCount,
  createdAt: effect.createdAt,
});

const isUnsettled = (effect) => effect.status === "pending" || effect.status === "running";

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
const answer = Effect.fn("answer")(function* (store, outbox, call, strings) {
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
    case "folderUsers": {
      const { threads } = yield* store.getRestoreIsolationThreads(call.threadId, "/none");
      const scopes = yield* store.getCheckpointScopeCwds();
      const sessions = yield* store.getLiveSessionCwds();
      return threads.map(({ id, projectId, worktreePath, lineage }) => ({
        id,
        projectId,
        worktreePath,
        parentThreadId: lineage.parentThreadId,
        isSubagent: lineage.relationshipToParent === "subagent",
        folders: [...(scopes.get(id) ?? []), ...(sessions.get(id) ?? [])].map(({ cwd }) => cwd),
      }));
    }
    case "threadsToRecover":
      return yield* store.getRecoveryThreadIds("runtime");
    case "threadsWithUnreadSteers":
      return yield* store.getRecoveryThreadIds("unread-steers");
    case "firstSteers":
      return [...(yield* outbox.firstSteers(call.threadId, call.messageIds)).values()].map(
        storedEffect,
      );
    case "effectCreatedAt": {
      const effect = yield* outbox.get(call.effectId);
      return Option.isSome(effect) ? effect.value.createdAt : { error: "missing" };
    }
    case "messageCount":
      return yield* store.getMessageCount(call.threadId);
    case "effectIsUnsettled":
      return Option.exists(yield* outbox.get(call.effectId), isUnsettled);
    case "commandHasUnsettledEffects":
      return (yield* outbox.listByCommandId(call.commandId)).some(isUnsettled);
    case "storedEffect":
      return Option.getOrNull(Option.map(yield* outbox.get(call.effectId), storedEffect));
    case "commandEffects":
      return (yield* outbox.listByCommandId(call.commandId)).map(storedEffect);
    case "recoveryRecords":
      return encodeRecords(yield* store.getRuntimeRecoveryProjection(call.threadId), strings);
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
    case "visibleItems": {
      const { visibleTurnItems } = yield* store.getThreadProjection(call.threadId);
      return visibleTurnItems
        .filter((row) => row.visibility !== "synthetic")
        .map((row) => strings.of(ENCODERS.turnItems(row.item)));
    }
    case "hasUnsettledCapture":
      return yield* outbox.hasUnsettledCheckpointCapture(call.threadId);
    default:
      throw new Error(`unknown read ${call.read}`);
  }
});

/** The request of an effect whose scenario does not spell one out. */
const requestOf = (effect) =>
  effect.type === "checkpoint.capture"
    ? { type: effect.type, runId: "run:x", scopeId: "scope:x" }
    : { type: effect.type, sourceRunId: "run:x" };

const insertOutbox = (sql, effect) => {
  const epoch = "1970-01-01T00:00:00.000Z";
  return sql`
    INSERT INTO orchestration_v2_effect_outbox (
      effect_id, command_id, thread_id, effect_type, payload_json, status, attempt_count,
      available_at, created_at, updated_at
    ) VALUES (
      ${effect.effectId}, ${effect.commandId ?? `command:${effect.effectId}`}, ${effect.threadId},
      ${effect.type}, ${JSON.stringify(effect.request ?? requestOf(effect))}, ${effect.status},
      ${effect.attempts ?? 0}, ${epoch}, ${effect.createdAt ?? epoch}, ${epoch}
    )
  `;
};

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
      const outbox = yield* EffectOutbox.EffectOutboxV2;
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
        const expect = yield* answer(store, outbox, call, strings).pipe(
          Effect.catchIf(isNotFound, () => Effect.succeed({ error: "notFound" })),
        );
        calls.push({ ...call, expect });
      }
      return { tables, strings: strings.strings, calls };
    }),
  );
