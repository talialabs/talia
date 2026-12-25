// Brings the tables of the service's database up to date, with T3's own steps (../migrations/postgres),
// each once. `deploy deploy` runs it before the new service starts, and `deploy plan` only asks.
//
//   run-in-copy tables.ts look       which steps are missing? Changes nothing.
//   run-in-copy tables.ts update     take them, all or none
//
// The database is the one in DATABASE_URL. The password is never printed, but an error can name the user or
// the host: `deploy` has GitHub mask each part of the address, as the log is public there.
import * as Path from "node:path";
import * as Tls from "node:tls";

import { sql } from "drizzle-orm";
import { readMigrationFiles } from "drizzle-orm/migrator";
import { drizzle } from "drizzle-orm/node-postgres";
import { migrate } from "drizzle-orm/node-postgres/migrator";
import * as Redacted from "effect/Redacted";
import { Client } from "pg";

import { relayDatabaseOrigin } from "../src/db.ts";
import { SUPABASE_CA } from "./supabaseCa.ts";

const STEPS = {
  migrationsFolder: Path.join(import.meta.dirname, "../migrations/postgres"),
  migrationsSchema: "drizzle",
  migrationsTable: "relay_migrations",
};
/** Two deployments at once would wait here for each other. */
const LOCK = 7_301_944_021;

const what = process.argv[2];
if (what !== "look" && what !== "update") throw new Error("tables: look or update?");

const run = async () => {
  const { host, port, database, user, password } = relayDatabaseOrigin(process.env["DATABASE_URL"]);
  const isHere = host === "127.0.0.1" || host === "localhost";
  const client = new Client({
    ...{ host, port, database, user, password: Redacted.value(password) },
    // Supabase signs its databases' certificates itself.
    ssl: isHere ? false : { ca: [...Tls.rootCertificates, SUPABASE_CA], servername: host },
    connectionTimeoutMillis: 20_000,
  });
  client.on("error", () => {});
  await client.connect();
  try {
    const db = drizzle({ client });
    const steps = readMigrationFiles(STEPS).map(({ name }) => name);
    const taken = async () => {
      const table = sql.raw(`"${STEPS.migrationsSchema}"."${STEPS.migrationsTable}"`);
      const { rows } = await db.execute<{ there: boolean }>(
        sql`select to_regclass(${`${STEPS.migrationsSchema}.${STEPS.migrationsTable}`}) is not null as there`,
      );
      if (!rows[0]!.there) return new Set<string>();
      const names = await db.execute(sql`select name from ${table}`);
      return new Set((names.rows as Array<{ name: string }>).map(({ name }) => name));
    };
    if (what === "look") {
      const before = await taken();
      const missing = steps.filter((name) => !before.has(name));
      console.log(`tables: ${steps.length} steps, missing: ${missing.join(", ") || "none"}`);
      return;
    }
    await db.execute(sql`select pg_advisory_lock(${LOCK})`);
    const before = await taken();
    // First, so that a new table is closed from its first moment on; then for those that are there.
    await db.execute(CLOSE_DEFAULTS);
    await migrate(db, STEPS);
    await db.execute(CLOSE_TABLES);
    const after = await taken();
    const missing = steps.filter((name) => !after.has(name));
    if (missing.length > 0) throw new Error(`these steps were not taken: ${missing.join(", ")}`);
    console.log(
      `tables: up to date, ${after.size - before.size} of ${steps.length} steps were new`,
    );
  } finally {
    await client.end().catch(() => {});
  }
};

/**
 * Supabase serves the tables of a project over HTTP, to whoever has the project's public key, as the
 * users below. We switch that off there; and here they lose their rights, so that it does not hang on
 * that switch. A database without these users is left as it is.
 */
const forEachOfThem = (statements: string) =>
  sql.raw(`do $$ declare who text; begin
    for who in select rolname from pg_roles where rolname in ('anon', 'authenticated', 'service_role') loop
      ${statements}
    end loop;
  end $$`);
const CLOSE_DEFAULTS = forEachOfThem(`
      execute format('alter default privileges in schema public revoke all on tables from %I', who);
      execute format('alter default privileges in schema public revoke all on sequences from %I', who);
      execute format('alter default privileges in schema public revoke all on functions from %I', who);
      -- Everybody may run a new function, unless that is taken from everybody.
      alter default privileges revoke execute on functions from public;`);
const CLOSE_TABLES = forEachOfThem(`
      execute format('revoke all on all tables in schema public from %I', who);
      execute format('revoke all on all sequences in schema public from %I', who);`);

await run().catch((error: unknown) => {
  // Drizzle's own message is only the statement; the reason is behind it.
  const texts = [];
  for (let at = error; at instanceof Error; at = at.cause) texts.push(at.message);
  console.error(`tables: ${texts.join("\n  ") || String(error)}`);
  process.exit(1);
});
