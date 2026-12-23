// Asks upstream's `KeepAwake.hasProviderWork` over made-up rows, in a database
// its own migrations made, and records rows and answers into
// provider-work.json.
//
//   . scripts/upstream-env.sh
//   node crates/talia-reads/tests/upstream/make-provider-work.mjs
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh");
const server = NodePath.join(upstream, "apps/server");
const require = NodeModule.createRequire(NodePath.join(server, "package.json"));
const load = (path) => import(NodeURL.pathToFileURL(path).href);
const dependency = (name) => load(require.resolve(name));
const source = (path) => load(NodePath.join(server, "src", path));
const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));

const Effect = await dependency("effect/Effect");
const Logger = await dependency("effect/Logger");
const SqlClient = await dependency("effect/sql/SqlClient");
const NodeServices = await dependency("@effect/platform-node/NodeServices");
const Sqlite = await source("persistence/Sqlite.ts");
const KeepAwake = await source("background/KeepAwake.ts");

const run = (status, ordinal = 0) =>
  `INSERT INTO orchestration_v2_projection_runs (run_id, thread_id, ordinal, provider, status, requested_at, payload_json) VALUES ('${status}', 't', ${ordinal}, 'codex', '${status}', '', '{}')`;
const providerThread = (payload, owner = "'t'") =>
  `INSERT INTO orchestration_v2_projection_provider_threads (provider_thread_id, thread_id, provider, status, updated_at, payload_json) VALUES ('p', ${owner}, 'codex', 'idle', '', '${payload}')`;
const thread = (deleted) =>
  `INSERT INTO orchestration_v2_projection_threads (thread_id, project_id, title, default_provider, runtime_mode, interaction_mode, created_at, updated_at, deleted_at, payload_json) VALUES ('t', 'p', 't', 'codex', 'full-access', 'default', '', '', ${deleted ? "'then'" : "NULL"}, '{}')`;
const tasks = (...list) => JSON.stringify({ pendingBackgroundTasks: list });
const waited = tasks({ kind: "monitor", awaited: true });

const cases = [
  ["nothing", []],
  ...["queued", "preparing", "starting", "running", "waiting"].map((status) => [
    `a ${status} run`,
    [run(status)],
  ]),
  ["runs that are over", ["completed", "failed", "interrupted", "cancelled"].map(run)],
  ["a task that is waited for", [thread(false), providerThread(waited)]],
  ["a subagent", [providerThread(tasks({ kind: "subagent" }))]],
  ["a background task", [providerThread(tasks({ kind: "background_task", awaited: false }))]],
  ["a task nobody waits for", [providerThread(tasks({ kind: "monitor", awaited: false }))]],
  ["one of two is waited for", [providerThread(tasks({ kind: "monitor" }, { awaited: true }))]],
  ["no tasks", [providerThread(tasks())]],
  ["a payload that is not JSON", [providerThread("{")]],
  ["a deleted thread's task", [thread(true), providerThread(waited)]],
  ["a task of no thread", [providerThread(waited, "NULL")]],
];

const ask = (statements) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    for (const statement of statements) yield* sql.unsafe(statement);
    return yield* KeepAwake.hasProviderWork;
  }).pipe(Effect.provide(Sqlite.layerMemory), Effect.provide(NodeServices.layer));

const recorded = [];
for (const [name, statements] of cases) {
  const work = await Effect.runPromise(ask(statements).pipe(Effect.provide(Logger.layer([]))));
  recorded.push({ name, statements, work });
}
NodeFS.writeFileSync(
  NodePath.join(here, "provider-work.json"),
  `${JSON.stringify(recorded, null, 1)}\n`,
);
