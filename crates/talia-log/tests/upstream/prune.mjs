// What upstream's maintenance leaves of a database: `pruneEventStore` of
// `ProjectionMaintenance.ts` and `pruneSettled` of `EffectOutbox.ts`, at the
// times given in STEPS. The rows are made up here; upstream's own code deletes
// them from a database that its migrations made. Started by record.sh with
// upstream's server package as the working directory. tests/it/prune.rs
// replays what it writes.
import { writeFileSync } from "node:fs";

import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as SqlClient from "effect/sql/SqlClient";
import * as TestClock from "effect/testing/TestClock";

import * as EffectOutbox from "./src/orchestration-v2/EffectOutbox.ts";
import * as ProjectionMaintenance from "./src/orchestration-v2/ProjectionMaintenance.ts";
import * as SqlitePersistence from "./src/persistence/Sqlite.ts";

const out = process.argv[2];
const START = Date.parse("2026-12-10T00:00:00.000Z");
const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const at = (ms) => new Date(START + ms).toISOString();
const json = JSON.stringify;

// ---- rows, each [table, values]

let rows = [];
const row = (table, values) => rows.push([table, values]);

function thread(id, { forkedFrom = null, archived = false, deleted = false } = {}) {
  row("orchestration_v2_projection_threads", {
    thread_id: id,
    project_id: "project",
    title: `Title of ${id}`,
    archived_at: archived ? at(0) : null,
    deleted_at: deleted ? at(0) : null,
    payload_json: json({ id, title: `Title of ${id}`, forkedFrom }),
  });
}

let sequence = 0;
const versions = new Map();
/** Its sequence, for the prompts that later events borrow. */
function event(stream, type, payload = {}, { kind = "thread", version = 2 } = {}) {
  const count = (versions.get(stream) ?? -1) + 1;
  versions.set(stream, count);
  sequence += 1;
  row("orchestration_events", {
    sequence,
    event_id: `event:${sequence}`,
    aggregate_kind: kind,
    stream_id: stream,
    stream_version: count,
    event_type: type,
    occurred_at: at(0),
    command_id: `command:${sequence}`,
    actor_kind: "server",
    payload_json: json(payload),
    metadata_json: "{}",
    application_event_version: version,
  });
  return sequence;
}
/** What the read tables have, as every commit writes it. */
const projected = () => ["INSERT INTO orchestration_v2_projection_metadata VALUES ('thread-projections', 2, ?, ?) ON CONFLICT(projection_name) DO UPDATE SET last_sequence = excluded.last_sequence", [sequence, at(0)]];

const turn = (stream, n, last = "completed") => {
  event(stream, "run.created", { id: `${stream}:${n}`, status: "queued" });
  event(stream, "run.updated", { id: `${stream}:${n}`, status: "running" });
  for (let part = 0; part < 8; part += 1) event(stream, "turn-item.updated", { type: "assistant_message", text: `${n} ${part}` });
  event(stream, "message.updated", { text: `answer ${n}` });
  event(stream, "run.updated", { id: `${stream}:${n}`, status: last });
};

let effects = 0;
function effect(name, type, status, completed, payload = {}, threadId = "thread:long") {
  effects += 1;
  row("orchestration_v2_effect_outbox", {
    effect_id: `effect:${name}`,
    command_id: `command:effect:${effects}`,
    thread_id: threadId,
    effect_type: type,
    payload_json: json({ type, ...payload }),
    status,
    attempt_count: 1,
    available_at: at(0),
    created_at: at(0),
    updated_at: at(0),
    completed_at: completed === null ? null : at(completed),
  });
}

// ---- before the first pass

event("project", "project.created", {}, { kind: "project" });
event("project", "project.meta-updated", { title: "one" }, { kind: "project" });
event("project", "project.meta-updated", { title: "two" }, { kind: "project" });

thread("thread:long");
event("thread:long", "thread.created");
for (let n = 1; n <= 12; n += 1) turn("thread:long", n);
event("thread:long", "thread.settled");

thread("thread:fork", { forkedFrom: { type: "run", threadId: "thread:long", runId: "thread:long:4" } });
event("thread:fork", "thread.created");
turn("thread:fork", 1);

thread("thread:rewound");
event("thread:rewound", "thread.created");
for (let n = 1; n <= 3; n += 1) turn("thread:rewound", n);
event("thread:rewound", "run.updated", { id: "thread:rewound:3", status: "rolled_back" });

thread("thread:archived", { archived: true });
event("thread:archived", "thread.created");
turn("thread:archived", 1);
event("thread:archived", "thread.archived");

// A turn that goes on through all passes.
thread("thread:open");
event("thread:open", "thread.created");
turn("thread:open", 1, "running");

thread("thread:only-created");
event("thread:only-created", "thread.created");

// Prompts: of a row that is kept as the last one, of rows written later, and
// of none.
thread("thread:tasks");
event("thread:tasks", "thread.created");
const prompts = Object.fromEntries(
  ["last", "later", "since", "nobody"].map((name) => [name, event("thread:tasks", "subagent.updated", { id: name, prompt: `prompt ${name}` })]),
);
const borrows = (stream, name, type = "subagent.updated") => event(stream, type, { id: name, prompt: "", promptSequence: prompts[name] });
borrows("thread:tasks", "nobody");
borrows("thread:tasks", "last");
borrows("thread:tasks", "last", "turn-item.updated");
// Not a borrower: another type, and a number that is no sequence.
event("thread:mentions", "thread.created");
event("thread:mentions", "message.updated", { promptSequence: prompts.nobody });
event("thread:mentions", "subagent.updated", { promptSequence: String(prompts.nobody) });
event("thread:mentions", "thread.visited");

// More streams than one page of heads has.
for (let n = 0; n < 510; n += 1) {
  event(`thread:many:${String(n).padStart(3, "0")}`, "thread.created");
  if (n % 100 === 0) {
    event(`thread:many:${String(n).padStart(3, "0")}`, "thread.visited");
    event(`thread:many:${String(n).padStart(3, "0")}`, "thread.visited");
  }
}

// Threads from before version 2: imported, still to import, and deleted.
const receipt = (id, kind, aggregate, type) =>
  row("orchestration_command_receipts", {
    command_id: id,
    aggregate_kind: kind,
    aggregate_id: aggregate,
    command_type: type,
    accepted_at: at(0),
    result_sequence: 1,
    status: "accepted",
  });
for (const [name, imported] of [["imported", at(0)], ["pending", null], ["deleted", null]]) {
  const id = `thread:old-${name}`;
  thread(id, { deleted: name === "deleted" });
  row("orchestration_v2_legacy_imports", { thread_id: id, transcript_imported_at: imported });
  row("projection_threads", { thread_id: id, title: `Title of ${id}` });
  for (let n = 0; n < 60; n += 1) event(id, "thread.message-appended", {}, { version: 1 });
  for (let n = 0; n < 60; n += 1) receipt(`command:${id}:${n}`, "thread", id, "legacy");
  receipt(`command:${id}:new`, "thread", id, "message.dispatch");
}
event("project:old", "project.created", {}, { kind: "project", version: 1 });
event("project:old", "project.deleted", {}, { kind: "project", version: 1 });
receipt("command:project:old", "project", "thread:old-imported", "legacy");
event("thread:unlisted", "thread.message-appended", {}, { version: 1 });
event("thread:unlisted", "thread.message-appended", {}, { version: 1 });
receipt("command:unlisted", "thread", "thread:unlisted", "legacy");
event("thread:old-imported", "thread.visited");
event("thread:old-imported", "thread.visited");

// Effects a week and a bit after the start.
const NOW = 8 * DAY;
for (let n = 0; n < 510; n += 1) effect(`many:${n}`, "terminal.cleanup", "succeeded", NOW - 7 * DAY - n * 1000 - 1);
effect("exactly", "terminal.cleanup", "succeeded", NOW - 7 * DAY);
effect("younger", "terminal.cleanup", "succeeded", NOW - 7 * DAY + 1);
effect("cancelled", "provider-turn.start", "cancelled", 0);
effect("failed", "provider-session.detach", "failed", 0);
effect("pending", "terminal.cleanup", "pending", null);
effect("running", "terminal.cleanup", "running", null);
effect("undated", "terminal.cleanup", "succeeded", null);
for (const [ordinal, status] of ["queued", "preparing", "starting", "running", "waiting", "completed", "failed", "interrupted"].entries()) {
  row("orchestration_v2_projection_runs", {
    run_id: `run:after-${status}`,
    thread_id: "thread:open",
    ordinal,
    status,
    payload_json: json({ restartContinuationOfRunId: `run:before-${status}` }),
  });
  effect(`continue-${status}`, "provider-runtime.continue", "succeeded", 0, { sourceRunId: `run:before-${status}` }, "thread:open");
}
effect("continue-other-thread", "provider-runtime.continue", "succeeded", 0, { sourceRunId: "run:before-running" }, "thread:long");
effect("start-with-source", "provider-turn.start", "succeeded", 0, { sourceRunId: "run:before-running" }, "thread:open");

const first = rows;

// ---- what happens between the passes

const written = (make) => {
  rows = [];
  make();
  return { insert: rows, sql: projected() };
};
const STEPS = [
  { at: 0, insert: first, sql: projected() },
  { at: 0, pass: true },
  { at: HOUR, ...written(() => {
    turn("thread:long", 13);
    borrows("thread:tasks", "later");
    borrows("thread:tasks", "since", "turn-item.updated");
    event("thread:tasks", "subagent.updated", { id: "later" });
    event("project", "project.meta-updated", { title: "three" }, { kind: "project" });
  }) },
  { at: DAY - 1, pass: true },
  // The first events go.
  { at: DAY, pass: true },
  { at: DAY + 2 * HOUR, pass: true },
  // The read tables are behind.
  { at: 2 * DAY, sql: ["UPDATE orchestration_v2_projection_metadata SET last_sequence = 40 WHERE projection_name = 'thread-projections'", []] },
  { at: 2 * DAY, pass: true },
  { at: 2 * DAY, sql: projected() },
  // Imported since: its events and receipts go, not those of others.
  { at: 2 * DAY + HOUR, sql: ["UPDATE orchestration_v2_legacy_imports SET transcript_imported_at = ? WHERE thread_id = 'thread:old-pending'", [at(2 * DAY)]] },
  { at: 3 * DAY, pass: true },
  // A mark without a date that can be read.
  { at: 4 * DAY, sql: ["UPDATE orchestration_v2_projection_metadata SET updated_at = 'soon' WHERE projection_name = 'event-log-prune-mark'", []] },
  { at: 4 * DAY, ...written(() => turn("thread:long", 14)) },
  { at: 7 * DAY, pass: true },
  { at: NOW, effects: true },
  { at: NOW + 1, effects: true },
];

const TABLES = {
  orchestration_events: "sequence, stream_id, stream_version, event_type, payload_json",
  orchestration_command_receipts: "command_id",
  orchestration_v2_effect_outbox: "effect_id, status",
  orchestration_v2_projection_metadata: "projection_name, schema_version, last_sequence, updated_at",
  orchestration_v2_legacy_imports: "thread_id, transcript_imported_at",
  orchestration_v2_projection_threads: "thread_id, title, payload_json",
  orchestration_v2_projection_runs: "run_id",
  projection_threads: "thread_id, title",
};

const database = SqlitePersistence.layerMemory;
const layer = Layer.mergeAll(
  database,
  EffectOutbox.layer.pipe(Layer.provide(database)),
  ProjectionMaintenance.layer.pipe(Layer.provide(database)),
  TestClock.layer(),
);

const program = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const maintenance = yield* ProjectionMaintenance.ProjectionMaintenanceV2;
  const outbox = yield* EffectOutbox.EffectOutboxV2;
  yield* sql.unsafe("DELETE FROM orchestration_v2_projection_metadata");

  // Whatever else a table insists on.
  const columns = new Map();
  const insert = Effect.fnUntraced(function* ([table, values]) {
    if (!columns.has(table)) columns.set(table, yield* sql.unsafe(`PRAGMA table_info(${table})`));
    const full = { ...values };
    for (const column of columns.get(table)) {
      if (column.notnull && column.dflt_value === null && !(column.name in full) && !(column.pk && column.type === "INTEGER")) {
        full[column.name] = column.type === "INTEGER" ? 0 : "";
      }
    }
    for (const name of Object.keys(full)) {
      if (!columns.get(table).some((column) => column.name === name)) throw new Error(`${table} has no ${name}`);
    }
    const names = Object.keys(full);
    yield* sql.unsafe(
      `INSERT INTO ${table} (${names.join(", ")}) VALUES (${names.map(() => "?").join(", ")})`,
      names.map((name) => full[name]),
    );
    return [table, full];
  });
  const dump = Effect.gen(function* () {
    const state = {};
    for (const [table, select] of Object.entries(TABLES)) {
      const found = yield* sql.unsafe(`SELECT ${select} FROM ${table} ORDER BY rowid`);
      state[table] = found.map((record) => Object.values(record));
    }
    return state;
  });

  // What a step leaves is recorded as the first column of the rows it deleted,
  // and in full for a table that changed otherwise.
  let previous = Object.fromEntries(Object.keys(TABLES).map((table) => [table, []]));
  const steps = [];
  for (const { insert: added = [], ...step } of STEPS) {
    yield* TestClock.setTime(START + step.at);
    const complete = [];
    for (const row of added) complete.push(yield* insert(row));
    if (step.sql) yield* sql.unsafe(...step.sql);
    let answer;
    if (step.pass) answer = yield* maintenance.pruneEventStore();
    if (step.effects) answer = yield* outbox.pruneSettled;
    const now = yield* dump;
    const gone = {};
    const changed = {};
    for (const [table, found] of Object.entries(now)) {
      if (json(found) === json(previous[table]) || added.length > 0) continue;
      const left = new Set(found.map((record) => json(record)));
      const kept = previous[table].filter((record) => left.has(json(record)));
      if (json(kept) === json(found)) gone[table] = previous[table].filter((record) => !left.has(json(record))).map(([id]) => id);
      else changed[table] = found;
    }
    steps.push({ ...step, at: at(step.at), insert: complete, answer, gone, changed });
    previous = now;
  }
  writeFileSync(out, `${JSON.stringify({ tables: TABLES, steps })}\n`);
}).pipe(Effect.provide(layer));

await Effect.runPromise(program);
