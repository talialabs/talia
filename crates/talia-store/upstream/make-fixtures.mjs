// Records what upstream's migrator makes of an empty database and of databases
// stopped at earlier migrations with rows in them.
//
//   . scripts/upstream-env.sh
//   node crates/talia-store/upstream/make-fixtures.mjs
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeSqlite from "node:sqlite";
import { dump } from "./dump.mjs";
import { Migrations, withDatabase } from "./lib.mjs";
import { stops } from "./seeds.mjs";

const out = NodePath.join(import.meta.dirname, "../tests/fixtures/parity.json");
const HEAD = Math.max(...Migrations.migrationManifest.map(([id]) => id));
const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-store-fixtures-"));

// Schema objects repeat between dumps; each is stored once.
const objects = [];
const indexes = new Map();
const pooled = ({ schema, ...rest }) => ({
  schema: schema.map((object) => {
    const key = JSON.stringify(object);
    if (!indexes.has(key)) indexes.set(key, objects.push(object) - 1);
    return indexes.get(key);
  }),
  ...rest,
});

const cases = [];
try {
  for (const { at, seed } of stops) {
    const file = NodePath.join(directory, `${at}.sqlite`);
    let before = null;
    if (at > 0) {
      await withDatabase(file, Migrations.runMigrations({ toMigrationInclusive: at }));
      const db = new NodeSqlite.DatabaseSync(file);
      db.exec(seed);
      db.close();
      before = pooled(dump(file));
    }
    await withDatabase(file, Migrations.runMigrations({ toMigrationInclusive: HEAD }));
    cases.push({ at, seed, before, after: pooled(dump(file)) });
  }
} finally {
  NodeFS.rmSync(directory, { recursive: true, force: true });
}

// One line per row, so that a change reads as one.
const lines = (values) => `[\n${values.map((value) => JSON.stringify(value)).join(",\n")}\n]`;
const sections = (dumped) =>
  dumped === null
    ? "null"
    : `{"schema":${JSON.stringify(dumped.schema)},\n"ledger":${JSON.stringify(dumped.ledger)},\n` +
      ["tables", "search"]
        .map(
          (part) =>
            `"${part}":{${Object.entries(dumped[part])
              .map(([table, rows]) => `${JSON.stringify(table)}:${lines(rows)}`)
              .join(",\n")}}`,
        )
        .join(",\n") +
      "}";
NodeFS.writeFileSync(
  out,
  `{"head":${HEAD},\n"objects":${lines(objects)},\n"cases":[\n${cases
    .map(
      ({ at, seed, before, after }) =>
        `{"at":${at},"seed":${JSON.stringify(seed)},\n"before":${sections(before)},\n"after":${sections(after)}}`,
    )
    .join(",\n")}\n]}\n`,
);
console.log(`${cases.length} cases, ${NodeFS.statSync(out).size} bytes`);
