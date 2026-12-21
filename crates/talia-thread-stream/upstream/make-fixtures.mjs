// Writes tests/fixtures/*.json: databases filled by upstream's own event sink,
// and what upstream's `subscribeThread` sends for them.
//
//   . scripts/upstream-env.sh
//   node crates/talia-thread-stream/upstream/make-fixtures.mjs [recordings-dir]
//
// The input events of the recorded threads are taken from upstream's recorded
// provider sessions (`verifier/expected` of the first attempt); the other
// threads are built here to reach the window's bounds.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

import {
  Effect,
  Layer,
  Migrations,
  upstreamModule,
  withDatabase,
} from "../../talia-store/upstream/lib.mjs";

const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const out = NodePath.join(here, "../tests/fixtures");
const recordings =
  process.argv[2] ?? NodePath.join(NodeOS.homedir(), "talia-restart/first-attempt/verifier/expected");

const Schema = await upstreamModule("node_modules/effect/dist/Schema.js");
const Stream = await upstreamModule("node_modules/effect/dist/Stream.js");
const Fiber = await upstreamModule("node_modules/effect/dist/Fiber.js");
const contracts = await upstreamModule("node_modules/@t3tools/contracts/src/index.ts");
const NodeCrypto = await upstreamModule("node_modules/@effect/platform-node/dist/NodeCrypto.js");
const EventSink = await upstreamModule("src/orchestration-v2/EventSink.ts");
const EventStore = await upstreamModule("src/orchestration-v2/EventStore.ts");
const ProjectionStore = await upstreamModule("src/orchestration-v2/ProjectionStore.ts");
const LogStore = await upstreamModule("src/persistence/OrchestrationEventStore.ts");
const Threads = await upstreamModule("src/orchestration-v2/ThreadManagementService.ts");
const ws = await upstreamModule("src/ws.ts");

const decodeEvent = Schema.decodeUnknownSync(Schema.toCodecJson(contracts.OrchestrationV2DomainEvent));
const encodeEvent = Schema.encodeSync(Schema.toCodecJson(contracts.OrchestrationV2DomainEvent));
const encodeItem = Schema.encodeSync(Schema.toCodecJson(contracts.OrchestrationV2ThreadStreamItem));

// ---- input events ----------------------------------------------------------

function recorded(name) {
  const file = JSON.parse(NodeFS.readFileSync(NodePath.join(recordings, `${name}.json`), "utf8"));
  const events = [];
  let skipped = 0;
  for (const stored of file.result.storedEvents) {
    try {
      decodeEvent(stored.event);
      events.push(stored.event);
    } catch {
      skipped += 1;
    }
  }
  if (skipped > 0) console.log(`${name}: ${skipped} events no longer decode`);
  return events;
}

const template = recorded("codex/todo_list");
const pick = (type, test = () => true) =>
  structuredClone(template.find((event) => event.type === type && test(event.payload)));
const templates = {
  thread: pick("thread.created"),
  run: pick("run.created"),
  message: pick("message.updated", (p) => p.role === "user"),
  userItem: pick("turn-item.updated", (p) => p.type === "user_message"),
  assistantItem: pick("turn-item.updated", (p) => p.type === "assistant_message"),
  command: pick("turn-item.updated", (p) => p.type === "command_execution"),
};

const at = (seconds) => new Date(Date.UTC(2026, 0, 1) + seconds * 1000).toISOString();

/** Builds the events of one synthetic thread. */
function builder(name) {
  const threadId = `thread:syn:${name}`;
  const events = [];
  let clock = 0;
  let next = 0;
  const push = (event) => {
    next += 1;
    events.push({ ...event, id: `event:syn:${name}:${next}`, threadId, occurredAt: at(clock) });
  };
  const envelope = (type, payload, runId) => {
    push({
      type,
      driver: "codex",
      providerInstanceId: "codex",
      ...(runId === undefined ? {} : { runId }),
      payload,
    });
  };
  const thread = structuredClone(templates.thread.payload);
  Object.assign(thread, { id: threadId, title: name, createdAt: at(0), updatedAt: at(0) });
  thread.lineage = { ...thread.lineage, rootThreadId: threadId };
  push({ type: "thread.created", providerInstanceId: "codex", payload: thread });

  let run;
  let ordinal = 0;
  const base = () => ({
    threadId,
    runId: run.id,
    nodeId: `node:syn:${name}:${run.ordinal}`,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    status: "completed",
    title: null,
    startedAt: at(clock),
    completedAt: at(clock),
    updatedAt: at(clock),
  });
  const api = {
    threadId,
    events,
    envelope,
    at: () => at(clock),
    base,
    item(type, fields) {
      clock += 1;
      ordinal += 1;
      const item = { id: `item:${name}:${ordinal}`, ...base(), ordinal, type, ...fields };
      envelope("turn-item.updated", item, run.id);
      return item;
    },
    message(role, text, extra = {}) {
      clock += 1;
      const message = structuredClone(templates.message.payload);
      Object.assign(message, {
        id: `message:${name}:${next}`,
        threadId,
        runId: run.id,
        nodeId: `node:syn:${name}:${run.ordinal}`,
        role,
        text,
        streaming: false,
        createdAt: at(clock),
        updatedAt: at(clock),
        ...extra,
      });
      envelope("message.updated", message, run.id);
      return message;
    },
    run(text, status = "completed") {
      clock += 60;
      const number = (run?.ordinal ?? 0) + 1;
      const userMessageId = `message:${name}:run-${number}`;
      run = structuredClone(templates.run.payload);
      Object.assign(run, {
        id: `run:${name}:${number}`,
        threadId,
        ordinal: number,
        status,
        userMessageId,
        rootNodeId: `node:syn:${name}:${number}`,
        activeAttemptId: null,
        requestedAt: at(clock),
        startedAt: at(clock),
        completedAt: status === "completed" ? at(clock + 30) : null,
      });
      envelope("run.created", run, run.id);
      api.message("user", text, { id: userMessageId });
      const userItem = structuredClone(templates.userItem.payload);
      api.item("user_message", {
        createdBy: userItem.createdBy,
        creationSource: userItem.creationSource,
        messageId: userMessageId,
        inputIntent: "turn_start",
        text,
        attachments: [],
      });
      return run;
    },
    answer(text) {
      const message = api.message("assistant", text);
      api.item("assistant_message", { messageId: message.id, text, streaming: false });
    },
    command(input, output, extra = {}) {
      const fields = { input, output, exitCode: 0, ...extra };
      if (fields.exitCode === undefined) delete fields.exitCode;
      api.item("command_execution", fields);
    },
  };
  return api;
}

const words = (seed, count) =>
  Array.from({ length: count }, (_, index) => `${seed}-${index % 17}`).join(" ");

function manyTurns() {
  const thread = builder("many-turns");
  for (let turn = 1; turn <= 24; turn += 1) {
    thread.run(`Question ${turn} ${words("q", 12)}`);
    thread.item("reasoning", {
      text: `**Plan ${turn}**\n${words("think", 60)}`,
      streaming: false,
    });
    thread.command(`ls dir-${turn}`, words("file", 40));
    thread.command(`grep x-${turn}`, "No such file or directory", { exitCode: 2 });
    thread.answer(`Answer ${turn} ${words("a", 30)}`);
  }
  return thread;
}

function longTurn() {
  const thread = builder("long-turn");
  thread.run("First question");
  thread.answer("First answer");
  thread.run("Do the long job", "running");
  for (let step = 1; step <= 520; step += 1) thread.command(`step ${step}`, "ok");
  return thread;
}

function bulky() {
  const thread = builder("bulky");
  thread.run("Use the tools");
  thread.item("dynamic_tool", {
    toolName: "mcp__t3-code__t3_thread_read",
    input: { threadId: "thread:other", note: "x".repeat(20000) },
    output: [
      {
        type: "text",
        text: JSON.stringify({
          thread: { threadId: "thread:other", title: " Other ", link: "t3://other" },
          threadId: "thread:other",
        }),
      },
    ],
  });
  thread.item("dynamic_tool", {
    toolName: "html_render",
    input: { html: "<p>hi</p>" },
    output: {
      structuredContent: {
        htmlRender: { attachmentId: "att-1", title: " Chart ", height: 5000.4, heights: [[800, 300.5], [400, 500]] },
        sentMessage: "hello",
        linkedCount: 2,
        state: "open",
        guides: [{ outcome: "started" }],
        checks: [{ rerun: true }],
      },
    },
  });
  thread.item("dynamic_tool", { toolName: "noisy", input: "  first line\nsecond " + "y".repeat(17000), output: "" });
  thread.item("file_change", {
    fileName: "a.txt",
    diffStr: "+a\n".repeat(20000),
    oldStr: "old",
    newStr: "new",
    status: "failed",
  });
  thread.command("cat big", "z".repeat(50000), { exitCode: undefined });
  thread.command("run", "Process exited with code 3\r\n", { exitCode: undefined });
  const prompt = `Look into it. ${words("prompt", 100)}`;
  const result = `See [the report](https://example.com/${"p".repeat(300)}) and ${words("res", 80)}`;
  thread.item("subagent", {
    subagentId: "node:syn:bulky:child",
    origin: "provider_native",
    driver: "codex",
    providerInstanceId: "codex",
    childThreadId: null,
    prompt,
    result,
    title: null,
  });
  thread.item("reasoning", { text: "r".repeat(1000), streaming: false });
  thread.item("checkpoint", {
    checkpointId: "checkpoint:bulky:1",
    scopeId: "checkpoint-scope:bulky:1",
    files: Array.from({ length: 260 }, (_, index) => ({
      path: `f/${index}`,
      kind: "modified",
      additions: 1,
      deletions: 2,
    })),
  });
  thread.item("proposed_plan", {
    planId: "plan:bulky:1",
    markdown: "# Plan\n\n- one",
    streaming: false,
  });
  thread.answer("Done.");
  return thread;
}

// ---- upstream --------------------------------------------------------------

const stores = EventSink.layer.pipe(
  Layer.provideMerge(EventStore.layer),
  Layer.provideMerge(ProjectionStore.layer),
  Layer.provideMerge(LogStore.layer),
  Layer.provide(NodeCrypto.layer),
);

const threads = Layer.effect(
  Threads.ThreadManagementService,
  Effect.gen(function* () {
    const sink = yield* EventSink.EventSinkV2;
    const projections = yield* ProjectionStore.ProjectionStoreV2;
    return {
      ensureLegacyTranscript: () => Effect.void,
      streamStoredEventsFrom: (input) => sink.stream({ ...input, bounded: true }),
      getThreadSnapshot: projections.getThreadSnapshot,
      getThreadSnapshotWindow: projections.getThreadSnapshotWindow,
      getThreadShell: projections.getThreadShell,
    };
  }),
);

const app = threads.pipe(Layer.provideMerge(stores));

/** The chunks one subscription sends while `meanwhile` runs. */
const subscribe = (input, meanwhile) =>
  Effect.gen(function* () {
    const stream = yield* ws.subscribeOrchestrationV2Thread(input);
    const chunks = [];
    const fiber = yield* Effect.forkChild(
      Stream.runForEachArray(stream, (chunk) =>
        Effect.sync(() => chunks.push(chunk.map((item) => JSON.stringify(encodeItem(item))))),
      ),
    );
    yield* Effect.sleep("300 millis");
    if (meanwhile !== undefined) {
      yield* meanwhile;
      yield* Effect.sleep("500 millis");
    }
    yield* Fiber.interrupt(fiber);
    return chunks.flat();
  });

/**
 * Only a replay reads event payloads, and only the newest ones: the others are
 * emptied to keep the fixtures small.
 */
function slim(table) {
  const [columns, ...rows] = table;
  const column = (name) => columns.indexOf(name);
  const newest = new Map();
  for (const row of rows) newest.set(row[column("stream_id")], row[column("sequence")]);
  for (const row of rows) {
    const old = row[column("sequence")] <= newest.get(row[column("stream_id")]) - 40;
    if (old && row[column("event_type")] !== "subagent.updated") row[column("payload_json")] = "{}";
  }
}

const dump = (sql) =>
  Effect.gen(function* () {
    const tables = yield* sql`SELECT name FROM sqlite_schema WHERE type = 'table'
      AND (name = 'orchestration_events' OR name GLOB 'orchestration_v2_projection_*') ORDER BY name`;
    const result = {};
    for (const { name } of tables) {
      const columns = yield* sql.unsafe(`PRAGMA table_xinfo(${name})`);
      const stored = columns.filter((column) => column.hidden === 0).map((column) => column.name);
      const rows = yield* sql.unsafe(`SELECT ${stored.join(", ")} FROM ${name}`);
      if (rows.length > 0) result[name] = rows.map((row) => stored.map((column) => row[column]));
      if (rows.length > 0) result[name].unshift(stored);
    }
    if (result.orchestration_events !== undefined) slim(result.orchestration_events);
    return result;
  });

const SqlClient = await upstreamModule("node_modules/effect/dist/sql/SqlClient.js");

const web = {
  acceptBoundedSnapshot: true,
  acceptCompactTurnItems: true,
  acceptCompactIds: true,
  acceptPrunedOffWindowMessages: true,
  acceptHistoryGap: true,
  acceptDedupedBodies: true,
  acceptCompactItemBodies: true,
  acceptTextDeltas: true,
  requestCompletionMarker: true,
};
const bounded = { acceptBoundedSnapshot: true, requestCompletionMarker: true };

async function fixture(name, events, { full = true, live } = {}) {
  const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-stream-"));
  const file = NodePath.join(directory, "state.sqlite");
  try {
    await withDatabase(file, Migrations.runMigrations({}));
    const result = await withDatabase(
      file,
      Effect.gen(function* () {
        const sink = yield* EventSink.EventSinkV2;
        const sql = yield* SqlClient.SqlClient;
        const write = (batch) => sink.write({ events: batch.map((event) => decodeEvent(event)) });
        yield* write(events);
        const rows = yield* dump(sql);
        const threadIds = [...new Set(events.map((event) => event.threadId))];
        const cases = [];
        for (const threadId of threadIds) {
          const [{ last }] = yield* sql`SELECT MAX(sequence) AS last FROM orchestration_events
            WHERE stream_id = ${threadId}`;
          const variants = {
            ...(full ? { full: {} } : { bounded }),
            web,
            resume: { ...web, afterSequence: Math.max(last - 20, 0) },
            idle: { ...web, afterSequence: last },
          };
          for (const [variant, flags] of Object.entries(variants)) {
            const input = { threadId, ...flags };
            const items = yield* subscribe(input);
            cases.push({ name: variant, input, items });
          }
        }
        // Live events come last: they change the database for every later case.
        if (live !== undefined) {
          const input = { threadId: live.threadId, ...web };
          const written = [];
          const batches = [];
          const items = yield* subscribe(
            input,
            Effect.forEach(live.batches, (batch) =>
              write(batch).pipe(
                Effect.tap((stored) =>
                  Effect.sync(() => {
                    batches.push(stored[0].sequence);
                    for (const one of stored) {
                      written.push({
                        sequence: one.sequence,
                        commandId: one.commandId,
                        event: encodeEvent(one.event),
                      });
                    }
                  }),
                ),
                Effect.andThen(Effect.sleep("120 millis")),
              ),
            ),
          );
          cases.push({ name: "live", input, items, live: written, batches });
        }
        return { rows, cases };
      }).pipe(Effect.provide(app)),
    );
    NodeFS.mkdirSync(out, { recursive: true });
    NodeFS.writeFileSync(NodePath.join(out, `${name}.json`), `${JSON.stringify(result)}\n`);
    console.log(name, result.cases.map((entry) => `${entry.name}:${entry.items.length}`).join(" "));
  } finally {
    NodeFS.rmSync(directory, { recursive: true, force: true });
  }
}

for (const name of [
  "claudeAgent/claude_auto_mode_unavailable",
  "claudeAgent/claude_compact_after_peer_turn",
  "acpRegistry/stop_background_work_after_failed_turn",
  "acpRegistry/acp_titled_multiselect",
  "codex/web_search",
  "codex/todo_list",
  "codex/thread_rollback",
  "codex/subagent_v2",
  "codex/queued_turn",
  "codex/message_steering",
  "kiro/kiro_fork_from_turn",
]) {
  await fixture(name.split("/")[1], recorded(name));
}

{
  const thread = manyTurns();
  await fixture("syn_many_turns", thread.events, { full: false });
}
{
  const thread = longTurn();
  const before = thread.events.length;
  // A streamed answer, a settled tool and a subagent's repeated body, live.
  const message = thread.message("assistant", "Work", { id: "message:live", streaming: true });
  const item = thread.item("assistant_message", {
    messageId: message.id,
    text: "Work",
    streaming: true,
    status: "running",
  });
  const batches = [thread.events.slice(before)];
  for (const [index, text] of ["Working", "Working on", "Working on it."].entries()) {
    const start = thread.events.length;
    const done = index === 2;
    thread.envelope("message.updated", { ...message, text, streaming: !done, updatedAt: at(9000 + index) }, message.runId);
    thread.envelope(
      "turn-item.updated",
      { ...item, text, streaming: !done, status: done ? "completed" : "running", updatedAt: at(9000 + index) },
      message.runId,
    );
    batches.push(thread.events.slice(start));
  }
  const start = thread.events.length;
  thread.command("live", "x".repeat(100));
  thread.item("reasoning", { text: "r".repeat(1000), streaming: false });
  batches.push(thread.events.slice(start));
  await fixture("syn_long_turn", thread.events.slice(0, before), {
    full: false,
    live: { threadId: thread.threadId, batches },
  });
}
{
  const thread = bulky();
  await fixture("syn_bulky", thread.events);
}
process.exit(0);
