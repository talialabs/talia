// Writes tests/turn_item/*.json: what upstream's own `getTurnItem` handler
// (`ws.ts`) answers over the rows of tests/fixtures/*.json.
//
//   . scripts/upstream-env.sh
//   node crates/talia-thread-stream/upstream/make-turn-item-fixtures.mjs
//
// The handler is taken out of `ws.ts` as written; under it are upstream's real
// projection store and detail projection, joined as `ThreadManagementService`
// joins them for a thread that is not V1 and has no command still printing.
// A string too long to keep is written as its length and SHA-256.
import * as NodeCryptoHash from "node:crypto";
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
import { fill } from "./rows.mjs";

const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const fixtures = NodePath.join(here, "../tests/fixtures");
const out = NodePath.join(here, "../tests/turn_item");

const Schema = await upstreamModule("node_modules/effect/dist/Schema.js");
const SqlClient = await upstreamModule("node_modules/effect/dist/sql/SqlClient.js");
const contracts = await upstreamModule("node_modules/@t3tools/contracts/src/index.ts");
const ProjectionStore = await upstreamModule("src/orchestration-v2/ProjectionStore.ts");
const WireProjection = await upstreamModule("src/orchestration-v2/WireProjection.ts");
const NodeCrypto = await upstreamModule("node_modules/@effect/platform-node/dist/NodeCrypto.js");

const METHOD = "[ORCHESTRATION_V2_WS_METHODS.getTurnItem]: (input) =>";
const NEXT = "[ORCHESTRATION_V2_WS_METHODS.getTurnDiff]: (input) =>";

/** The handler of `ws.ts`, over the given thread service. */
function handler(threadManagement) {
  const source = NodeFS.readFileSync(NodePath.join(server, "src/ws.ts"), "utf8");
  const from = source.indexOf(METHOD);
  const to = source.indexOf(NEXT, from);
  if (from < 0 || to < 0) throw new Error("ws.ts no longer has the handler where it was");
  const body = source
    .slice(from + METHOD.indexOf("(input)"), to)
    .trimEnd()
    .replace(/,$/, "");
  const script = NodeModule.stripTypeScriptTypes(`const handle = ${body};`);
  const given = {
    Effect,
    threadManagement,
    OrchestrationV2GetThreadProjectionError: contracts.OrchestrationV2GetThreadProjectionError,
  };
  return new Function(...Object.keys(given), `${script}\nreturn handle;`)(...Object.values(given));
}

const encode = Schema.encodeSync(
  Schema.toCodecJson(contracts.OrchestrationV2GetTurnItemResult),
);

const LONG = 2000;
const condense = (value) => {
  if (typeof value === "string") {
    const bytes = Buffer.byteLength(value, "utf8");
    if (bytes <= LONG) return value;
    const digest = NodeCryptoHash.createHash("sha256").update(value, "utf8").digest("hex");
    return `<long ${bytes} ${digest}>`;
  }
  if (Array.isArray(value)) return value.map(condense);
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.entries(value).map(([key, one]) => [key, condense(one)]));
};

/**
 * @param changes SQL run in order on the named thread, each followed by a
 * question about the named item.
 */
async function record(name, changes = []) {
  const { rows } = JSON.parse(NodeFS.readFileSync(NodePath.join(fixtures, `${name}.json`), "utf8"));
  const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-turn-item-"));
  const file = NodePath.join(directory, "state.sqlite");
  try {
    await withDatabase(file, Migrations.runMigrations({}));
    const result = await withDatabase(
      file,
      Effect.gen(function* () {
        yield* fill(rows);
        const sql = yield* SqlClient.SqlClient;
        const projections = yield* ProjectionStore.ProjectionStoreV2;
        const handle = handler({
          getTurnItem: (input) =>
            projections.getTurnItem(input).pipe(
              Effect.map((item) => ({
                item: item === null ? null : WireProjection.projectTurnItemForDetail(item),
              })),
            ),
        });
        const cases = [];
        const ask = (input, more = {}) =>
          Effect.gen(function* () {
            const answer = yield* handle(input).pipe(
              Effect.map((result) => condense(encode(result))),
              Effect.catch((error) =>
                Effect.succeed({
                  _tag: error._tag,
                  threadId: error.threadId,
                  message: error.message,
                }),
              ),
            );
            cases.push({ input, answer: JSON.stringify(answer), ...more });
          });
        const table = rows.orchestration_v2_projection_turn_items;
        const column = (row, key) => row[table[0].indexOf(key)];
        const items = table.slice(1).map((row) => ({
          threadId: column(row, "thread_id"),
          itemId: column(row, "turn_item_id"),
        }));
        for (const input of items.slice(0, 40)) yield* ask(input);
        const [{ threadId, itemId }] = items;
        yield* ask({ threadId, itemId: "item:nowhere" });
        yield* ask({ threadId: "thread:nowhere", itemId });
        yield* ask({ threadId, itemId, revision: "2" });
        for (const { change, item } of changes) {
          yield* sql.unsafe(change, [threadId]);
          yield* ask({ threadId, itemId: item }, { sql: change });
        }
        return { cases };
      }).pipe(Effect.provide(ProjectionStore.layer.pipe(Layer.provide(NodeCrypto.layer)))),
    );
    NodeFS.mkdirSync(out, { recursive: true });
    NodeFS.writeFileSync(NodePath.join(out, `${name}.json`), `${JSON.stringify(result)}\n`);
    const failed = result.cases.filter((one) => one.answer.includes('"_tag"')).length;
    console.log(name, `${result.cases.length} cases, ${failed} errors`);
  } finally {
    NodeFS.rmSync(directory, { recursive: true, force: true });
  }
}

// SQL for one item of the bulky thread.
const text = (value) => `'${value.replaceAll("'", "''")}'`;
const json = (value) => `json(${text(JSON.stringify(value))})`;
const many = (count, unit) => `replace(hex(zeroblob(${count})), '00', ${text(unit)})`;
const BIG = 300000;
const item = (number) => `item:bulky:${number}`;
const update = (number, expression, columns = "") => ({
  item: item(number),
  change: `UPDATE orchestration_v2_projection_turn_items
    SET payload_json = ${expression}${columns}
    WHERE thread_id = ? AND turn_item_id = '${item(number)}'`,
});
const set = (number, values) =>
  update(
    number,
    `json_set(payload_json, ${Object.entries(values)
      .map(([path, value]) => `'$.${path}', ${value}`)
      .join(", ")})`,
  );
const remove = (number, ...paths) =>
  update(number, `json_remove(payload_json, ${paths.map((path) => `'$.${path}'`).join(", ")})`);
const block = (value) => `json_object('type', 'text', 'text', ${value})`;
const image = json({ type: "image", mimeType: "image/PNG", data: "aGVsbG8=" });
const sourced = json({
  type: "image",
  source: { type: "base64", media_type: "image/jpeg", data: "aGVsbG8=" },
});
const bare = json({ type: "image", mimeType: "image/webp" });
const vector = json({ type: "image", mimeType: "image/svg+xml", data: "PHN2Zz4=" });
const linked = json({ type: "image", source: { type: "url", url: "https://example.com/a.png" } });
const app = json({
  attachmentId: "att-1",
  server: "srv",
  tool: "show",
  resourceUri: "ui://widgets/one",
  csp: { connectDomains: ["https://example.com"], other: ["x"] },
  permissions: { camera: {}, other: {} },
  prefersBorder: true,
  extra: 1,
});
const appOutput = (result) => `json_object('t3McpApp', ${app}, 'result', ${result})`;
const notification = (values) =>
  set(11, {
    type: "'notification'",
    source: json({ kind: "background_command" }),
    outcome: "'completed'",
    ...values,
  });

const BULKY = [
  // Commands: the split of a character, and no output at all.
  set(6, { input: `'a' || ${many(100000, "😀")}`, output: many(200000, "é") }),
  set(6, { input: many(BIG, "x"), output: text("short") }),
  remove(7, "output"),
  set(7, { output: many(131072, "é") }),
  set(7, { output: many(262144, "z") }),
  set(7, { output: many(262145, "z") }),
  // Dynamic tools: what is too large becomes its own cut JSON.
  set(2, {
    input: `json_object('note', ${many(BIG, "x")}, 'n', 1)`,
    output: `json_array(${block(many(BIG, "y"))}, ${image}, ${sourced}, ${vector}, ${linked}, ${bare})`,
  }),
  set(2, { input: many(BIG, "q"), output: `json_array(${block("'small'")}, ${image}, ${vector})` }),
  set(2, { input: json({ small: true }), output: `json_object('content', json_array(${block(many(BIG, "y"))}, ${sourced}))` }),
  set(2, { output: `json_object('content', json_array(${image}), 'other', 1)` }),
  set(2, { output: many(BIG, "w") }),
  set(2, { output: "null" }),
  set(2, { output: "7" }),
  set(2, { output: image }),
  remove(2, "output"),
  // MCP apps keep an object.
  set(3, { output: appOutput(`json_object('content', json_array(${block("'small'")}, ${image}))`) }),
  set(3, {
    output: appOutput(
      `json_object('structuredContent', json_object('a', 1), 'content', json_array(${block("'first'")}, ${image}, ${block(many(BIG, '"'))}, ${block("'tail'")}))`,
    ),
  }),
  set(3, {
    output: appOutput(
      `json_object('content', json_array(${block(many(BIG, "é\n"))}), 'isError', json('false'))`,
    ),
  }),
  set(3, { output: appOutput(`json_object('big', ${many(BIG, "z")}, 'content', json_array(${block("'x'")}))`) }),
  set(3, { output: appOutput(`json_object('content', json_array(${block("'kept'")}, json_object('type', 'resource', 'blob', ${many(BIG, "b")}), ${block("'lost'")}))`) }),
  set(3, { output: appOutput(`json_object('rows', ${many(BIG, "r")})`) }),
  set(3, { output: appOutput(many(BIG, "s")) }),
  set(3, { output: appOutput("json('null')") }),
  set(3, { output: `json_object('t3McpApp', json_object('server', 'srv'), 'result', ${many(BIG, "t")})` }),
  set(3, { output: `json_object('result', 'ok', 'more', ${image})` }),
  // File changes: the strings only when there is no diff.
  set(5, { diffStr: many(BIG, "d"), status: "'completed'" }),
  set(5, { status: "'failed'" }),
  remove(5, "diffStr"),
  set(5, { oldStr: many(BIG, "o"), newStr: many(BIG, "n") }),
  set(5, { diffStr: "'   '" }),
  remove(5, "diffStr", "oldStr", "newStr"),
  // Subagents.
  set(8, { prompt: many(BIG, "p"), result: many(BIG, "r"), progress: many(BIG, "g") }),
  set(8, { result: "null", progress: "'soon'", promptOmitted: "json('true')", resultOmitted: "json('true')" }),
  remove(8, "progress"),
  // What a snapshot would have cut stays.
  set(9, { text: many(BIG, "t"), textOmitted: "json('true')" }),
  set(10, {
    filesOmitted: "json('true')",
    files: `json((WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 260)
      SELECT json_group_array(json_object('path', 'src/' || i, 'kind', 'modified',
        'additions', i, 'deletions', 1)) FROM n))`,
  }),
  // A notice about a command whose summary lost its end.
  set(6, { input: "'cat big'" }),
  set(7, { input: "'  cat other\n'" }),
  {
    ...update(
      11,
      `json_set(json_remove(payload_json, '$.planId', '$.markdown', '$.streaming'),
        '$.type', 'notification', '$.source', json('{"kind":"background_command"}'),
        '$.outcome', 'completed', '$.summary', 'Command "cat b…" finished (exit 1)',
        '$.detail', '  ')`,
      ", type = 'notification'",
    ),
  },
  notification({ summary: text('Command "cat o…" failed'), detail: "''" }),
  notification({ summary: text('Command "cat …" was stopped'), detail: "''" }),
  notification({ summary: text('Command "cat b…" and command "x" finished') }),
  notification({ summary: text('Command "cat b…", command "x" finished') }),
  notification({ summary: text('Command "cat b" finished') }),
  notification({ summary: text('Command "dog…" updated') }),
  remove(11, "detail"),
  notification({ summary: text('Command "cat b…" updated (exit -1)') }),
  notification({ detail: text("kept as it is") }),
  notification({ detail: many(BIG, "n") }),
  notification({ detail: "''", source: json({ kind: "background_task" }) }),
  notification({ detail: many(BIG, "m") }),
  // Which commands count: the same one twice is one, and neither a later
  // one, one of another run, nor one of another provider thread.
  set(7, { input: "'cat big'" }),
  notification({ detail: "''", source: json({ kind: "background_command" }) }),
  {
    ...notification({ detail: "''", ordinal: "1" }),
    change: notification({ detail: "''", ordinal: "1" }).change.replace(
      "WHERE",
      ", ordinal = 1 WHERE",
    ),
  },
  {
    ...notification({ detail: "''", ordinal: "1000011", runId: "'run:other'" }),
    change: notification({ detail: "''", ordinal: "1000011", runId: "'run:other'" }).change.replace(
      "WHERE",
      ", ordinal = 1000011, run_id = 'run:other' WHERE",
    ),
  },
  {
    ...notification({ detail: "''", runId: "'run:bulky:1'", providerThreadId: "'provider-thread:x'" }),
    change: notification({
      detail: "''",
      runId: "'run:bulky:1'",
      providerThreadId: "'provider-thread:x'",
    }).change.replace("WHERE", ", run_id = 'run:bulky:1', provider_thread_id = 'provider-thread:x' WHERE"),
  },
  notification({ detail: "''", source: json({ kind: "background_command" }), runId: "json('null')" }),
  // A handoff loses its summary as everywhere else.
  set(12, {
    type: "'handoff'",
    contextHandoffId: "'context-handoff:1'",
    fromProviderThreadIds: json([]),
    toProviderThreadId: "'provider-thread:1'",
    fromProviderInstanceIds: json(["codex"]),
    toProviderInstanceId: "'claudeAgent'",
    strategy: "'full_thread_summary'",
    summary: many(BIG, "h"),
  }),
  // A deleted thread still shows its items.
  {
    item: item(6),
    change: `UPDATE orchestration_v2_projection_threads
      SET payload_json = json_set(payload_json, '$.deletedAt', '2026-01-02T03:04:05.000Z')
      WHERE thread_id = ?`,
  },
];

await record("syn_bulky", BULKY);
await record("todo_list");
await record("subagent_v2");
await record("web_search");
await record("kiro_fork_from_turn");
process.exit(0);
