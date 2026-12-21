// Runs upstream's code and talia's on the same files: databases made by one
// are opened by the other, and the ownership lock is held against each other,
// by upstream's real server.
//
//   . scripts/upstream-env.sh
//   scripts/heavy cargo build -p talia-store --example tool
//   node crates/talia-store/upstream/check-interop.mjs target/debug/examples/tool
import * as NodeAssert from "node:assert/strict";
import * as NodeChildProcess from "node:child_process";
import * as NodeEvents from "node:events";
import * as NodeFS from "node:fs";
import * as NodeNet from "node:net";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeSqlite from "node:sqlite";
import * as NodeTimers from "node:timers/promises";
import { dump } from "./dump.mjs";
import { Effect, Migrations, References, server, upstreamModule, withDatabase } from "./lib.mjs";
import { stops } from "./seeds.mjs";

const tool = NodePath.resolve(process.argv[2] ?? "target/debug/examples/tool");
const Sqlite = await upstreamModule("src/persistence/Sqlite.ts");
const NodeServices = await upstreamModule("node_modules/@effect/platform-node/dist/NodeServices.js");
const SqlClient = await upstreamModule("node_modules/effect/dist/sql/SqlClient.js");

const HEAD = Math.max(...Migrations.migrationManifest.map(([id]) => id));
const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-store-interop-"));
const stateDir = (name) => {
  const directory = NodePath.join(root, name);
  NodeFS.mkdirSync(directory, { recursive: true });
  return directory;
};
const database = (directory) => NodePath.join(directory, "statev2.sqlite");
const talia = (...args) => NodeChildProcess.execFileSync(tool, args, { encoding: "utf8" });

// Opens a database as upstream's server does: its pragmas, then its migrator.
const upstreamOpens = (filename) =>
  Effect.runPromise(
    Effect.gen(function* () {
      const sql = yield* SqlClient.SqlClient;
      const history = yield* Migrations.checkMigrations();
      const integrity = yield* sql`PRAGMA integrity_check`;
      const foreignKeys = yield* sql`PRAGMA foreign_key_check`;
      NodeAssert.deepEqual(history, { latest: HEAD, preview: false });
      NodeAssert.equal(integrity[0].integrity_check, "ok");
      NodeAssert.equal(foreignKeys.length, 0);
    }).pipe(
      Effect.provide(Sqlite.layerFromPath(filename)),
      Effect.provide(NodeServices.layer),
      Effect.provideService(References.MinimumLogLevel, "Error"),
    ),
  );

const pragmas = (filename) => {
  const db = new NodeSqlite.DatabaseSync(filename);
  const read = (name) => Object.values(db.prepare(`PRAGMA ${name}`).get())[0];
  const values = ["journal_mode", "auto_vacuum", "page_size", "encoding", "user_version"].map(
    (name) => `${name}=${read(name)}`,
  );
  db.close();
  return values;
};

const same = (ours, theirs, context) => {
  NodeAssert.deepEqual(dump(ours), dump(theirs), context);
  NodeAssert.deepEqual(pragmas(ours), pragmas(theirs), context);
};

const freePort = async () => {
  const listener = NodeNet.createServer().listen(0, "127.0.0.1");
  await NodeEvents.once(listener, "listening");
  const { port } = listener.address();
  listener.close();
  return port;
};

const children = new Set();
const spawn = (command, args, options) => {
  const child = NodeChildProcess.spawn(command, args, options);
  child.output = "";
  for (const stream of [child.stdout, child.stderr]) {
    stream.on("data", (data) => (child.output += data));
  }
  child.exited = new Promise((resolve) => child.on("exit", (code) => resolve(code)));
  children.add(child);
  child.on("exit", () => children.delete(child));
  return child;
};

const until = async (what, child, condition) => {
  for (let attempt = 0; attempt < 600; attempt += 1) {
    if (condition()) return;
    if (child.exitCode !== null) break;
    await NodeTimers.setTimeout(100);
  }
  throw new Error(`no ${what}:\n${child.output}`);
};

// Upstream's server, with nothing of the real home in reach.
const upstreamServer = async (baseDir) => {
  const home = stateDir("home");
  return spawn(
    process.execPath,
    [
      NodePath.join(server, "src/bin.ts"),
      "serve",
      "--base-dir",
      baseDir,
      "--host",
      "127.0.0.1",
      "--port",
      String(await freePort()),
    ],
    {
      cwd: home,
      env: {
        HOME: home,
        PATH: `${NodePath.dirname(process.execPath)}:/usr/bin:/bin`,
        T3CODE_TELEMETRY_ENABLED: "false",
      },
    },
  );
};

const stop = async (child) => {
  child.kill("SIGTERM");
  const timer = setTimeout(() => child.kill("SIGKILL"), 15_000);
  await child.exited;
  clearTimeout(timer);
};

try {
  const ours = stateDir("fresh-talia");
  talia("migrate", ours);
  const theirs = stateDir("fresh-upstream");
  await upstreamOpens(database(theirs));
  same(database(ours), database(theirs), "fresh");
  await upstreamOpens(database(ours));
  console.log("fresh: the same; upstream opens talia's");

  for (const { at, seed } of stops) {
    if (at === 0) continue;
    const upstream = stateDir(`at-${at}-upstream`);
    const copy = stateDir(`at-${at}-talia`);
    await withDatabase(database(upstream), Migrations.runMigrations({ toMigrationInclusive: at }));
    const db = new NodeSqlite.DatabaseSync(database(upstream));
    db.exec(seed);
    db.close();
    NodeFS.copyFileSync(database(upstream), database(copy));
    talia("migrate", copy);
    await upstreamOpens(database(upstream));
    same(database(copy), database(upstream), `from ${at}`);
    await upstreamOpens(database(copy));
    console.log(`upstream database at ${at}: upgraded the same`);
  }

  // The other way: talia stops early and upstream finishes.
  const early = stateDir("talia-early");
  talia("migrate", early, "80");
  await upstreamOpens(database(early));
  NodeAssert.deepEqual(dump(database(early)).schema, dump(database(theirs)).schema);
  console.log("upstream finishes a database talia stopped at 80");

  const baseDir = stateDir("server");
  const userdata = stateDir("server/userdata");
  talia("migrate", userdata);
  const runtime = NodePath.join(userdata, "server-runtime.json");
  const running = await upstreamServer(baseDir);
  await until("upstream server", running, () => NodeFS.existsSync(runtime));
  const refused = spawn(tool, ["hold", userdata]);
  NodeAssert.notEqual(await refused.exited, 0);
  NodeAssert.match(refused.output, /already running/);
  console.log("upstream's server boots on talia's database and keeps talia out");
  await stop(running);

  const holding = spawn(tool, ["hold", userdata]);
  await until("talia holding", holding, () => holding.output.includes("held"));
  const second = await upstreamServer(baseDir);
  const code = await Promise.race([second.exited, NodeTimers.setTimeout(60_000, "running")]);
  NodeAssert.equal(code, 78, second.output);
  console.log("talia keeps upstream's server out (exit 78)");
  holding.stdin.end();
  NodeAssert.equal(await holding.exited, 0);
  await upstreamOpens(database(userdata));
  console.log(`talia opens what upstream's server left: ${talia("migrate", userdata).trim()}`);
} finally {
  for (const child of children) child.kill("SIGKILL");
  NodeFS.rmSync(root, { recursive: true, force: true });
}
process.exit(0);
