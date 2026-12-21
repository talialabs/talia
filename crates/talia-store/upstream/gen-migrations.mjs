// Writes talia-store's migrations from upstream's migrator: it runs every
// migration on an empty database and records the statements that change it,
// byte for byte (SQLite keeps the text of CREATE statements in the schema).
//
//   . scripts/upstream-env.sh
//   node crates/talia-store/upstream/gen-migrations.mjs
//
// What a migration does in JavaScript (reading rows and writing others) cannot
// be recorded on an empty database; src/migrations/data.rs ports it.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeSqlite from "node:sqlite";
import { Migrations, server, withDatabase } from "./lib.mjs";

const out = NodePath.join(import.meta.dirname, "../src/migrations");

let log = null;
const record = (sql, args, columns) => log?.push({ sql, args, columns });
for (const method of ["all", "run", "get", "iterate"]) {
  const original = NodeSqlite.StatementSync.prototype[method];
  NodeSqlite.StatementSync.prototype[method] = function (...args) {
    record(this.sourceSQL, args, this.columns().length);
    return original.apply(this, args);
  };
}
const exec = NodeSqlite.DatabaseSync.prototype.exec;
NodeSqlite.DatabaseSync.prototype.exec = function (sql) {
  record(sql, [], 0);
  return exec.call(this, sql);
};

const quote = (value) => {
  if (typeof value !== "string") throw new Error(`unexpected bound value ${value}`);
  return `'${value.replaceAll("'", "''")}'`;
};

// Puts the bound values into the text. No migration has a "?" inside a string
// literal of a statement with bound values; the count check catches a change.
const inline = ({ sql, args }) => {
  if (args.length === 0) return sql;
  const parts = sql.split("?");
  if (parts.length !== args.length + 1) throw new Error(`cannot inline into: ${sql}`);
  return parts.reduce((text, part, index) => text + quote(args[index - 1]) + part);
};

const TRANSACTION = /^\s*(BEGIN|COMMIT|ROLLBACK|SAVEPOINT|RELEASE)\b/i;
const LEDGER = /effect_sql_migrations/;

const source = NodeFS.readFileSync(NodePath.join(server, "src/persistence/Migrations.ts"), "utf8");
const long = new Set(
  /LONG_MIGRATION_IDS[^[]*\[([^\]]*)\]/
    .exec(source)[1]
    .split(",")
    .map((text) => Number(text.trim()))
    .filter(Boolean),
);

const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-store-gen-"));
const database = NodePath.join(directory, "db.sqlite");
const SEPARATOR = "\n--;;\n";
const entries = [];
let ledger;
try {
  NodeFS.rmSync(NodePath.join(out, "sql"), { recursive: true, force: true });
  NodeFS.mkdirSync(NodePath.join(out, "sql"), { recursive: true });
  for (const [id, name] of Migrations.migrationManifest) {
    log = [];
    await withDatabase(database, Migrations.runMigrations({ toMigrationInclusive: id }));
    ledger ??= log.find(({ sql }) => /CREATE TABLE IF NOT EXISTS "?effect_sql_migrations/.test(sql))
      ?.sql;
    const statements = [];
    for (const entry of log) {
      if (TRANSACTION.test(entry.sql) || LEDGER.test(entry.sql)) continue;
      if (/^\s*PRAGMA\b/i.test(entry.sql)) {
        // Reads such as table_info; a PRAGMA that sets something must be seen.
        if (/=/.test(entry.sql)) console.warn(`${id}_${name} sets: ${entry.sql}`);
        continue;
      }
      if (entry.columns > 0) continue;
      const text = inline(entry);
      if (text.includes(SEPARATOR)) throw new Error(`${id}_${name} contains the separator`);
      statements.push(text);
    }
    log = null;
    const file = `${String(id).padStart(3, "0")}_${name}.sql`;
    NodeFS.writeFileSync(NodePath.join(out, "sql", file), statements.join(SEPARATOR));
    entries.push(
      `    Migration {\n        id: ${id},\n        name: "${name}",\n        long: ${long.has(id)},\n        sql: include_str!("sql/${file}"),\n    },\n`,
    );
  }
} finally {
  NodeFS.rmSync(directory, { recursive: true, force: true });
}
if (!ledger) throw new Error("the ledger's CREATE TABLE was not seen");

NodeFS.writeFileSync(
  NodePath.join(out, "manifest.rs"),
  `// Written by upstream/gen-migrations.mjs. Do not edit.
use super::Migration;

/// The ledger, as upstream's migrator library creates it.
pub(crate) const LEDGER: &str = r#"${ledger}"#;

/// Upstream's migrations in the order they run.
pub(crate) const MIGRATIONS: [Migration; ${entries.length}] = [
${entries.join("")}];
`,
);
console.log(`wrote ${entries.length} migrations`);
