// What upstream's `LegacyV1ThreadImporter` makes of a database that has threads
// in T3 Code's old format. Writes tests/fixtures/legacy.json: the SQL of the old
// rows, and every table that each step changed. tests/it/legacy.rs runs talia's
// importer on the same rows and compares.
//
//   . scripts/upstream-env.sh
//   node crates/talia-import/upstream/legacy.mjs
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeSqlite from "node:sqlite";

import { dump } from "../../talia-store/upstream/dump.mjs";
import {
  Effect,
  Layer,
  Migrations,
  SqliteClient,
  upstreamModule,
  withDatabase,
} from "../../talia-store/upstream/lib.mjs";
import { seed } from "./legacy-seed.mjs";

const out = NodePath.join(import.meta.dirname, "../tests/fixtures/legacy.json");
/** The time both importers run at. */
const NOW = "2026-06-01T12:00:00.000Z";

const EventSink = await upstreamModule("src/orchestration-v2/EventSink.ts");
const EventStore = await upstreamModule("src/orchestration-v2/EventStore.ts");
const ProjectionStore = await upstreamModule("src/orchestration-v2/ProjectionStore.ts");
const Importer = await upstreamModule(
  "src/orchestration-v2/legacy/LegacyV1ThreadImporter.ts",
);
const NodeCrypto = await upstreamModule(
  "node_modules/@effect/platform-node/dist/NodeCrypto.js",
);
const TestClock = await upstreamModule("node_modules/effect/dist/testing/TestClock.js");

/** Runs one step of the importer on a database, as one process of upstream's would. */
const run = (filename, step) => {
  const database = SqliteClient.layer({ filename });
  const events = EventStore.layer.pipe(Layer.provideMerge(database));
  const projections = ProjectionStore.layer.pipe(
    Layer.provide(NodeCrypto.layer),
    Layer.provideMerge(database),
  );
  const stores = Layer.mergeAll(database, events, projections);
  const sink = EventSink.layer.pipe(Layer.provide(stores), Layer.provide(NodeCrypto.layer));
  const importer = Importer.layer.pipe(
    Layer.provide(Layer.mergeAll(stores, sink)),
    Layer.provide(NodeCrypto.layer),
  );
  return Effect.runPromise(
    Effect.gen(function* () {
      yield* TestClock.setTime(Date.parse(NOW));
      const service = yield* Importer.LegacyV1ThreadImporter;
      return yield* step(service);
    }).pipe(
      Effect.provide(Layer.mergeAll(importer, NodeCrypto.layer)),
      Effect.provide(TestClock.layer()),
    ),
  );
};

/** The tables and words that are not as they were in `before`. */
const changes = (before, filename) => {
  const after = dump(filename);
  const changed = (part) =>
    Object.fromEntries(
      Object.entries(after[part]).filter(
        ([name, rows]) => JSON.stringify(before[part][name]) !== JSON.stringify(rows),
      ),
    );
  return { tables: changed("tables"), search: changed("search") };
};

const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-legacy-"));
const cases = {};
try {
  const file = NodePath.join(directory, "state.sqlite");
  await withDatabase(file, Migrations.runMigrations({}));
  const db = new NodeSqlite.DatabaseSync(file);
  db.exec(seed);
  db.close();
  const before = dump(file);

  const pending = await run(file, (service) => service.pendingThreadCount);
  const shells = await run(file, (service) => service.reconcileShells);
  cases.shells = { summary: shells, pending, ...changes(before, file) };

  const again = await run(file, (service) => service.reconcileShells);
  const transcripts = await run(file, (service) => service.importPendingTranscripts);
  cases.transcripts = {
    summary: transcripts,
    again,
    pending: await run(file, (service) => service.pendingThreadCount),
    ...changes(before, file),
  };

  // Shells an older server wrote do not have the newer fields.
  const older = NodePath.join(directory, "older.sqlite");
  NodeFS.copyFileSync(file, older);
  const forget = `UPDATE orchestration_v2_projection_threads SET payload_json = json_remove(
    payload_json, '$.pinnedAt', '$.pinOrderKey', '$.snoozedUntil', '$.snoozedAt',
    '$.unsettledAt', '$.linkedPullRequest', '$.pullRequests', '$.branchPullRequest',
    '$.activeOrderKey') WHERE thread_id IN ('thread:state', 'thread:long');`;
  const edit = new NodeSqlite.DatabaseSync(older);
  edit.exec(forget);
  edit.close();
  const stripped = dump(older);
  const repaired = await run(older, (service) => service.reconcileShells);
  cases.repair = { forget, summary: repaired, ...changes(stripped, older) };
} finally {
  NodeFS.rmSync(directory, { recursive: true, force: true });
}

// The repair's event id is random.
const text = JSON.stringify({ now: NOW, seed, cases }, null, 1).replace(
  /metadata-repair:[0-9a-f-]{36}/g,
  "metadata-repair:<uuid>",
);
NodeFS.writeFileSync(out, `${text}\n`);
console.log(
  Object.entries(cases)
    .map(([name, { summary }]) => `${name}: ${JSON.stringify(summary)}`)
    .join("\n"),
);
console.log(`${NodeFS.statSync(out).size} bytes`);
