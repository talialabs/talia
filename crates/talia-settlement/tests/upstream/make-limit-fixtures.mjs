// Runs upstream's queries for threads a usage limit stopped, and its
// `limitRecoveryCommand`, over made-up threads, and writes down what they
// answer. Also writes down the statements, which the crate runs as they stand.
// Everything here is invented.
//
//   . scripts/upstream-env.sh
//   node crates/talia-settlement/tests/upstream/make-limit-fixtures.mjs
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
} from "./lib.mjs";

const home = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-limit-fixtures-"));
process.env.HOME = home;

const F = await load("testkit/PersistenceFixtures.ts");
const ProjectionStore = await load("src/orchestration-v2/ProjectionStore.ts");
const EventSink = await load("src/orchestration-v2/EventSink.ts");
const { limitRecoveryCommand } = await load("src/orchestration-v2/usageLimitRecovery.ts");

const crate = NodePath.join(import.meta.dirname, "../..");
const HOUR = 60 * 60 * 1000;
const NOW = Date.parse("2026-06-10T12:00:00.000Z");
/** `hours` from now; negative is in the past. */
const at = (hours) => new Date(NOW + hours * HOUR).toISOString();
const time = (hours) => DateTime.makeUnsafe(at(hours));

let events = [];
let number = 0;
const eid = () => `event:${++number}`;
const runId = (id, n) => `run:${id}:${n}`;

const thread = (id, overrides = {}) => {
  events.push(
    F.threadCreatedEvent(
      eid(),
      F.makeThread(id, time(-100), {
        projectId: "project:one",
        title: id,
        lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: id },
        ...overrides,
      }),
    ),
  );
};

/** A run that ended at `ended` hours and, when `failure` is given, with it. */
const turn = (id, n, ended, failure, overrides = {}) => {
  const root = `node:${id}:${n}`;
  const status = failure ? "failed" : "completed";
  events.push(
    F.runEvent(
      eid(),
      "run.created",
      F.makeRun(id, runId(id, n), time(ended - 0.5), {
        ordinal: n,
        status,
        rootNodeId: root,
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
      runId: runId(id, n),
      nodeId: root,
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

const recovery = (id, reset, more = {}) => ({
  runId: runId(id, 1),
  resetAt: at(reset),
  autoResume: true,
  snooze: false,
  requestId: "command:arm",
  ...more,
});

/** A thread a limit stopped `ended` hours ago, which resets at `reset`. */
const stopped = (id, ended, reset, overrides = {}) => {
  thread(id, overrides);
  turn(id, 1, ended, limit(reset));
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

stopped("thread:new", -1, 2);
stopped("thread:new-past", -3, -1);
stopped("thread:new-overdue", -50, -25);
stopped("thread:no-reset", -1, null);
stopped("thread:reset-before-end", -1, -2);
stopped("thread:armed", -1, 2, { limitRecovery: recovery("thread:armed", 2) });
stopped("thread:armed-due", -3, -1, { limitRecovery: recovery("thread:armed-due", -1) });
stopped("thread:armed-legacy", -3, -1, {
  limitRecovery: { ...recovery("thread:armed-legacy", -1), requestId: undefined },
});
stopped("thread:armed-off", -3, -1, {
  limitRecovery: recovery("thread:armed-off", -1, { autoResume: false }),
});
stopped("thread:armed-other-reset", -1, 3, {
  limitRecovery: recovery("thread:armed-other-reset", 2),
});
stopped("thread:armed-other-run", -1, 3, {
  limitRecovery: recovery("thread:armed-other-run", 3, { runId: "run:gone" }),
});
stopped("thread:due-snoozed", -3, -1, {
  limitRecovery: recovery("thread:due-snoozed", -1),
  snoozedUntil: time(5),
  snoozedAt: time(-1),
});
stopped("thread:due-woken", -3, -2, {
  limitRecovery: recovery("thread:due-woken", -2),
  snoozedUntil: time(-1),
  snoozedAt: time(-2),
});
stopped("thread:settled", -1, 2, { settledOverride: "settled", settledAt: time(-1) });
stopped("thread:kept-active", -1, 2, { settledOverride: "active" });
stopped("thread:archived", -1, 2, { archivedAt: time(-1) });
stopped("thread:other-instance", -1, 2, { providerInstanceId: "claudeAgent" });
stopped("thread:question", -1, 2);
events.push({
  id: eid(),
  type: "runtime-request.updated",
  threadId: "thread:question",
  nodeId: "node:question",
  occurredAt: time(-1),
  payload: {
    id: "request:question",
    nodeId: "node:question",
    providerTurnId: null,
    nativeRequestRef: null,
    kind: "user_input",
    status: "pending",
    responseCapability: { type: "message" },
    createdAt: time(-1),
    resolvedAt: null,
  },
});
stopped("thread:session-same", -1, 2);
session("thread:session-same", "Usage limit reached.");
stopped("thread:session-other", -1, 2);
session("thread:session-other", "The process ended.");

thread("thread:other-failure");
turn("thread:other-failure", 1, -1, { class: "provider_error", resetAt: at(2) });
stopped("thread:went-on", -2, 2);
turn("thread:went-on", 2, -1, null);

// A continuation that the limit refused again, and no later reset: it is tried
// again after a while, three times.
const chain = (id, length, lastEnded, overrides = {}) => {
  thread(id, overrides);
  turn(id, 1, lastEnded - length, limit(lastEnded - length + 0.25));
  for (let n = 2; n <= length + 1; n += 1) {
    turn(id, n, lastEnded - (length + 1 - n), limit(null), {
      usageLimitContinuationOfRunId: runId(id, n - 1),
    });
  }
};
chain("thread:refused-once", 1, -0.01);
chain("thread:refused-twice", 2, -0.01);
chain("thread:refused-three-times", 3, -0.01);
chain("thread:refused-four-times", 4, -0.01);
chain("thread:refused-carries", 1, -0.01, {
  limitRecovery: recovery("thread:refused-carries", -0.75),
});

const subagentOf = (id, parent) => ({
  lineage: { parentThreadId: parent, relationshipToParent: "subagent", rootThreadId: parent },
  createdBy: "agent",
  creationSource: "mcp",
});
stopped("thread:child-of-settled", -1, 2, subagentOf("thread:child-of-settled", "thread:settled"));
stopped("thread:child-of-open", -1, 2, subagentOf("thread:child-of-open", "thread:new"));
stopped("thread:child-armed-of-settled", -1, 2, {
  ...subagentOf("thread:child-armed-of-settled", "thread:settled"),
  limitRecovery: recovery("thread:child-armed-of-settled", 2),
});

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
  "orchestration_v2_projection_runtime_requests",
  "orchestration_v2_projection_provider_sessions",
  "orchestration_v2_projection_provider_session_bindings",
];

const dump = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const tables = [];
  for (const table of TABLES) {
    const info = yield* sql.unsafe(`PRAGMA table_info(${table})`);
    const columns = info.map((column) => column.name);
    const rows = yield* sql.unsafe(`SELECT ${columns.join(", ")} FROM ${table} ORDER BY rowid`);
    tables.push({ table, columns, rows: rows.map((row) => columns.map((column) => row[column])) });
  }
  return tables;
});

const millis = (value) =>
  value === undefined || value === null ? value : DateTime.toEpochMillis(value);
const row = (candidate) => ({
  id: candidate.id,
  runId: candidate.latestRunId,
  resetAt: candidate.usageLimitResetAt ?? null,
  requestedAt: millis(candidate.latestRunRequestedAt),
  completedAt: millis(candidate.latestRunCompletedAt),
  refusedOf: candidate.refusedContinuationOfRunId ?? null,
});

const OPTIONS = [];
for (const autoResume of [false, true]) {
  for (const snooze of [false, true]) {
    for (const includePendingResumes of [false, true]) {
      OPTIONS.push({ autoResume, snooze, includePendingResumes });
    }
  }
}
// When the commands are asked for, in hours from now.
const LATER = [0, 0.1, 2.5, 30];

const HEADER = "-- Upstream's statement, written by tests/upstream/make-limit-fixtures.mjs.\n";
/** The statement with each `?` numbered by what it stands for. */
const numbered = (text, roles) => {
  let at = 0;
  const out = text.replace(/\?/g, () => `?${roles[at++]}`);
  if (at !== roles.length) throw new Error("a `?` that is not a parameter");
  return HEADER + out.replace(/[ \t]+$/gm, "") + "\n";
};

const record = Effect.gen(function* () {
  yield* TestClock.setTime(NOW);
  const sink = yield* EventSink.EventSinkV2;
  const store = yield* ProjectionStore.ProjectionStoreV2;
  const sql = yield* SqlClient.SqlClient;
  for (const event of events) yield* sink.write({ events: [event] });
  const tables = yield* dump;

  // Which parameter is which: ask with one thing changed at a time.
  const capture = (options) =>
    Effect.gen(function* () {
      statements.length = 0;
      yield* captured(store.getLimitRecoveryCandidates(options));
      return statements.find((statement) => statement.text.includes("refusals"));
    });
  const base = {
    now: time(0),
    autoResume: false,
    snooze: false,
    includePendingResumes: false,
  };
  const texts = {};
  for (const [name, more] of [
    ["limit_candidates", {}],
    ["limit_candidate", { threadId: "thread:new" }],
  ]) {
    const first = yield* capture({ ...base, ...more });
    const roles = first.parameters.map((value) => {
      if (value === at(0)) return 1;
      if (value === "thread:new") return 5;
      return 0;
    });
    for (const [role, flag] of [
      [2, "autoResume"],
      [3, "snooze"],
      [4, "includePendingResumes"],
    ]) {
      const changed = yield* capture({ ...base, ...more, [flag]: true });
      changed.parameters.forEach((value, index) => {
        if (value !== first.parameters[index]) roles[index] = role;
      });
    }
    if (roles.includes(0)) throw new Error(`a parameter nobody knows: ${first.parameters}`);
    texts[name] = numbered(first.text, roles);
  }
  statements.length = 0;
  yield* captured(store.getLimitRecoveryWakeAt(time(0)));
  const wake = statements.find((statement) => statement.text.includes("reset_ms"));
  texts.limit_wake = numbered(
    wake.text,
    wake.parameters.map(() => 1),
  );

  const queries = [];
  const commands = new Map();
  for (const hours of LATER) {
    for (const options of OPTIONS) {
      const candidates = yield* store.getLimitRecoveryCandidates({ ...options, now: time(hours) });
      queries.push({ hours, ...options, candidates: candidates.map(row) });
      for (const candidate of candidates) {
        const command = limitRecoveryCommand(
          candidate,
          options.autoResume,
          NOW + hours * HOUR,
          options.snooze,
        );
        const key = JSON.stringify([candidate.id, hours, options.autoResume, options.snooze]);
        commands.set(key, {
          id: candidate.id,
          hours,
          autoResume: options.autoResume,
          snooze: options.snooze,
          includePendingResumes: options.includePendingResumes,
          command,
        });
      }
    }
  }
  const one = [];
  for (const id of ["thread:new", "thread:armed-due", "thread:settled", "thread:went-on"]) {
    const options = { autoResume: true, snooze: true, includePendingResumes: true };
    const candidates = yield* store.getLimitRecoveryCandidates({
      ...options,
      now: time(0),
      threadId: id,
    });
    one.push({ id, candidates: candidates.map(row) });
  }
  const wakes = [];
  for (const hours of [-10, 0, 2.5, 6]) {
    wakes.push({ hours, at: yield* store.getLimitRecoveryWakeAt(time(hours)) });
  }
  // A wake with nothing to wait for.
  yield* sql`DELETE FROM orchestration_v2_projection_threads WHERE thread_id LIKE 'thread:%armed%'`;
  return { texts, fixture: { now: NOW, tables, queries, commands: [...commands.values()], one, wakes } };
});

const layers = F.makePersistenceLayers();
const { texts, fixture } = await run(
  record.pipe(Effect.provide(Layer.mergeAll(layers.layerAll, TestClock.layer()))),
);
for (const [name, text] of Object.entries(texts)) {
  NodeFS.writeFileSync(NodePath.join(crate, "src/sql", `${name}.sql`), text);
}
NodeFS.writeFileSync(
  NodePath.join(crate, "tests/fixtures/limits.json"),
  // Upstream's rows name the folder this runs in.
  `${JSON.stringify(fixture).replaceAll(process.cwd(), "/work/project")}\n`,
);
NodeFS.rmSync(home, { recursive: true, force: true });
const found = fixture.commands.filter((entry) => entry.command !== null);
console.log(
  `${fixture.queries.length} queries, ${fixture.commands.length} decisions, ${found.length} of them a command`,
);
process.exit(0);
