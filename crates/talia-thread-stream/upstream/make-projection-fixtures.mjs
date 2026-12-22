// Writes tests/projection/*.json: what upstream's own `getThreadProjection`
// handler (`ws.ts`) answers over the rows of tests/fixtures/*.json.
//
//   . scripts/upstream-env.sh
//   node crates/talia-thread-stream/upstream/make-projection-fixtures.mjs
//
// The handler is taken out of `ws.ts` as written and run over upstream's real
// projection store, so the choice between the two reads and the slicing are
// upstream's too. Each case is an input with the number of its answer.
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

import {
  Effect,
  Layer,
  Migrations,
  server,
  upstreamModule,
  withDatabase,
} from "../../talia-store/upstream/lib.mjs";

const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const fixtures = NodePath.join(here, "../tests/fixtures");
const out = NodePath.join(here, "../tests/projection");

const Schema = await upstreamModule("node_modules/effect/dist/Schema.js");
const SqlClient = await upstreamModule("node_modules/effect/dist/sql/SqlClient.js");
const contracts = await upstreamModule("node_modules/@t3tools/contracts/src/index.ts");
const ProjectionStore = await upstreamModule("src/orchestration-v2/ProjectionStore.ts");
const WireProjection = await upstreamModule("src/orchestration-v2/WireProjection.ts");
const Paging = await upstreamModule("src/orchestration-v2/threadHistoryPaging.ts");
const NodeCrypto = await upstreamModule("node_modules/@effect/platform-node/dist/NodeCrypto.js");

const METHOD = "[ORCHESTRATION_V2_WS_METHODS.getThreadProjection]: (input) => {";
const NEXT = "[ORCHESTRATION_V2_WS_METHODS.subscribeShell]: (input) =>";

/** The handler of `ws.ts`, over the given thread service. */
function handler(threadManagement) {
  const source = NodeFS.readFileSync(NodePath.join(server, "src/ws.ts"), "utf8");
  const from = source.indexOf(METHOD);
  const to = source.indexOf(NEXT, from);
  if (from < 0 || to < 0) throw new Error("ws.ts no longer has the handler where it was");
  const body = source.slice(from + METHOD.indexOf("(input)"), to).trimEnd().replace(/,$/, "");
  const script = NodeModule.stripTypeScriptTypes(`const handle = ${body};`);
  const given = {
    Effect,
    threadManagement,
    buildBoundedThreadProjection: Paging.buildBoundedThreadProjection,
    THREAD_HISTORY_SNAPSHOT_ROW_LIMIT: Paging.THREAD_HISTORY_SNAPSHOT_ROW_LIMIT,
    projectThreadProjectionForWire: WireProjection.projectThreadProjectionForWire,
    omitProjectionCheckpointFilesForWire: WireProjection.omitProjectionCheckpointFilesForWire,
    ProjectionStoreThreadNotFoundError: ProjectionStore.ProjectionStoreThreadNotFoundError,
    OrchestrationV2GetThreadProjectionError: contracts.OrchestrationV2GetThreadProjectionError,
  };
  return new Function(...Object.keys(given), `${script}\nreturn handle;`)(...Object.values(given));
}

const encode = Schema.encodeSync(Schema.toCodecJson(contracts.OrchestrationV2ThreadProjection));

// Every list but the two that are only read through the window.
const RECORDS = [
  "runs",
  "attempts",
  "nodes",
  "subagents",
  "providerSessions",
  "providerThreads",
  "providerTurns",
  "runtimeRequests",
  "plans",
  "checkpointScopes",
  "checkpoints",
  "contextHandoffs",
  "contextTransfers",
];

/** The inputs asked about one thread. */
function inputs(threadId, subagentId, long) {
  const all = [
    {},
    { fields: ["runs"] },
    { fields: [] },
    { acceptPrunedOffWindowMessages: true, fields: ["runs"] },
  ];
  if (!long) {
    all.push(
      { acceptPrunedOffWindowMessages: true },
      { omitCheckpointFiles: true },
      { fields: RECORDS },
      { fields: RECORDS, omitCheckpointFiles: true },
      { fields: ["checkpoints", "checkpointScopes"], omitCheckpointFiles: true },
      { fields: ["messages", "runs"] },
      { fields: ["turnItems", "checkpoints"], omitCheckpointFiles: true },
    );
  }
  if (subagentId !== undefined) {
    all.push(
      { fields: ["subagents"], subagentId },
      { fields: ["runs"], subagentId },
      { fields: ["subagents", "turnItems"], subagentId },
      { fields: ["subagents"], subagentId: "node:nowhere" },
      { subagentId: "node:nowhere" },
    );
  }
  return all.map((input) => ({ threadId, ...input }));
}

/** Puts a fixture's rows into a database with upstream's schema. */
const fill = (rows) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    const counts = (name) => (/_(counts|buckets)$/.test(name) ? 1 : 0);
    // Triggers keep the counts; the fixture's own rows go in last and replace.
    for (const name of Object.keys(rows).sort((a, b) => counts(a) - counts(b))) {
      const [columns, ...values] = rows[name];
      const marks = columns.map(() => "?").join(", ");
      for (const row of values) {
        yield* sql.unsafe(
          `INSERT OR REPLACE INTO ${name} (${columns.join(", ")}) VALUES (${marks})`,
          row,
        );
      }
    }
  });

async function record(name, extra = []) {
  const { rows } = JSON.parse(NodeFS.readFileSync(NodePath.join(fixtures, `${name}.json`), "utf8"));
  const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-projection-"));
  const file = NodePath.join(directory, "state.sqlite");
  try {
    await withDatabase(file, Migrations.runMigrations({}));
    const result = await withDatabase(
      file,
      Effect.gen(function* () {
        yield* fill(rows);
        const sql = yield* SqlClient.SqlClient;
        const projections = yield* ProjectionStore.ProjectionStoreV2;
        // As `ThreadManagementService` answers for threads that are not V1.
        const handle = handler({
          getThreadRecords: projections.getThreadRecords,
          getThreadSnapshotWindow: projections.getThreadSnapshotWindow,
        });
        const answers = [];
        const cases = [];
        const ask = (input, more = {}) =>
          Effect.gen(function* () {
            const answer = yield* handle(input).pipe(
              Effect.map((projection) => JSON.stringify(encode(projection))),
              Effect.catch((error) =>
                Effect.succeed(
                  JSON.stringify({
                    _tag: error._tag,
                    threadId: error.threadId,
                    message: error.message,
                  }),
                ),
              ),
            );
            let number = answers.indexOf(answer);
            if (number < 0) number = answers.push(answer) - 1;
            cases.push({ input, answer: number, ...more });
          });
        const threads = rows.orchestration_v2_projection_threads;
        const threadIds = threads.slice(1).map((row) => row[threads[0].indexOf("thread_id")]);
        const long = name.startsWith("syn_");
        for (const threadId of threadIds) {
          const [subagent] = yield* sql`SELECT subagent_id FROM
            orchestration_v2_projection_subagents WHERE thread_id = ${threadId} LIMIT 1`.pipe(
            Effect.catch(() => Effect.succeed([])),
          );
          for (const input of inputs(threadId, subagent?.subagent_id, long)) yield* ask(input);
        }
        yield* ask({ threadId: "thread:nowhere" });
        yield* ask({ threadId: "thread:nowhere", fields: ["runs"] });
        // Changes to the rows, each with the inputs asked after it.
        for (const { change, ask: after } of extra) {
          const [threadId] = threadIds;
          yield* sql.unsafe(change, [threadId]);
          for (const [index, input] of after.entries()) {
            yield* ask({ threadId, ...input }, index === 0 ? { sql: change } : {});
          }
        }
        return { answers, cases };
      }).pipe(Effect.provide(ProjectionStore.layer.pipe(Layer.provide(NodeCrypto.layer)))),
    );
    NodeFS.mkdirSync(out, { recursive: true });
    NodeFS.writeFileSync(NodePath.join(out, `${name}.json`), `${JSON.stringify(result)}\n`);
    console.log(name, `${result.cases.length} cases, ${result.answers.length} answers`);
  } finally {
    NodeFS.rmSync(directory, { recursive: true, force: true });
  }
}

const DELETE = {
  change: `UPDATE orchestration_v2_projection_threads
    SET payload_json = json_set(payload_json, '$.deletedAt', '2026-01-02T03:04:05.000Z')
    WHERE thread_id = ?`,
  ask: [{}, { fields: ["runs"] }],
};

// No recorded checkpoint lists a file, so they are given two, or more than a
// client is sent.
const FILES = (table, count) => ({
  change: `UPDATE ${table} SET payload_json = json_set(payload_json, '$.files', json(
    (WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ${count})
     SELECT json_group_array(json_object('path', 'src/' || i, 'kind', 'modified',
       'additions', i, 'deletions', 1)) FROM n)))
    WHERE thread_id = ? AND ${table.endsWith("turn_items") ? "type = 'checkpoint'" : "1"}`,
  ask: [
    {},
    { omitCheckpointFiles: true },
    { fields: ["checkpoints"] },
    { fields: ["checkpoints"], omitCheckpointFiles: true },
    { fields: ["turnItems"], omitCheckpointFiles: true },
  ],
});

await record("todo_list", [
  FILES("orchestration_v2_projection_checkpoints", 2),
  FILES("orchestration_v2_projection_turn_items", 2),
  FILES("orchestration_v2_projection_checkpoints", 260),
  DELETE,
]);
await record("subagent_v2");
await record("kiro_fork_from_turn");
await record("thread_rollback");
await record("web_search");
await record("syn_many_turns");
await record("syn_long_turn");
process.exit(0);
