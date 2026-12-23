// Records which effects upstream's outbox hands out while it holds delegated
// tasks back, over invented rows, for tests/it/delegates.rs:
//
//   . scripts/upstream-env.sh && node crates/talia-log/upstream/delegates.mjs
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

import { Effect, Layer, References, upstreamModule } from "../../talia-store/upstream/lib.mjs";

const DateTime = await upstreamModule("node_modules/effect/dist/DateTime.js");
const Option = await upstreamModule("node_modules/effect/dist/Option.js");
const Exit = await upstreamModule("node_modules/effect/dist/Exit.js");
const TestClock = await upstreamModule("node_modules/effect/dist/testing/TestClock.js");
const SqlClient = await upstreamModule("node_modules/effect/dist/sql/SqlClient.js");
const Sqlite = await upstreamModule("src/persistence/Sqlite.ts");
const EffectOutbox = await upstreamModule("src/orchestration-v2/EffectOutbox.ts");

const WORLDS = 25;
const NOW = Date.parse("2026-12-22T10:00:00.000Z");
const iso = (offset) => new Date(NOW + offset).toISOString();

const random = (seed) => () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};

const INSTANCES = ["codex", "claude_work"];
const MODELS = ["m1", "m2"];

/** The columns a query reads; `insert` fills in the others. */
const world = (seed) => {
  const next = random(seed);
  const pick = (...values) => values[Math.floor(next() * values.length)];
  const rows = [];
  const count = 4 + Math.floor(next() * 5);
  for (let n = 0; n < count; n++) {
    const kind = pick("person", "subagent", "subagent", "delegated", "delegated", "fork");
    const thread = {
      ...(kind === "subagent" || kind === "fork" ? { lineage: { relationshipToParent: kind } } : {}),
      ...(kind === "delegated" ? { delegatedFrom: { threadId: "thread:lead" } } : {}),
    };
    rows.push([
      "orchestration_v2_projection_threads",
      { thread_id: `thread:${n}`, payload_json: JSON.stringify(thread) },
    ]);
    const message = { createdBy: pick("agent", "agent", "agent", "user") };
    rows.push([
      "orchestration_v2_projection_messages",
      { message_id: `message:${n}`, thread_id: `thread:${n}`, payload_json: JSON.stringify(message) },
    ]);
    const run = {
      userMessageId: `message:${n}`,
      modelSelection: { instanceId: "ignored", model: pick(...MODELS) },
    };
    rows.push([
      "orchestration_v2_projection_runs",
      {
        run_id: `run:${n}`,
        thread_id: `thread:${n}`,
        ordinal: 1,
        provider_instance_id: pick(...INSTANCES),
        status: pick("starting", "starting", "running"),
        payload_json: JSON.stringify(run),
      },
    ]);
    const type = pick(
      "provider-turn.start", "provider-turn.start", "provider-turn.start",
      "provider-turn.restart", "checkpoint.capture",
    );
    const status = pick("pending", "pending", "pending", "running");
    const request =
      type === "checkpoint.capture"
        ? { type, runId: `run:${n}`, scopeId: "scope:1" }
        : type === "provider-turn.start"
          ? { type, runId: `run:${n}` }
          : { type, runId: `run:${n}`, attemptId: `attempt:${n}`, providerThreadId: "p:1" };
    rows.push([
      "orchestration_v2_effect_outbox",
      {
        effect_id: `effect:${n}`,
        command_id: "command:x",
        thread_id: `thread:${n}`,
        effect_type: type,
        payload_json: JSON.stringify(request),
        status,
        attempt_count: status === "running" ? 1 : 0,
        available_at: iso(pick(-3000, -2000, -1000, 60_000)),
        created_at: iso(-5000 + n),
        updated_at: iso(-5000 + n),
        lease_owner: status === "running" ? "worker:1" : null,
      },
    ]);
  }
  const filter = () =>
    pick("none", "all", "blocks", "blocks", "blocks") === "blocks"
      ? Array.from({ length: Math.floor(next() * 3) }, () => [
          pick(...INSTANCES),
          pick(null, ...MODELS),
        ])
      : pick("none", "all");
  const steps = Array.from({ length: 10 }, () =>
    next() < 0.3
      ? {
          op: "wait",
          effect: `effect:${Math.floor(next() * count)}`,
          worker: pick("worker:1", "worker:1", "worker:2"),
          waiting: next() < 0.6,
        }
      : { op: "look", filter: filter(), claim: next() < 0.5 },
  );
  return { rows, steps };
};

/** NOT NULL columns the query does not read get a value of their type. */
const insert = Effect.fnUntraced(function* (sql, [table, row]) {
  const columns = yield* sql.unsafe(`PRAGMA table_info(${table})`, []);
  const full = { ...row };
  for (const { name, notnull, dflt_value, type } of columns) {
    if (name in full || !notnull || dflt_value !== null) continue;
    full[name] = type === "INTEGER" ? 0 : "";
  }
  const names = Object.keys(full);
  yield* sql.unsafe(
    `INSERT INTO ${table} (${names.join(", ")}) VALUES (${names.map(() => "?").join(", ")})`,
    Object.values(full),
  );
  return [table, full];
});

const TABLES = ["runs", "messages", "threads"].map((name) => `orchestration_v2_projection_${name}`);

const record = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const outbox = yield* EffectOutbox.EffectOutboxV2;
  yield* TestClock.setTime(NOW);
  const recorded = [];
  for (let seed = 1; seed <= WORLDS; seed++) {
    for (const table of [...TABLES, "orchestration_v2_effect_outbox"]) {
      yield* sql.unsafe(`DELETE FROM ${table}`, []);
    }
    const { rows, steps } = world(seed);
    const stored = [];
    for (const row of rows) stored.push(yield* insert(sql, row));
    for (const step of steps) {
      if (step.op === "wait") {
        const { effect: effectId, worker: workerId, waiting } = step;
        const exit = yield* Effect.exit(outbox.setResendWaiting({ effectId, workerId, waiting }));
        step.owned = Exit.isSuccess(exit);
      } else {
        const delegateFilter =
          step.filter === "none" ? undefined : step.filter === "all" ? "foreground" : step.filter;
        const options = { lane: "turns", ...(delegateFilter ? { delegateFilter } : {}) };
        const due = yield* outbox.nextClaimableAt(options);
        step.due = Option.match(due, { onNone: () => null, onSome: DateTime.formatIso });
        if (step.claim) {
          const claimed = yield* outbox.claimNext({ ...options, workerId: "worker:1" });
          step.claimed = Option.match(claimed, { onNone: () => null, onSome: ({ id }) => id });
        }
      }
      const counts = yield* sql.unsafe(
        "SELECT effect_id || ' ' || status || ' ' || attempt_count AS line FROM orchestration_v2_effect_outbox ORDER BY effect_id",
        [],
      );
      step.after = counts.map(({ line }) => line);
    }
    recorded.push({ rows: stored, steps });
  }
  return recorded;
});

const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-log-delegates-"));
try {
  const layer = EffectOutbox.layer.pipe(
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
  const fixture = NodePath.join(
    NodePath.dirname(NodeURL.fileURLToPath(import.meta.url)),
    "../tests/fixtures/delegates.json",
  );
  NodeFS.writeFileSync(
    fixture,
    `[\n${recorded.map((entry) => JSON.stringify(entry)).join(",\n")}\n]\n`,
  );
  const looks = recorded.flatMap(({ steps }) => steps);
  console.log(`${recorded.length} worlds, ${looks.length} steps,`,
    `${looks.filter(({ claimed }) => claimed).length} claims,`,
    `${looks.filter(({ claimed }) => claimed === null).length} without one,`,
    `${looks.filter(({ owned }) => owned).length} waits owned`);
} finally {
  NodeFS.rmSync(directory, { recursive: true, force: true });
}
