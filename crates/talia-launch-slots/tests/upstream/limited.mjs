// Asks upstream which threads a limit still stops when the server starts
// (`getLimitRecoveryCandidates` with `activeLimitsOnly`), over made-up threads,
// and writes down the answers and the statement, which the crate runs as it
// stands.
//
//   . scripts/upstream-env.sh
//   node crates/talia-launch-slots/tests/upstream/limited.mjs
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import {
  DateTime,
  Effect,
  Layer,
  load,
  run,
  SqlClient,
  Statement,
  TestClock,
} from "../../../talia-settlement/tests/upstream/lib.mjs";

const home = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-limited-"));
process.env.HOME = home;

const F = await load("testkit/PersistenceFixtures.ts");
const ProjectionStore = await load("src/orchestration-v2/ProjectionStore.ts");
const EventSink = await load("src/orchestration-v2/EventSink.ts");

const crate = NodePath.join(import.meta.dirname, "../..");
const HOUR = 60 * 60 * 1000;
const NOW = Date.parse("2026-06-10T12:00:00.000Z");
/** `hours` from now; negative is in the past. */
const at = (hours) => new Date(NOW + hours * HOUR).toISOString();
const time = (hours) => DateTime.makeUnsafe(at(hours));

const events = [];
let number = 0;
const eid = () => `event:${++number}`;

const thread = (id, overrides = {}) => {
  events.push(
    F.threadCreatedEvent(
      eid(),
      F.makeThread(id, time(-500), {
        projectId: "project:one",
        title: id,
        lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: id },
        ...overrides,
      }),
    ),
  );
};

/** A run that ended at `ended` hours and, when `failure` is given, with it. */
const turn = (id, n, ended, failure, { root = true, ...overrides } = {}) => {
  const node = `node:${id}:${n}`;
  const runId = `run:${id}:${n}`;
  events.push(
    F.runEvent(
      eid(),
      "run.created",
      F.makeRun(id, runId, time(ended - 0.5), {
        ordinal: n,
        status: failure ? "failed" : "completed",
        rootNodeId: node,
        startedAt: time(ended - 0.5),
        completedAt: time(ended),
        ...overrides,
      }),
    ),
  );
  if (!failure) return;
  events.push(
    F.turnItemUpdatedEvent(eid(), {
      id: `item:${id}:${n}`,
      type: "error",
      threadId: id,
      runId,
      nodeId: root ? node : "node:elsewhere",
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: n * 100,
      status: "failed",
      title: null,
      startedAt: time(ended),
      completedAt: time(ended),
      updatedAt: time(ended),
      failure: { message: "Usage limit reached.", code: null, retryable: false, ...failure },
    }),
  );
};

const limit = (reset) => ({
  class: "usage_limit",
  ...(reset === null ? {} : { resetAt: at(reset) }),
});
const stopped = (id, ended, reset, overrides = {}, ofRun = {}) => {
  thread(id, overrides);
  turn(id, 1, ended, limit(reset), ofRun);
};
const session = (id, lastError) => {
  events.push({
    id: eid(),
    type: "provider-session.attached",
    threadId: id,
    occurredAt: time(-1),
    providerInstanceId: "codex",
    payload: F.makeProviderSession(`session:${id}`, time(-1), { lastError }),
  });
};

stopped("thread:to-come", -1, 2);
stopped("thread:to-come-late", -200, 24);
stopped("thread:over", -3, -1);
stopped("thread:no-reset", -1, null);
stopped("thread:no-reset-six-days", -24 * 6, null);
stopped("thread:no-reset-eight-days", -24 * 8, null);
stopped("thread:not-ended", -1, 2, {}, { completedAt: null });
stopped("thread:not-ended-no-reset", -1, null, {}, { completedAt: null });
stopped("thread:other-model", -1, 3, {}, {
  modelSelection: { instanceId: "codex", model: "another-model" },
});
// Not left out here, although nothing goes on in them by itself.
stopped("thread:settled", -1, 2, { settledOverride: "settled", settledAt: time(-1) });
stopped("thread:archived", -1, 2, { archivedAt: time(-1) });
stopped("thread:deleted", -1, 2, { deletedAt: time(-1) });
// The thread runs on another account now.
stopped("thread:other-instance", -1, 2, { providerInstanceId: "claudeAgent" });
stopped("thread:elsewhere", -1, 2, {}, { root: false });
stopped("thread:session-same", -1, 2);
session("thread:session-same", "Usage limit reached.");
stopped("thread:session-other", -1, 2);
session("thread:session-other", "The process ended.");
thread("thread:other-failure");
turn("thread:other-failure", 1, -1, { class: "provider_error", resetAt: at(2) });
stopped("thread:went-on", -2, 2);
turn("thread:went-on", 2, -1, null);
stopped("thread:refused", -2, -1.5);
turn("thread:refused", 2, -1, limit(null), {
  usageLimitContinuationOfRunId: "run:thread:refused:1",
});
stopped("thread:cancelled-unstarted", -2, 2);
turn("thread:cancelled-unstarted", 2, -1, null, { status: "cancelled", startedAt: null });

const statements = [];
const captured = (effect) =>
  effect.pipe(
    Effect.provideService(Statement.CurrentTransformer, (statement) =>
      Effect.sync(() => {
        const [text, parameters] = statement.compile();
        statements.push({ text, parameters });
        return statement;
      }),
    ),
  );

const TABLES = [
  "orchestration_v2_projection_threads",
  "orchestration_v2_projection_runs",
  "orchestration_v2_projection_turn_items",
  "orchestration_v2_projection_provider_sessions",
  "orchestration_v2_projection_provider_session_bindings",
];

const record = Effect.gen(function* () {
  yield* TestClock.setTime(NOW);
  const sink = yield* EventSink.EventSinkV2;
  const store = yield* ProjectionStore.ProjectionStoreV2;
  const sql = yield* SqlClient.SqlClient;
  for (const event of events) yield* sink.write({ events: [event] });
  const tables = [];
  for (const table of TABLES) {
    const info = yield* sql.unsafe(`PRAGMA table_info(${table})`);
    const columns = info.map((column) => column.name);
    const rows = yield* sql.unsafe(`SELECT ${columns.join(", ")} FROM ${table} ORDER BY rowid`);
    tables.push({ table, columns, rows: rows.map((row) => columns.map((column) => row[column])) });
  }
  const answers = [];
  for (const hours of [-1.6, 0, 2.5, 48]) {
    const found = yield* captured(
      store.getLimitRecoveryCandidates({
        now: time(hours),
        autoResume: false,
        snooze: false,
        activeLimitsOnly: true,
      }),
    );
    // As ProviderRuntimeRecoveryService hands them to `observe`.
    answers.push({
      now: NOW + hours * HOUR,
      limits: found.map((one) => ({
        thread: one.id,
        instance: one.providerInstanceId,
        resetAt: one.usageLimitResetAt ?? null,
        model: one.latestRunModel,
        at: DateTime.toEpochMillis(one.latestRunCompletedAt ?? one.updatedAt),
      })),
    });
  }
  const { text, parameters } = statements.find(({ text }) => text.includes("refusals"));
  if (parameters.some((value) => value !== at(-1.6))) throw new Error(`more than now: ${parameters}`);
  return { text, fixture: { tables, answers } };
});

const layers = F.makePersistenceLayers();
const { text, fixture } = await run(
  record.pipe(Effect.provide(Layer.mergeAll(layers.layerAll, TestClock.layer()))),
);
NodeFS.writeFileSync(
  NodePath.join(crate, "src/sql/limited.sql"),
  "-- Upstream's statement, written by tests/upstream/limited.mjs.\n" +
    text.replaceAll("?", "?1").replace(/[ \t]+$/gm, "") +
    "\n",
);
NodeFS.writeFileSync(
  NodePath.join(crate, "tests/fixtures/limited.json"),
  // Upstream's rows name the folder this runs in.
  `${JSON.stringify(fixture).replaceAll(process.cwd(), "/work/project")}\n`,
);
NodeFS.rmSync(home, { recursive: true, force: true });
for (const { limits } of fixture.answers) console.log(limits.map(({ thread }) => thread).join(" "));
process.exit(0);
