// What upstream does to a database when threads are deleted: which attachment
// files each thread's records name (`ProjectionStore.getThreadAttachmentIds`)
// and which rows the purge leaves (`ProjectionMaintenance`). The rows are made
// up here; upstream's own code reads and deletes them on a database its
// migrations made. Started by record.sh with upstream's server package as the
// working directory. tests/it/purge.rs and talia-reads' tests/it/attachments.rs
// replay what it writes.
import { writeFileSync } from "node:fs";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as SqlClient from "effect/sql/SqlClient";

import * as ProjectionMaintenance from "./src/orchestration-v2/ProjectionMaintenance.ts";
import * as ProjectionStore from "./src/orchestration-v2/ProjectionStore.ts";
import * as SqlitePersistence from "./src/persistence/Sqlite.ts";

const out = process.argv[2];
const AT = "2026-12-01T00:00:00.000Z";

const rows = [];
const row = (table, values) => rows.push([table, values]);
const json = JSON.stringify;

/** `segment-uuid(-extension)`, the shape of a stored attachment's id. */
const file = (thread, number, extension) =>
  `${thread.replace(/:/g, "-")}-00000000-0000-4000-8000-${String(number).padStart(12, "0")}${
    extension ? `-${extension}` : ""
  }`;
const attached = (...ids) => ids.map((id) => ({ type: "file", id, name: "f", mimeType: "text/plain", sizeBytes: 1 }));

function thread(id, { deleted = true, forkedFrom = null, sideChat, title = `Title of ${id}`, guestShare } = {}) {
  row("orchestration_v2_projection_threads", {
    thread_id: id,
    project_id: "project",
    title,
    deleted_at: deleted ? AT : null,
    payload_json: json({
      id,
      title,
      forkedFrom,
      lineage: { rootThreadId: id, ...(sideChat === undefined ? {} : { sideChat }) },
      ...(guestShare ? { guestShare } : {}),
    }),
  });
}

function run(threadId, ordinal) {
  const id = `run:${threadId}:${ordinal}`;
  row("orchestration_v2_projection_runs", {
    run_id: id,
    thread_id: threadId,
    ordinal,
    status: "completed",
    payload_json: json({ id }),
  });
  return id;
}

let messages = 0;
function message(threadId, runId, ...ids) {
  const id = `message:${++messages}`;
  row("orchestration_v2_projection_messages", {
    message_id: id,
    thread_id: threadId,
    run_id: runId,
    payload_json: json({ id, text: `secret of ${threadId}`, attachments: attached(...ids) }),
  });
}

let items = 0;
function item(threadId, runId, type, fields) {
  const id = `item:${++items}`;
  row("orchestration_v2_projection_turn_items", {
    turn_item_id: id,
    thread_id: threadId,
    run_id: runId,
    ordinal: items,
    type,
    payload_json: json({ id, type, ...fields }),
  });
}

const forkOf = (threadId, ordinal) => ({ type: "run", threadId, runId: `run:${threadId}:${ordinal}` });
function fork(source, target, ordinal, options = {}) {
  thread(target, { forkedFrom: forkOf(source, ordinal), ...options });
  row("orchestration_v2_projection_context_transfers", {
    context_transfer_id: `transfer:${source}:${target}`,
    source_thread_id: source,
    target_thread_id: target,
    type: "fork",
    status: "consumed",
    payload_json: "{}",
  });
}

const versions = new Map();
function event(threadId, type, payload, metadata = { provider: "secret" }) {
  const version = (versions.get(threadId) ?? 0) + 1;
  versions.set(threadId, version);
  row("orchestration_events", {
    event_id: `event:${threadId}:${version}`,
    aggregate_kind: "thread",
    stream_id: threadId,
    stream_version: version,
    event_type: type,
    occurred_at: AT,
    actor_kind: "client",
    payload_json: json(payload),
    metadata_json: json(metadata),
    application_event_version: 2,
  });
}
const history = (threadId, title = `Title of ${threadId}`) => {
  event(threadId, "thread.created", { id: threadId, title, guestShare: { id: "share" } });
  event(threadId, "message.updated", { text: `secret of ${threadId}` });
  event(threadId, "run.updated", { status: "running" });
  event(threadId, "run.updated", { status: "completed", note: `secret of ${threadId}` });
  event(threadId, "thread.deleted", { id: threadId, title });
};

let effects = 0;
function effect(threadId, type, status, payload = {}, error = null) {
  const id = `effect:${++effects}`;
  row("orchestration_v2_effect_outbox", {
    effect_id: id,
    command_id: `command:${effects}`,
    thread_id: threadId,
    effect_type: type,
    payload_json: json({ type, ...payload }),
    status,
    attempt_count: 1,
    available_at: AT,
    last_error: error,
    created_at: AT,
    updated_at: AT,
  });
}

/** One row in each of the other tables that hold a thread's text. */
function content(threadId) {
  const key = `${threadId}`;
  row("orchestration_v2_turn_item_positions", { thread_id: threadId, turn_item_id: `position:${key}`, position: 1 });
  row("orchestration_v2_projection_nodes", { node_id: `node:${key}`, thread_id: threadId, payload_json: "{}" });
  row("orchestration_v2_projection_context_handoffs", { handoff_id: `handoff:${key}`, thread_id: threadId, payload_json: "{}" });
  row("orchestration_v2_projection_runtime_requests", { request_id: `request:${key}`, thread_id: threadId, payload_json: "{}" });
  row("orchestration_v2_projection_plans", { plan_id: `plan:${key}`, thread_id: threadId, payload_json: "{}" });
  row("mcp_app_model_context", { thread_id: threadId });
  row("projection_thread_messages", { message_id: `legacy:${key}`, thread_id: threadId, text: `secret of ${threadId}` });
}

// A thread with every kind of record, file and effect.
const plain = "thread:plain";
thread(plain, {
  guestShare: {
    id: "share",
    messages: [
      { status: "pending", attachments: attached(file(plain, 8)) },
      { status: "sent", attachments: attached(file(plain, 9)) },
    ],
  },
});
const first = run(plain, 1);
message(plain, first, file(plain, 1, "png"), file(plain, 2));
message(plain, null, file(plain, 3, "txt"));
item(plain, first, "user_input_request", {
  questionAnswer: { attachmentsByQuestionId: { q1: attached(file(plain, 4)), q2: attached(file(plain, 1, "png")) } },
});
const shown = (attachmentId) => ({ htmlRender: { attachmentId, title: "Page", height: 100 } });
item(plain, first, "dynamic_tool", { toolName: "mcp__t3-code__html_render", output: shown(file(plain, 5, "html")) });
item(plain, first, "dynamic_tool", { toolName: "html_render", output: shown(file("thread:other", 6, "html")) });
item(plain, first, "dynamic_tool", { toolName: "html_render", output: { isError: true, ...shown(file(plain, 7, "html")) } });
item(plain, first, "dynamic_tool", { toolName: "some_other_tool", output: shown(file(plain, 10, "html")) });
item(plain, first, "dynamic_tool", {
  toolName: "mcp__claude_ai_Docs__show",
  output: {
    t3McpApp: {
      attachmentId: file(plain, 11, "html"),
      server: "claude.ai Docs",
      tool: "show",
      resourceUri: "ui://docs/show",
    },
  },
});
item(plain, first, "dynamic_tool", {
  toolName: "srv.tool",
  output: { t3McpApp: { attachmentId: file(plain, 12, "html"), server: "srv", tool: "another", resourceUri: "ui://x" } },
});
item(plain, null, "dynamic_tool", { toolName: "preview_recording_stop", output: { id: file(plain, 13, "webm") } });
history(plain);
event(plain, "turn-item.updated", { text: `secret of ${plain}` });
content(plain);
effect(plain, "provider-session.detach", "succeeded", { detail: "secret" });
effect(plain, "provider-turn.start", "cancelled");
effect(plain, "thread-title.generate", "failed", { title: "secret title" }, "secret error");
effect(plain, "runtime-request.respond", "failed", { answers: { q: "secret" }, feedback: "secret", keep: 1 }, "secret error");
effect(plain, "thread-content.purge", "running");
effect(plain, "thread-title.generate", "pending");
row("orchestration_v2_legacy_imports", { thread_id: plain, transcript_imported_at: null });
row("projection_threads", { thread_id: plain, title: `Title of ${plain}` });

// A live fork shows the first two runs of a deleted thread.
const source = "thread:source";
thread(source);
for (const ordinal of [1, 2, 3]) run(source, ordinal);
message(source, `run:${source}:1`, file(source, 1), file(source, 4));
message(source, `run:${source}:2`, file(source, 2));
message(source, `run:${source}:3`, file(source, 3), file(source, 4));
history(source);
fork(source, "thread:fork", 2, { deleted: false });
run("thread:fork", 1);
message("thread:fork", "run:thread:fork:1", file("thread:fork", 1));

// A fork of a deleted fork keeps both.
const chain = "thread:chain";
thread(chain);
run(chain, 1);
message(chain, `run:${chain}:1`, file(chain, 1));
history(chain);
fork(chain, "thread:chain-middle", 1);
run("thread:chain-middle", 1);
message("thread:chain-middle", "run:thread:chain-middle:1", file("thread:chain-middle", 1));
history("thread:chain-middle");
fork("thread:chain-middle", "thread:chain-leaf", 1, { deleted: false });
run("thread:chain-leaf", 1);
message("thread:chain-leaf", "run:thread:chain-leaf:1", file("thread:chain-leaf", 1));
history("thread:chain-leaf");

// Deleting the last fork of a run frees what its source kept for it.
const gone = "thread:gone";
thread(gone);
for (const ordinal of [1, 2]) run(gone, ordinal);
message(gone, `run:${gone}:1`, file(gone, 1));
message(gone, `run:${gone}:2`, file(gone, 2));
history(gone);
fork(gone, "thread:gone-early", 1, { deleted: false });
fork(gone, "thread:gone-late", 2, { deleted: false });
run("thread:gone-late", 1);
message("thread:gone-late", "run:thread:gone-late:1", file("thread:gone-late", 1));
history("thread:gone-late");

// A side chat does not show its parent's history.
thread("thread:asked");
run("thread:asked", 1);
message("thread:asked", "run:thread:asked:1", file("thread:asked", 1));
history("thread:asked");
fork("thread:asked", "thread:aside", 1, { deleted: false, sideChat: true });

// A live parent's open task keeps the child; a finished one does not.
thread("thread:parent", { deleted: false });
for (const [child, status] of [["thread:child", "running"], ["thread:done", "completed"]]) {
  thread(child);
  message(child, null, file(child, 1));
  history(child);
  row("orchestration_v2_projection_subagents", {
    subagent_id: `task:${child}`,
    thread_id: "thread:parent",
    child_thread_id: child,
    status,
    payload_json: "{}",
  });
}

// A merge-back that waits still reads its source.
thread("thread:merge");
message("thread:merge", null);
history("thread:merge");
row("orchestration_v2_projection_context_transfers", {
  context_transfer_id: "transfer:merge",
  source_thread_id: "thread:merge",
  target_thread_id: "thread:parent",
  type: "merge_back",
  status: "pending",
  payload_json: "{}",
});

// An effect that has yet to run reads the thread.
thread("thread:busy");
message("thread:busy", null);
history("thread:busy");
effect("thread:busy", "provider-session.detach", "pending");

// A live thread, and a deleted one that someone named like a tombstone.
thread("thread:live", { deleted: false });
run("thread:live", 1);
message("thread:live", "run:thread:live:1", file("thread:live", 1));
history("thread:live");
content("thread:live");
effect("thread:live", "provider-turn.start", "succeeded");
thread("thread:named", { title: "Deleted thread" });
history("thread:named");

const TABLES = {
  orchestration_v2_projection_threads: "thread_id, title, deleted_at, payload_json",
  orchestration_v2_turn_item_positions: "thread_id",
  orchestration_v2_projection_turn_items: "thread_id, turn_item_id",
  orchestration_v2_projection_messages: "thread_id, message_id",
  orchestration_v2_projection_nodes: "thread_id",
  orchestration_v2_projection_runs: "thread_id, run_id",
  orchestration_v2_projection_subagents: "thread_id, subagent_id",
  orchestration_v2_projection_context_handoffs: "thread_id",
  orchestration_v2_projection_runtime_requests: "thread_id",
  orchestration_v2_projection_plans: "thread_id",
  orchestration_v2_projection_context_transfers: "context_transfer_id",
  mcp_app_model_context: "thread_id",
  projection_thread_messages: "thread_id, message_id",
  orchestration_events: "stream_id, stream_version, event_type, payload_json, metadata_json",
  orchestration_v2_effect_outbox: "effect_id, status, payload_json, last_error",
  orchestration_v2_legacy_imports: "thread_id, transcript_imported_at IS NOT NULL",
  projection_threads: "thread_id, title",
};

const deleted = (id) => ["UPDATE orchestration_v2_projection_threads SET deleted_at = ? WHERE thread_id = ?", [AT, id]];
const STEPS = [
  ...["thread:plain", "thread:source", "thread:chain", "thread:chain-middle", "thread:gone", "thread:asked",
    "thread:child", "thread:done", "thread:merge", "thread:busy", "thread:live"].map((purge) => ({ purge })),
  // The last forks go: what only they kept is released.
  { sql: deleted("thread:chain-leaf") },
  { purge: "thread:chain-leaf" },
  { sql: deleted("thread:gone-late") },
  { purge: "thread:gone-late" },
  { sweep: true },
];

const database = SqlitePersistence.layerMemory;
const layer = Layer.mergeAll(
  database,
  ProjectionStore.layer.pipe(Layer.provide(NodeCrypto.layerDigest), Layer.provide(database)),
  ProjectionMaintenance.layer.pipe(Layer.provide(database)),
);

const program = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const store = yield* ProjectionStore.ProjectionStoreV2;
  const maintenance = yield* ProjectionMaintenance.ProjectionMaintenanceV2;

  // Whatever else a table insists on.
  const columns = new Map();
  const complete = [];
  for (const [table, values] of rows) {
    if (!columns.has(table)) columns.set(table, yield* sql.unsafe(`PRAGMA table_info(${table})`));
    const full = { ...values };
    for (const column of columns.get(table)) {
      if (column.notnull && column.dflt_value === null && !(column.name in full) && !(column.pk && column.type === "INTEGER")) {
        full[column.name] = column.type === "INTEGER" ? 0 : "";
      }
    }
    for (const name of Object.keys(full)) {
      if (!columns.get(table).some((column) => column.name === name)) delete full[name];
    }
    const names = Object.keys(full);
    yield* sql.unsafe(
      `INSERT INTO ${table} (${names.join(", ")}) VALUES (${names.map(() => "?").join(", ")})`,
      names.map((name) => full[name]),
    );
    complete.push([table, full]);
  }

  const dump = Effect.gen(function* () {
    const state = {};
    for (const [table, select] of Object.entries(TABLES)) {
      const found = yield* sql.unsafe(`SELECT ${select} FROM ${table} ORDER BY rowid`);
      state[table] = found.map((record) => Object.values(record));
    }
    return state;
  });

  const threads = yield* sql.unsafe("SELECT thread_id FROM orchestration_v2_projection_threads ORDER BY rowid");
  const files = {};
  for (const { thread_id: id } of threads) {
    files[id] = [
      yield* store.getThreadAttachmentIds(id),
      yield* store.getThreadAttachmentIds(id, { includeShownByLiveFork: true }),
    ];
  }

  let previous = yield* dump;
  const before = previous;
  const steps = [];
  for (const step of STEPS) {
    if (step.sql) yield* sql.unsafe(...step.sql);
    else if (step.sweep) yield* maintenance.pruneEventStore();
    else yield* maintenance.purgeDeletedThread(step.purge);
    const now = yield* dump;
    const changed = Object.fromEntries(
      Object.entries(now).filter(([table, found]) => json(found) !== json(previous[table])),
    );
    steps.push({ ...step, changed });
    previous = now;
  }
  writeFileSync(out, `${JSON.stringify({ rows: complete, tables: TABLES, files, before, steps })}\n`);
}).pipe(Effect.provide(layer));

await Effect.runPromise(program);
