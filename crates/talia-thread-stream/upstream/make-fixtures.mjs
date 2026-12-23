// Writes tests/fixtures/*.json: databases filled by upstream's own event sink,
// and what upstream's `subscribeThread` sends for them.
//
//   . scripts/upstream-env.sh
//   node crates/talia-thread-stream/upstream/make-fixtures.mjs [recordings-dir] [only]
//
// The input events of the recorded threads are taken from upstream's recorded
// provider sessions (`verifier/expected` of the first attempt); the other
// threads are built here to reach the window's bounds.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";
import * as NodeZlib from "node:zlib";

import {
  Effect,
  Layer,
  Migrations,
  upstreamModule,
  withDatabase,
} from "../../talia-store/upstream/lib.mjs";
import { folded } from "./folded.mjs";
import { decodeEvent, encodeEvent, scenarios } from "./scenarios.mjs";

const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const out = NodePath.join(here, "../tests/fixtures");
const recordings =
  process.argv[2] ?? NodePath.join(NodeOS.homedir(), "talia-restart/first-attempt/verifier/expected");

const only = process.argv[3] ?? "";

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

const encodeItem = Schema.encodeSync(Schema.toCodecJson(contracts.OrchestrationV2ThreadStreamItem));

const { recorded, builder, at, manyTurns, longTurn, bulky } = scenarios(recordings);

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

// As the web app subscribes, and with each flag by itself.
const work = { acceptDeferredWork: true };
const turns = { ...work, acceptDeferredTurns: true };

/** The ways to ask for folds. */
const folding = (last) => ({
  "bounded work": { ...bounded, ...work },
  "bounded turns": { ...bounded, ...turns },
  "web work": { ...web, ...work },
  "web turns": { ...web, ...turns },
  "turns without work": { ...web, acceptDeferredTurns: true },
  "whole with turns": { ...turns },
  "resume with turns": { ...web, ...turns, afterSequence: Math.max(last - 20, 0) },
});

async function fixture(name, events, { full = true, live, folds = false, convert } = {}) {
  if (!name.includes(only)) return;
  const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-stream-"));
  const file = NodePath.join(directory, "state.sqlite");
  try {
    await withDatabase(file, Migrations.runMigrations({}));
    await convert?.(file);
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
          const variants = folds
            ? folding(last)
            : {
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
          const input = { threadId: live.threadId, ...web, ...(folds ? turns : {}) };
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
    const text = `${JSON.stringify(result)}\n`;
    if (folds) {
      const packed = NodeZlib.gzipSync(text, { level: 9 });
      NodeFS.writeFileSync(NodePath.join(out, `${name}.json.gz`), packed);
    } else {
      NodeFS.writeFileSync(NodePath.join(out, `${name}.json`), text);
    }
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
for (const name of ["mixed", "attempts", "helpers", "live", "family", "changing", "kinds", "converted"]) {
  const { threads: made, events, later, undone, convert } = folded[name];
  // A new turn after folded ones, and their undo, while a client listens.
  const live = undone && { threadId: made[0].threadId, batches: [later.slice(-20), undone] };
  const before = undone ? [...events, ...later.slice(0, -20)] : events;
  await fixture(`folded_${name}`, before, { folds: true, live, convert });
}
process.exit(0);
