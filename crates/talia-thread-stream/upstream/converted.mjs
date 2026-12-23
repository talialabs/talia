// Threads that T3 Code's first generation kept, for make-http-fixtures.mjs and
// make-fixtures.mjs: made-up rows of the old tables, which upstream's own
// `LegacyV1ThreadImporter` converts, and what happens in the threads later.
// Beside them a thread imported from an agent's own session, the other way to
// `historyOrigin: "v1_import"`.
import { Effect, Layer, SqliteClient, upstreamModule } from "../../talia-store/upstream/lib.mjs";

const EventSink = await upstreamModule("src/orchestration-v2/EventSink.ts");
const EventStore = await upstreamModule("src/orchestration-v2/EventStore.ts");
const ProjectionStore = await upstreamModule("src/orchestration-v2/ProjectionStore.ts");
const Importer = await upstreamModule("src/orchestration-v2/legacy/LegacyV1ThreadImporter.ts");
const NodeCrypto = await upstreamModule("node_modules/@effect/platform-node/dist/NodeCrypto.js");
const SqlClient = await upstreamModule("node_modules/effect/dist/sql/SqlClient.js");
const { importedMessageEvents } = await upstreamModule("src/orchestration-v2/importedHistory.ts");

const quote = (value) =>
  value === null
    ? "NULL"
    : typeof value === "number"
      ? String(value)
      : `'${String(value).replaceAll("'", "''")}'`;
const insert = (table, row) =>
  `INSERT INTO ${table} (${Object.keys(row).join(", ")})
    VALUES (${Object.values(row).map(quote).join(", ")});`;

const time = (second) => new Date(Date.UTC(2025, 5, 1) + second * 1000).toISOString();

/** The turns of the old thread: what the agent wrote in each. The old format has
 * a message for each piece of an answer, and nothing of the work between them.
 * Rows without a run are one turn to a page, which ends after 1,000 of them. */
export const OLD_TURNS = [3, 170, 1, 0, 320, 2, 155, 1, 365, 160, 4, 370];

/** Old rows of one thread, whose last message was cut off. */
export function oldRows(threadId, turns = OLD_TURNS) {
  const statements = [
    insert("projection_projects", {
      project_id: "project:old",
      title: "Old project",
      workspace_root: "/nowhere/old-project",
      scripts_json: "[]",
      created_at: time(0),
      updated_at: time(0),
    }),
    insert("projection_threads", {
      thread_id: threadId,
      project_id: "project:old",
      title: "Old thread",
      model_selection_json: '{"instanceId":"codex","model":"gpt-5.4"}',
      runtime_mode: "full-access",
      interaction_mode: "default",
      created_at: time(0),
      updated_at: time(9_000),
    }),
  ];
  let count = 0;
  const message = (role, text, second) => {
    count += 1;
    statements.push(
      insert("projection_thread_messages", {
        message_id: `old:${String(count).padStart(4, "0")}`,
        thread_id: threadId,
        role,
        text,
        is_streaming: 0,
        created_at: time(second),
        updated_at: time(second + 1),
      }),
    );
  };
  for (const [index, answers] of turns.entries()) {
    message("user", `Old question ${index + 1}`, count);
    // Some are of the same second: their ids order them.
    for (let step = 1; step <= answers; step += 1) {
      message("assistant", `Old answer ${index + 1}.${step}, **looked** at file-${step}`, count - (step % 3));
    }
  }
  statements.push(
    `UPDATE projection_thread_messages SET is_streaming = 1 WHERE message_id = 'old:${String(count).padStart(4, "0")}';`,
  );
  return { sql: statements.join("\n"), count };
}

/** Runs both steps of upstream's importer on a database, as its server does. */
export function convert(filename, sql) {
  const database = SqliteClient.layer({ filename });
  const events = EventStore.layer.pipe(Layer.provideMerge(database));
  const projections = ProjectionStore.layer.pipe(
    Layer.provide(NodeCrypto.layer),
    Layer.provideMerge(database),
  );
  const stores = Layer.mergeAll(database, events, projections);
  const sink = EventSink.layer.pipe(Layer.provide(stores), Layer.provide(NodeCrypto.layer));
  const importer = Importer.layer.pipe(
    Layer.provide(Layer.mergeAll(stores, sink)),
    Layer.provide(NodeCrypto.layer),
  );
  return Effect.runPromise(
    Effect.gen(function* () {
      const client = yield* SqlClient.SqlClient;
      for (const statement of sql.split(";\n")) yield* client.unsafe(statement);
      const service = yield* Importer.LegacyV1ThreadImporter;
      yield* service.reconcileShells;
      yield* service.importPendingTranscripts;
    }).pipe(Effect.provide(Layer.mergeAll(importer, database, NodeCrypto.layer))),
  );
}

/** Gives new rows the places a real run gives them
 * (`TurnItemPositionStore.ts`): a million for each run. */
function placed(thread) {
  const next = new Map();
  for (const { type, payload } of thread.events) {
    if (type !== "turn-item.updated" || payload.runId === null) continue;
    const run = Number(payload.runId.split(":").at(-1));
    const place = next.get(run) ?? 0;
    next.set(run, place + 1);
    payload.ordinal = run * 1_000_000 + place;
  }
}

/** The world `converted`. */
export function converted({ builder, fork, report }) {
  // Turns after the import: a long one, a short one, a long one.
  const goOn = (thread) => {
    const runs = [];
    for (const [turn, steps] of [160, 4, 170].entries()) {
      runs.push(thread.run(`New question ${turn + 1}`));
      thread.work(steps);
      if (turn === 2) thread.say("Halfway");
      thread.think();
      thread.say(report);
    }
    placed(thread);
    return runs;
  };

  const old = builder("old");
  // The conversion makes the thread.
  old.events.shift();
  const [first] = goOn(old);
  const { sql } = oldRows(old.threadId);

  // One question to an agent in a terminal, long work, and another question.
  const session = builder("session");
  const [created] = session.events;
  created.payload.historyOrigin = "v1_import";
  const history = [
    ["user", "Session question 1"],
    ...Array.from({ length: 180 }, (_, step) =>
      step % 6 === 5 ? ["assistant", `Session note ${step}`] : ["reasoning", `Session thought ${step}`],
    ),
    ["assistant", "Session answer 1"],
    ["user", "Session question 2"],
    ...Array.from({ length: 170 }, (_, step) => ["reasoning", `More thought ${step}`]),
    ["assistant", "Session answer 2"],
  ];
  const imported = history.flatMap(([role, text], index) =>
    importedMessageEvents({
      prefix: "import:session",
      threadId: session.threadId,
      index,
      message: { role, text, createdAt: time(index) },
    }).map((event) => JSON.parse(JSON.stringify(event))),
  );
  goOn(session);
  session.events.splice(1, 0, ...imported);

  const child = fork(old, first, "old-fork", 1);
  placed(child);

  const threads = [old, session, child];
  return {
    threads,
    events: threads.flatMap((one) => one.events),
    convert: (filename) => convert(filename, sql),
  };
}
