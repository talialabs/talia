// Copies of one thread, written into the database directly.
import { randomBytes } from "node:crypto";
import { DatabaseSync } from "node:sqlite";

const THREAD = "parity-talk";
const KEYS = ["thread_id", "stream_id"];
/** What triggers keep, and what is no row of a thread. */
const SKIPPED = /item_counts|ordinal_buckets|bindings|effect_outbox|_search/;
const SHARED = /project_id|instance_id/;
/** Rows of these get text of their own and are there several times. */
const LONG = { orchestration_v2_projection_turn_items: "turn_item_id", orchestration_v2_projection_messages: "message_id" };
const TIMES = 8;

export function multiply(file, copies, thread = THREAD) {
  const db = new DatabaseSync(file);
  const columnsOf = (table) => db.prepare("SELECT name FROM pragma_table_info(?)").all(table).map((row) => row.name);
  const tables = db
    .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
    .all()
    .map((row) => row.name)
    .filter((table) => !SKIPPED.test(table) && KEYS.some((key) => columnsOf(table).includes(key)));
  const kept = tables.map((table) => {
    const columns = columnsOf(table);
    const key = KEYS.find((name) => columns.includes(name));
    // Numbers that count over all threads are given out again.
    const written = columns.filter((column) => column !== "sequence");
    const rows = db.prepare(`SELECT ${written.join(", ")} FROM ${table} WHERE ${key} = ?`).all(thread);
    const marks = written.map(() => "?").join(", ");
    const insert = db.prepare(`INSERT INTO ${table} (${written.join(", ")}) VALUES (${marks})`);
    return { table, written, rows, insert };
  });
  const text = JSON.stringify(kept.map(({ rows }) => rows));
  // Every id of a row gets the number of the copy, also where others name it.
  // Claude's own ids stay: a message to a copy goes on from the thread's session.
  const ids = new Set();
  for (const { rows } of kept) {
    for (const row of rows) {
      for (const [column, value] of Object.entries(row)) {
        if (/_id$/.test(column) && !SHARED.test(column) && typeof value === "string") ids.add(value);
      }
    }
  }
  const longestFirst = [...ids].sort((a, b) => b.length - a.length);
  const pattern = new RegExp(longestFirst.map((id) => RegExp.escape(id)).join("|"), "g");
  db.exec("PRAGMA synchronous = OFF; BEGIN");
  for (let copy = 1; copy <= copies; copy += 1) {
    const mark = `-copy${String(copy).padStart(6, "0")}`;
    const renamed = JSON.parse(text.replaceAll(pattern, (id) => id + mark));
  for (const [index, { table, written, insert }] of kept.entries()) {
      for (const row of renamed[index]) {
        if (table === "orchestration_v2_projection_threads") {
          const title = `Copy ${copy} of a thread`;
          row.title = title;
          row.payload_json = JSON.stringify({ ...JSON.parse(row.payload_json), title });
        }
        insert.run(...written.map((column) => row[column]));
        const key = LONG[table];
        if (!key || !/assistant/.test(row.type ?? row.role)) continue;
        for (let time = 1; time < TIMES; time += 1) {
          const payload = JSON.parse(row.payload_json);
          payload.id = `${row[key]}-${time}`;
          payload.text = `${payload.text} ${randomBytes(3000).toString("base64")}`;
          const more = { ...row, [key]: payload.id };
          if ("text" in more) more.text = payload.text;
          if (payload.ordinal !== undefined) more.ordinal = payload.ordinal += time * 20;
          if (payload.messageId !== undefined) payload.messageId += `-${time}`;
          more.payload_json = JSON.stringify(payload);
          insert.run(...written.map((column) => more[column]));
        }
      }
    }
    if (copy % 500 === 0) console.log(`${copy} of ${copies} threads`);
  }
  db.exec("COMMIT");
  db.close();
}
