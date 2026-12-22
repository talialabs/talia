// The first minute of upstream's server and of talia on the same home with many
// old threads and automatic settlement on: the same threads settle, with the
// same times, and no folder goes away.
//
//   scripts/heavy crates/talia-settlement/upstream/prove-first-minute target/debug/talia [--threads 400]
//
// Upstream's own server and the scripted `claude` of parity/ write the home.
// talia reads it through `talia import`.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { DatabaseSync } from "node:sqlite";
import { isDeepStrictEqual, parseArgs } from "node:util";

import { UPSTREAM } from "../../../parity/lib/upstream.mjs";
import { multiply } from "../../talia-import/tests/home/multiply.mjs";
import { calm } from "../../talia-import/upstream/home.mjs";

// These find upstream's packages only once the module above has run.
const run = (name) => import(`../../../parity/lib/run/${name}.mjs`);
const { createRoot, createSandbox, removeRoot } = await run("sandbox");
const { freePort, killEverything, startServer } = await run("server");
const { runSide } = await run("side");

const { positionals, values } = parseArgs({
  allowPositionals: true,
  options: { threads: { type: "string", default: "400" }, seconds: { type: "string", default: "75" } },
});
const talia = resolve(positionals[0]);
const serve = "serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}";
const DAY = 86_400_000;
const ISO = /\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z/g;

const root = createRoot();
process.on("exit", () => {
  killEverything();
  removeRoot(root);
});
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(1));

const sandbox = createSandbox(root, "origin");
sandbox.env.PARITY_BEAT_MS = "10";
const upstreamServer = `node {upstream}/apps/server/src/bin.ts ${serve}`;
const made = await runSide({ scenario: calm(sandbox), sandbox, command: upstreamServer, upstream: UPSTREAM });
if (made.error) throw made.error;

const database = (base) => join(base, "userdata", "statev2.sqlite");

/** How long ago each thread was used, and what else holds it open. */
const DAYS = [0, 1, 2, 4, 5, 6, 8, 10, 20, 40];
const KINDS = ["plain", "pinned", "snoozed", "kept", "fresh", "branch", "opted-out", "settled"];

function age(db, tables, id, days, kind) {
  for (const { table, key, columns } of tables) {
    const set = columns.map((column) => `${column} = back(${column}, ${days})`).join(", ");
    db.prepare(`UPDATE ${table} SET ${set} WHERE ${key} = ?`).run(id);
  }
  const select = "SELECT payload_json FROM orchestration_v2_projection_threads WHERE thread_id = ?";
  const payload = JSON.parse(db.prepare(select).get(id).payload_json);
  const then = payload.updatedAt;
  Object.assign(
    payload,
    {
      pinned: { pinnedAt: then },
      snoozed: { snoozedUntil: "2099-01-01T00:00:00.000Z", snoozedAt: then },
      kept: { settledOverride: "active" },
      branch: { branch: "t3/other" },
      "opted-out": { autoSettleDisabledAt: then },
      settled: { settledOverride: "settled", settledAt: then },
    }[kind],
  );
  const update = "UPDATE orchestration_v2_projection_threads SET payload_json = ? WHERE thread_id = ?";
  db.prepare(update).run(JSON.stringify(payload), id);
}

multiply(database(sandbox.base), Number(values.threads), "parity-talk");
{
  const db = new DatabaseSync(database(sandbox.base));
  // Every time in a row of the thread moves back.
  db.function("back", (value, days) =>
    typeof value === "string"
      ? value.replace(ISO, (at) => new Date(Date.parse(at) - Number(days) * DAY).toISOString())
      : value,
  );
  const columnsOf = (table) => db.prepare("SELECT name FROM pragma_table_info(?)").all(table).map((row) => row.name);
  const tables = db
    .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
    .all()
    .map(({ name }) => ({ table: name, columns: columnsOf(name) }))
    .filter(({ table, columns }) => !/_search|bindings|effect_outbox/.test(table) && columns.length > 0)
    .flatMap(({ table, columns }) => {
      const key = ["thread_id", "stream_id"].find((name) => columns.includes(name));
      return key ? [{ table, key, columns }] : [];
    });
  db.exec("BEGIN");
  for (let copy = 1; copy <= Number(values.threads); copy += 1) {
    const kind = KINDS[copy % KINDS.length];
    const days = kind === "fresh" ? 0 : DAYS[copy % DAYS.length];
    age(db, tables, `parity-talk-copy${String(copy).padStart(6, "0")}`, days, kind);
  }
  // A thread with a worktree of its own, which must still be there afterwards.
  age(db, tables, "parity-tree", 30, "plain");
  db.exec("COMMIT");
  db.close();
}
const settingsFile = join(sandbox.base, "userdata", "settings.json");
const settings = JSON.parse(readFileSync(settingsFile, "utf8"));
writeFileSync(settingsFile, JSON.stringify({ ...settings, sidebarAutoSettleAfterDays: 3 }));

const worktree = (() => {
  const db = new DatabaseSync(database(sandbox.base), { readOnly: true });
  const sql = "SELECT payload_json FROM orchestration_v2_projection_threads WHERE thread_id = 'parity-tree'";
  const path = JSON.parse(db.prepare(sql).get().payload_json).worktreePath;
  db.close();
  return path;
})();

function threadsOf(base) {
  const db = new DatabaseSync(database(base), { readOnly: true });
  db.exec("PRAGMA busy_timeout = 5000");
  const rows = db.prepare("SELECT thread_id, payload_json FROM orchestration_v2_projection_threads").all();
  db.close();
  return new Map(
    rows.map((row) => {
      const { settledOverride, settledAt } = JSON.parse(row.payload_json);
      return [row.thread_id, { settledOverride: settledOverride ?? null, settledAt: settledAt ?? null }];
    }),
  );
}

/** Lets a server run for its first minute and says what it did. */
async function firstMinute(name, command, base) {
  const before = threadsOf(base);
  const started = Date.now();
  const server = await startServer({
    command,
    upstream: UPSTREAM,
    sandbox: { ...sandbox, base, serverLog: join(root, `${name}.log`) },
    port: await freePort(),
  });
  const ready = Date.now();
  let [count, changedAt, slowest] = [-1, ready, 0];
  while (Date.now() - ready < Number(values.seconds) * 1000) {
    const asked = Date.now();
    await fetch(`${server.origin}/.well-known/t3/environment`).then((answer) => answer.text());
    slowest = Math.max(slowest, Date.now() - asked);
    const settled = [...threadsOf(base).values()].filter((t) => t.settledOverride === "settled").length;
    if (settled !== count) [count, changedAt] = [settled, Date.now()];
    await delay(500);
  }
  await server.stop();
  const after = threadsOf(base);
  const newly = [...after].filter(([id, t]) => !isDeepStrictEqual(t, before.get(id)));
  console.log(
    `${name}: ready after ${((ready - started) / 1000).toFixed(1)} s, ${newly.length} of ${after.size} threads changed, ` +
      `the last ${((changedAt - ready) / 1000).toFixed(1)} s after that; slowest answer ${slowest} ms; ` +
      `the worktree ${existsSync(worktree) ? "is there" : "IS GONE"}`,
  );
  return { after, newly: newly.length };
}

// The rows name the paths, so both servers find the folders where they were.
const imported = join(root, "imported");
execFileSync(talia, ["import", "--from", sandbox.base, "--to", imported], { env: sandbox.env, stdio: "ignore" });
const kept = `${sandbox.dir}.kept`;
execFileSync("cp", ["-a", sandbox.dir, kept]);
const theirs = await firstMinute("upstream", upstreamServer, sandbox.base);
rmSync(sandbox.dir, { recursive: true, force: true, maxRetries: 3 });
renameSync(kept, sandbox.dir);
const ours = await firstMinute("talia", `${talia} ${serve}`, imported);

const differences = [...theirs.after].filter(([id, t]) => !isDeepStrictEqual(t, ours.after.get(id)));
for (const [id, t] of differences.slice(0, 12)) {
  console.log(`${id}: upstream ${JSON.stringify(t)}, talia ${JSON.stringify(ours.after.get(id))}`);
}
const tree = ours.after.get("parity-tree");
console.log(`the worktree thread in talia: ${tree.settledOverride}`);
console.log(differences.length === 0 && theirs.newly > 0 ? "the same threads settled, at the same times" : `FAILED: ${differences.length} differ`);
if (differences.length > 0 || theirs.newly === 0 || !existsSync(worktree)) {
  console.log(readFileSync(join(root, "talia.log"), "utf8").slice(-3000));
  process.exitCode = 1;
}
process.exit();
