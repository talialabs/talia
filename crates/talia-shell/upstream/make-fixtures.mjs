// Fills a database with upstream's own event sink and projection store, then
// records what upstream reads and sends from it. Also writes down the SQL
// upstream runs, which the crate executes as it stands.
//
//   . scripts/upstream-env.sh
//   node crates/talia-shell/upstream/make-fixtures.mjs
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import {
  Contracts,
  DateTime,
  Effect,
  Layer,
  load,
  run,
  Schema,
  SqlClient,
  Statement,
  Stream,
} from "./lib.mjs";
import { at, initialEvents, liveBatches, projects } from "./scenarios.mjs";

const Fixtures = await load("testkit/PersistenceFixtures.ts");
const ProjectionStore = await load("src/orchestration-v2/ProjectionStore.ts");
const EventSink = await load("src/orchestration-v2/EventSink.ts");
const ShellStream = await load("src/orchestration-v2/ShellStream.ts");

const crate = NodePath.join(import.meta.dirname, "..");
const fixtureDirectory = NodePath.join(crate, "tests/fixtures");
const sqlDirectory = NodePath.join(crate, "src/sql");
const home = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-shell-fixtures-"));
process.env.HOME = home;

// The tables the shell reads. The count tables are left to the triggers.
const TABLES = [
  "orchestration_events",
  "orchestration_v2_projection_threads",
  "orchestration_v2_projection_runs",
  "orchestration_v2_projection_run_attempts",
  "orchestration_v2_projection_nodes",
  "orchestration_v2_projection_subagents",
  "orchestration_v2_projection_turn_items",
  "orchestration_v2_projection_runtime_requests",
  "orchestration_v2_projection_plans",
  "orchestration_v2_projection_messages",
  "orchestration_v2_projection_provider_sessions",
  "orchestration_v2_projection_provider_session_bindings",
  "orchestration_v2_projection_provider_threads",
];

// All the rows, or those a batch of events can have changed: its own rows of the
// log, and every row of the threads it wrote to.
const dump = Effect.fnUntraced(function* (batch) {
  const sql = yield* SqlClient.SqlClient;
  const tables = [];
  for (const table of TABLES) {
    const info = yield* sql.unsafe(`PRAGMA table_info(${table})`);
    const columns = info.map((column) => column.name);
    const [key, wanted] =
      table === "orchestration_events"
        ? ["sequence", batch?.sequences]
        : ["thread_id", batch?.threadIds];
    const where = wanted ? `WHERE ${key} IN (${wanted.map(() => "?").join(", ")})` : "";
    const rows = yield* sql.unsafe(
      `SELECT ${columns.join(", ")} FROM ${table} ${where} ORDER BY rowid`,
      wanted ?? [],
    );
    const values = rows.map((row) =>
      columns.map((column) =>
        // Nothing here reads an event's body.
        table === "orchestration_events" && column === "payload_json" ? "{}" : row[column],
      ),
    );
    tables.push({ table, columns, rows: values });
  }
  return tables;
});

const statements = [];
const capture = (statement) =>
  Effect.sync(() => {
    statements.push(statement.compile());
    return statement;
  });
const captured = (effect) =>
  effect.pipe(Effect.provideService(Statement.CurrentTransformer, capture));

const encodeThreads = Schema.encodeSync(Contracts.OrchestrationV2ThreadShellSnapshot);
const encodeHttp = Schema.encodeSync(Contracts.OrchestrationV2ShellHttpSnapshot);
const encodeItem = Schema.encodeSync(Contracts.OrchestrationV2ShellStreamItem);
const encodeEvent = Schema.encodeSync(Contracts.OrchestrationV2DomainEvent);
const encodeOlder = Schema.encodeSync(Contracts.OrchestrationV2OlderSettledThreadsPage);

const latestSequence = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const rows = yield* sql`
    SELECT MAX(sequence) AS sequence FROM orchestration_events
    WHERE aggregate_kind = 'project'
      OR (application_event_version = 2 AND aggregate_kind = 'thread')
  `;
  return rows[0]?.sequence ?? 0;
});

const program = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const store = yield* ProjectionStore.ProjectionStoreV2;
  const sink = yield* EventSink.EventSinkV2;

  const subscriber = (options) =>
    ShellStream.loadSubscriberShellSnapshot({
      sql,
      listShellIndex: store.listActiveShellIndex(),
      readThreads: (threadIds) =>
        store.readShellSnapshot({
          location: "active",
          ...(threadIds === undefined ? {} : { threadIds }),
        }),
      listProjects: Effect.succeed(projects),
      latestSequence: latestSequence.pipe(Effect.provideService(SqlClient.SqlClient, sql)),
      options,
    });

  const initial = initialEvents();
  // One write per event, as ids and sequences then follow the order above.
  for (const event of initial) yield* sink.write({ events: [event] });
  const tables = yield* dump();

  const all = yield* captured(store.getShellSnapshot());
  const shellStatements = statements.splice(0);
  yield* captured(store.listActiveShellIndex());
  const indexStatements = statements.splice(0);

  const http = [];
  for (const omit of [false, true]) {
    for (const compact of [false, true]) {
      const loaded = yield* subscriber({ omitIdleSubagents: omit, omitOlderSettled: omit });
      http.push({
        omit,
        compact,
        expected: encodeHttp({
          ...loaded.snapshot,
          projectIdentities: ShellStream.projectIdentitiesDigest(loaded.snapshot.projects),
          ...(compact ? { compactShell: true, idTable: true } : {}),
        }),
      });
    }
  }

  const family = [];
  for (const threadId of ["t-child", "t-fork", "t-new", "missing"]) {
    const read = yield* store.getShellSnapshot({ location: "active", familyOf: threadId });
    const encoded = encodeThreads(read);
    family.push({ threadId, expected: [...encoded.threads, ...encoded.archivedThreads] });
  }
  const archived = encodeThreads(yield* store.getShellSnapshot({ location: "archive" }));

  const ids = ["t-new", "t-running", "t-deleted", "t-archived", "missing"];
  const titles = yield* store.getThreadTitles(ids);
  const linkMetadata = yield* store.getThreadLinkMetadata(ids);

  const older = [];
  for (const input of [
    { before: { settledAt: "2026-01-02T02:00:00.000Z" }, limit: 4 },
    { before: { settledAt: "2026-01-02T02:00:00.000Z", threadId: "t-old-20" }, limit: 3 },
    { before: { settledAt: "2026-01-02T02:00:00.000Z" }, limit: 3, projectIds: ["project:two"] },
    { before: { settledAt: "2026-01-02T02:00:00.000Z" }, limit: 0 },
    { before: { settledAt: "2026-01-02T01:50:00.000Z" }, limit: 0, projectIds: ["project:one"] },
  ]) {
    const page = yield* ShellStream.loadOlderSettledThreadsPage({
      sql,
      listThreads: store.listOlderSettledThreads(input),
      readThreads: (threadIds) => store.readShellSnapshot({ location: "active", threadIds }),
      latestSequence: latestSequence.pipe(Effect.provideService(SqlClient.SqlClient, sql)),
    });
    older.push({ input, expected: encodeOlder({ ...page, compactShell: true, idTable: true }) });
  }

  // The stream: what a client that asked for each form receives.
  const first = yield* subscriber({ omitIdleSubagents: false, omitOlderSettled: false });
  const batches = [];
  const chunks = [
    [{ kind: "snapshot", snapshot: first.snapshot }, { kind: "synchronized" }],
  ];
  const subagents = new Set(first.subagentThreadIds);
  for (const events of liveBatches()) {
    const stored = yield* sink.write({ events });
    const published = stored
      .filter((entry) => ShellStream.shouldPublishShellApplicationEvent(entry, subagents))
      .map(ShellStream.toShellApplicationEvent);
    const items = [];
    for (const entry of ShellStream.coalesceShellApplicationEvents(published)) {
      const shell = yield* store.getThreadShell(entry.event.threadId);
      items.push(ShellStream.shellStreamItemFromThreadShell({ stored: entry, shell }));
    }
    chunks.push(items);
    const sequences = stored.map((entry) => entry.sequence);
    const threadIds = [...new Set(stored.map((entry) => entry.event.threadId))];
    batches.push({
      sequences,
      threadIds,
      events: stored.map((entry) => encodeEvent(entry.event)),
      tables: (yield* dump({ sequences, threadIds })).filter((table) => table.rows.length > 0),
    });
  }

  const streams = [];
  const source = chunks
    .map((chunk) => Stream.fromIterable(chunk))
    .reduce((left, right) => Stream.concat(left, right));
  for (const deltas of [false, true]) {
    for (const compact of [false, true]) {
      const items = yield* (
        deltas ? source : ShellStream.skipUnchangedThreadShells(source)
      ).pipe(
        (stream) =>
          ShellStream.applyShellStreamWireOptions(stream, {
            compactShell: compact,
            compactIds: compact,
            acceptShellDeltas: deltas,
          }),
        Stream.runCollect,
      );
      streams.push({
        deltas,
        compact,
        expected: Array.from(items, ({ acknowledgesCommand, ...item }) => encodeItem(item)),
      });
    }
  }

  return {
    shellStatements,
    indexStatements,
    fixture: {
      tables,
      projects,
      all: encodeThreads(all),
      http,
      family,
      archived,
      ids,
      titles,
      linkMetadata,
      older,
    },
    stream: { batches, streams },
  };
});

const persistence = Fixtures.makePersistenceLayers();

// The header names each parameter, in the order upstream bound them.
const sqlText = (name, [text, params]) => {
  const trimmed = text
    .split("\n")
    .map((line) => line.trimEnd())
    .join("\n")
    .trim();
  const bound = params.map((param) => `-- ? ${JSON.stringify(param).slice(0, 40)}\n`).join("");
  NodeFS.writeFileSync(
    NodePath.join(sqlDirectory, `${name}.sql`),
    `-- Upstream's statement, written by upstream/make-fixtures.mjs.\n${bound}${trimmed}\n`,
  );
};

// One line per table row and per case, so that a change reads as one.
const json = (value) => {
  const lines = (list) => `[\n${list.map((entry) => JSON.stringify(entry)).join(",\n")}\n]`;
  return `{\n${Object.entries(value)
    .map(([key, entry]) => {
      const body = Array.isArray(entry) ? lines(entry) : JSON.stringify(entry);
      return `${JSON.stringify(key)}:${body}`;
    })
    .join(",\n")}\n}\n`;
};

try {
  const result = await run(program.pipe(Effect.provide(persistence.layerAll)));
  NodeFS.mkdirSync(fixtureDirectory, { recursive: true });
  NodeFS.mkdirSync(sqlDirectory, { recursive: true });
  NodeFS.writeFileSync(NodePath.join(fixtureDirectory, "shell.json"), json(result.fixture));
  NodeFS.writeFileSync(NodePath.join(fixtureDirectory, "stream.json"), json(result.stream));
  const [threads, ...rest] = result.shellStatements;
  sqlText("threads", threads);
  const names = ["forks", "fork_runs", "item_counts", "provider_threads", "pending_items"];
  names.forEach((name, index) => sqlText(name, rest[index]));
  sqlText("index", result.indexStatements[0]);
} finally {
  NodeFS.rmSync(home, { recursive: true, force: true });
}
