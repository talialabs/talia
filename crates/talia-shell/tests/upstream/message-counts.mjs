// Which messages the redesign counts for an archived thread
// (`ProjectionStore.countArchivedThreadMessages`): its query over invented rows,
// into expected/message-counts.json. Run by record.sh.
import * as NodeFS from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { between, source } from "../../../../tools/redesign-source.mjs";

const store = source("orchestration-v2/ProjectionStore.ts");
const counting = between(store, "const countArchivedThreadMessages = ", "Effect.mapError(");
const query = between(counting, "SELECT message.thread_id", "`");

// [thread, archived, deleted]
const threads = [
  ["archived", true, false],
  ["quiet", true, false],
  ["live", false, false],
  ["deleted", true, true],
];
// [thread, role, streaming]
const messages = [
  ["archived", "user", 0],
  ["archived", "assistant", 0],
  ["archived", "assistant", 1],
  ["archived", "system", 0],
  ["archived", "user", 0],
  ["quiet", "system", 0],
  ["live", "user", 0],
  ["deleted", "user", 0],
  ["gone", "user", 0],
];

const db = new DatabaseSync(":memory:");
db.exec(`CREATE TABLE orchestration_v2_projection_threads (thread_id TEXT, archived_at TEXT, deleted_at TEXT);
  CREATE TABLE orchestration_v2_projection_messages (thread_id TEXT, role TEXT, streaming INTEGER);`);
const at = (is) => (is ? "2026-01-01T00:00:00.000Z" : null);
for (const [id, archived, deleted] of threads) {
  db.prepare("INSERT INTO orchestration_v2_projection_threads VALUES (?, ?, ?)").run(id, at(archived), at(deleted));
}
for (const message of messages) {
  db.prepare("INSERT INTO orchestration_v2_projection_messages VALUES (?, ?, ?)").run(...message);
}
const counts = Object.fromEntries(db.prepare(query).all().map((row) => [row.thread_id, Number(row.count)]));
NodeFS.writeFileSync(
  new URL("./expected/message-counts.json", import.meta.url),
  `${JSON.stringify({ threads, messages, counts }, null, 1)}\n`,
);
