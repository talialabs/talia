// The times upstream's server leaves on old-format threads that it converts at
// its first start, where some settle by themselves in the same minute. Writes
// old_settle.expected.json: the SQL of the old rows and what each thread has
// afterwards. tests/it/legacy.rs starts talia on the same rows and compares.
//
//   . scripts/upstream-env.sh
//   scripts/heavy node crates/talia-server/tests/upstream/old_settle.mjs
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as delay } from "node:timers/promises";

import { UPSTREAM } from "../../../../parity/lib/upstream.mjs";

const run = (name) => import(`../../../../parity/lib/run/${name}.mjs`);
const { createRoot, createSandbox, removeRoot } = await run("sandbox");
const { freePort, killEverything, startServer } = await run("server");

const out = join(import.meta.dirname, "old_settle.expected.json");
const quote = (value) =>
  value === null ? "NULL" : typeof value === "number" ? String(value) : `'${value.replaceAll("'", "''")}'`;
const insert = (table, row) =>
  `INSERT INTO ${table} (${Object.keys(row).join(", ")}) VALUES (${Object.values(row).map(quote).join(", ")});`;
const at = (minute) => new Date(Date.UTC(2026, 0, 2, 0, minute)).toISOString();

const seed = [
  insert("projection_projects", {
    project_id: "project-old",
    title: "Old project",
    workspace_root: "/nowhere/old-project",
    scripts_json: "[]",
    created_at: at(0),
    updated_at: at(0),
  }),
];

/** A thread of the old format with `count` messages, a minute apart. */
function thread(id, count, extra = {}) {
  seed.push(
    insert("projection_threads", {
      thread_id: id,
      project_id: "project-old",
      title: `Thread ${id}`,
      model_selection_json: '{"instanceId":"claudeAgent","model":"claude-sonnet-4-6"}',
      runtime_mode: "full-access",
      interaction_mode: "default",
      created_at: at(1),
      // Later than every message, so that the two cannot be mistaken.
      updated_at: at(500),
      ...extra,
    }),
  );
  for (let index = 0; index < count; index += 1) {
    seed.push(
      insert("projection_thread_messages", {
        message_id: `${id}-${String(index).padStart(3, "0")}`,
        thread_id: id,
        role: index % 2 === 0 ? "user" : "assistant",
        text: `Old message ${index}`,
        is_streaming: 0,
        created_at: at(2 + index),
        updated_at: at(2 + index),
      }),
    );
  }
}

// Nobody used these for months: they settle in the first minute.
thread("settles-long", 6);
thread("settles-in-batches", 120);
// A shell already has these two messages: the transcript adds nothing.
thread("settles-short", 2);
// These stay open. A client that opens one gets the same conversion.
thread("stays-pinned", 6, { pinned_at: at(3) });
thread("stays-kept", 6, { settled_override: "active" });

const settings = { sidebarAutoSettleAfterDays: 3 };

const root = createRoot();
process.on("exit", () => {
  killEverything();
  removeRoot(root);
});
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(1));
const sandbox = createSandbox(root, "origin", { settings });
const database = join(sandbox.base, "userdata", "statev2.sqlite");
const command = `node {upstream}/apps/server/src/bin.ts serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}`;
const start = async () =>
  startServer({ command, upstream: UPSTREAM, sandbox, port: await freePort() });

// The first start makes the database.
await (await start()).stop();
{
  const db = new DatabaseSync(database);
  db.exec(seed.join("\n"));
  db.close();
}

const began = new Date().toISOString();
const server = await start();
const read = () => {
  const db = new DatabaseSync(database, { readOnly: true });
  db.exec("PRAGMA busy_timeout = 5000");
  const pending = db
    .prepare("SELECT COUNT(*) AS n FROM orchestration_v2_legacy_imports WHERE transcript_imported_at IS NULL")
    .get().n;
  const rows = db
    .prepare("SELECT thread_id, updated_at, payload_json FROM orchestration_v2_projection_threads ORDER BY thread_id")
    .all();
  db.close();
  return { pending, rows };
};
const deadline = Date.now() + 60_000;
for (;;) {
  const { pending, rows } = read();
  const settled = rows.filter((row) => JSON.parse(row.payload_json).settledOverride === "settled");
  if (rows.length === 5 && pending === 0 && settled.length === 3) break;
  if (Date.now() > deadline) throw new Error(`not there: ${pending} to convert, ${settled.length} settled`);
  await delay(200);
}
// Nothing more may follow.
await delay(3000);
const { rows } = read();
await server.stop();

/** A time of this run is not the same in another. */
const time = (value) => (value === null || value === undefined ? null : value >= began ? "now" : value);
const threads = Object.fromEntries(
  rows.map((row) => {
    const payload = JSON.parse(row.payload_json);
    if (row.updated_at !== payload.updatedAt) throw new Error(`${row.thread_id}: the column and the record differ`);
    return [
      row.thread_id,
      {
        settledOverride: payload.settledOverride ?? null,
        settledAt: time(payload.settledAt),
        updatedAt: time(payload.updatedAt),
      },
    ];
  }),
);
const next = `${JSON.stringify({ settings, seed: seed.join("\n"), threads }, null, 2)}\n`;
let previous;
try {
  previous = readFileSync(out, "utf8");
} catch {}
writeFileSync(out, next);
console.log(JSON.stringify(threads, null, 2));
console.log(previous === next ? "unchanged" : "written");
process.exit();
