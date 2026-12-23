// Writes tests/http/*.json: databases filled by upstream's own event sink, and
// what upstream's own thread routes (`v2/http.ts`) answer for them, behind a
// real HTTP server with its sign-in, its CORS and its compression.
//
//   . scripts/upstream-env.sh
//   node crates/talia-thread-stream/upstream/make-http-fixtures.mjs [only]
//
// Each file holds the rows, the signing key the sessions were signed with, the
// bodies and every request with its answer (its body by number). tests/it/http.rs sends the same requests to
// talia over the same rows. Trace ids are replaced by "<trace>".
import * as NodeFS from "node:fs";
import * as NodeHttp from "node:http";
import { createRequire } from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";
import * as NodeZlib from "node:zlib";

import {
  Effect,
  Layer,
  Migrations,
  server,
  SqliteClient,
  upstreamModule,
  withDatabase,
} from "../../talia-store/upstream/lib.mjs";
import { folded } from "./folded.mjs";
import { decodeEvent, scenarios } from "./scenarios.mjs";

const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const out = NodePath.join(here, "../tests/http");
const only = process.argv[2] ?? "";

const requireFromServer = createRequire(NodePath.join(server, "package.json"));
const importPackage = (name) =>
  import(NodeURL.pathToFileURL(requireFromServer.resolve(name)).href);

const DateTime = await importPackage("effect/DateTime");
const Logger = await importPackage("effect/Logger");
const ManagedRuntime = await importPackage("effect/ManagedRuntime");
const Etag = await importPackage("effect/http/Etag");
const HttpPlatform = await importPackage("effect/http/HttpPlatform");
const HttpRouter = await importPackage("effect/http/HttpRouter");
const HttpApi = await importPackage("effect/http-api/HttpApi");
const HttpApiBuilder = await importPackage("effect/http-api/HttpApiBuilder");
const SqlClient = await importPackage("effect/sql/SqlClient");
const NodeCrypto = await importPackage("@effect/platform-node/NodeCrypto");
const NodeHttpServer = await importPackage("@effect/platform-node/NodeHttpServer");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");

const contracts = await upstreamModule("node_modules/@t3tools/contracts/src/index.ts");
const EventSink = await upstreamModule("src/orchestration-v2/EventSink.ts");
const EventStore = await upstreamModule("src/orchestration-v2/EventStore.ts");
const ProjectionStore = await upstreamModule("src/orchestration-v2/ProjectionStore.ts");
const Threads = await upstreamModule("src/orchestration-v2/ThreadManagementService.ts");
const ProjectStore = await upstreamModule("src/orchestration-v2/ProjectStore.ts");
const ProjectEnrichment = await upstreamModule("src/project/ProjectEnrichmentService.ts");
const LogStore = await upstreamModule("src/persistence/OrchestrationEventStore.ts");
const OrchestrationHttp = await upstreamModule("src/orchestration-v2/http.ts");
const ServerHttp = await upstreamModule("src/http.ts");
const ServerConfig = await upstreamModule("src/config.ts");
const ServerEnvironment = await upstreamModule("src/environment/ServerEnvironment.ts");
const EnvironmentAuth = await upstreamModule("src/auth/EnvironmentAuth.ts");
const ServerSecretStore = await upstreamModule("src/auth/ServerSecretStore.ts");
const AuthHttp = await upstreamModule("src/auth/http.ts");
const ManagedPolicy = await upstreamModule("src/policy/ManagedPolicy.ts");
const Paging = await upstreamModule("src/orchestration-v2/threadHistoryPaging.ts");
const Transcript = await upstreamModule("node_modules/@t3tools/shared/src/threadTranscript.ts");

// A key for these recordings only.
const SIGNING_KEY = "talia-thread-stream recordings";
const ENVIRONMENT_ID = "7a11a000-0000-4000-8000-000000000002";

const recordings = NodePath.join(here, "../../../verifier/expected");
const { recorded, builder, words, at, manyTurns, bulky } = scenarios(recordings);

// ---- threads ----------------------------------------------------------------

/** Turns of plain talk, which no deferred-work mode changes. */
function chat() {
  const thread = builder("chat");
  for (let turn = 1; turn <= 14; turn += 1) {
    thread.run(`Chat ${turn} ${words("c", 8)}`);
    thread.answer(`Reply ${turn} ${words("r", 20)}`);
  }
  return thread;
}

/** One turn long enough that its prompt falls out of the window. */
function deepTurn() {
  const thread = builder("deep-turn");
  thread.run("Warm up");
  thread.answer("Ready.");
  thread.run("Do the very long job", "running");
  for (let step = 1; step <= 130; step += 1) {
    thread.command(`step ${step}`, "ok");
  }
  return thread;
}

/** A thread that was deleted, its rows still there. */
function deleted() {
  const thread = builder("deleted");
  thread.run("Before the deletion");
  thread.answer("Done.");
  const created = thread.events[0];
  thread.events.push({
    type: "thread.deleted",
    providerInstanceId: "codex",
    id: "event:syn:deleted:gone",
    threadId: thread.threadId,
    occurredAt: at(900),
    payload: { ...created.payload, deletedAt: at(900), updatedAt: at(900) },
  });
  return thread;
}

// ---- upstream ---------------------------------------------------------------

const stores = EventSink.layer.pipe(
  Layer.provideMerge(EventStore.layer),
  Layer.provideMerge(ProjectionStore.layer),
  Layer.provideMerge(LogStore.layer),
);

/** What the routes use of the thread service, over the real projection store. */
const threadService = Layer.effect(
  Threads.ThreadManagementService,
  Effect.gen(function* () {
    const projections = yield* ProjectionStore.ProjectionStoreV2;
    const wrap = (threadId) =>
      Effect.mapError((cause) => ({ _tag: "OrchestratorProjectionError", threadId, cause }));
    return {
      getThreadSnapshot: (threadId) => projections.getThreadSnapshot(threadId).pipe(wrap(threadId)),
      // `ThreadManagementService.getThreadTranscript`, without V1 transcripts and
      // live command output.
      getThreadTranscript: (threadId) =>
        Effect.gen(function* () {
          const limit = contracts.PROVIDER_SEND_TURN_MAX_FILE_BYTES;
          const tooLarge = new Threads.ThreadTranscriptTooLargeError({ threadId });
          if ((yield* projections.getTranscriptByteFloor(threadId, limit).pipe(wrap(threadId))) > limit) {
            return yield* tooLarge;
          }
          const { projection } = yield* projections.getThreadSnapshot(threadId).pipe(wrap(threadId));
          const transcript = {
            threadId: projection.thread.id,
            title: projection.thread.title,
            updatedAt: projection.updatedAt,
            items: projection.visibleTurnItems,
          };
          const environment = yield* ServerEnvironment.ServerEnvironmentIdentity;
          let size = Buffer.byteLength(
            Transcript.threadTranscriptHeader(yield* environment.getEnvironmentId, transcript),
          );
          for (const row of transcript.items) size += Paging.projectedRowEncodedBytes(row) + 1;
          if (size > limit) return yield* tooLarge;
          return transcript;
        }),
      getThreadSnapshotWindow: (threadId, options) =>
        projections.getThreadSnapshotWindow(threadId, options).pipe(wrap(threadId)),
      // `ThreadManagementService.getThreadHistoryPage`, without V1 transcripts.
      getThreadHistoryPage: (threadId, cursor, through, conversation, mode, throughStart) =>
        Effect.gen(function* () {
          const first =
            throughStart && mode !== "work"
              ? (yield* projections.getTimelinePage(threadId, {
                  limit: 1,
                  view: conversation ? "messages" : "activity",
                })).items[0]?.sourceItemId
              : undefined;
          return yield* projections.getThreadHistoryPage(
            threadId,
            cursor,
            first ?? through,
            conversation,
            mode,
          );
        }).pipe(wrap(threadId)),
    };
  }),
);

const unused = Layer.mergeAll(
  Layer.succeed(ProjectStore.ProjectStoreV2, { listShells: () => Effect.succeed([]) }),
  Layer.succeed(ProjectEnrichment.ProjectEnrichmentService, {
    getAvailable: () => Effect.die("no projects here"),
  }),
);

const OrchestrationApi = HttpApi.make("environment").add(
  contracts.EnvironmentHttpApi.groups.orchestration,
);

async function start(directory, convert) {
  const file = NodePath.join(directory, "userdata/state.sqlite");
  const stateDir = NodePath.join(directory, "userdata");
  NodeFS.mkdirSync(NodePath.join(stateDir, "secrets"), { recursive: true, mode: 0o700 });
  NodeFS.writeFileSync(NodePath.join(stateDir, "secrets/server-signing-key.bin"), SIGNING_KEY);
  NodeFS.writeFileSync(NodePath.join(stateDir, "environment-id"), `${ENVIRONMENT_ID}\n`);
  await withDatabase(file, Migrations.runMigrations({}));
  await convert?.(file);

  const layerConfig = Layer.effect(
    ServerConfig.ServerConfig,
    Effect.map(ServerConfig.ServerConfig, (value) => ({
      ...value,
      mode: "web",
      port: 3773,
      host: undefined,
      devUrl: undefined,
    })),
  ).pipe(Layer.provide(ServerConfig.layerTest(directory, directory)));
  const layerAuth = EnvironmentAuth.layer.pipe(
    Layer.provide(ManagedPolicy.layerTest()),
    Layer.provide(ServerSecretStore.layer),
    Layer.provideMerge(ServerEnvironment.layerIdentity),
    Layer.provideMerge(layerConfig),
  );
  const layerRoutes = HttpApiBuilder.layer(OrchestrationApi).pipe(
    Layer.provide(OrchestrationHttp.layer),
    Layer.provide(AuthHttp.layerAuthenticatedAuth),
    Layer.provide(ServerHttp.layerBrowserApiCors),
    Layer.provide(ServerHttp.layerHttpCompression),
  );
  const nodeServer = NodeHttp.createServer();
  const layerAll = HttpRouter.serve(layerRoutes, {
    disableLogger: true,
    disableListenLog: true,
    // `server.ts`: ids of handed-off MCP threads are longer than the default.
    routerConfig: { maxParamLength: 512 },
  }).pipe(
    Layer.provideMerge(NodeHttpServer.layer(() => nodeServer, { port: 0, host: "127.0.0.1" })),
    Layer.provideMerge(threadService),
    Layer.provideMerge(unused),
    Layer.provideMerge(stores),
    Layer.provideMerge(layerAuth),
    Layer.provideMerge(SqliteClient.layer({ filename: file })),
    Layer.provideMerge(
      HttpPlatform.layer.pipe(
        Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
        Layer.provideMerge(Etag.layerWeak),
      ),
    ),
    Layer.provideMerge(
      Logger.layer(
        process.env.RECORD_LOGS ? [Logger.make((entry) => console.error(entry.message))] : [],
      ),
    ),
  );
  const runtime = ManagedRuntime.make(layerAll);
  await runtime.runPromise(Effect.void);
  return { runtime, nodeServer };
}

const KEPT_HEADERS = [
  "content-type",
  "content-encoding",
  "cache-control",
  "etag",
  "vary",
  "access-control-allow-origin",
  "access-control-expose-headers",
];

const decompress = {
  gzip: NodeZlib.gunzipSync,
  br: NodeZlib.brotliDecompressSync,
  zstd: NodeZlib.zstdDecompressSync,
  deflate: NodeZlib.inflateSync,
};

const send = (port, request) =>
  new Promise((resolve, reject) => {
    const outgoing = NodeHttp.request(
      {
        host: "127.0.0.1",
        port,
        method: request.method ?? "GET",
        path: request.path,
        headers: { host: "127.0.0.1:3773", ...request.headers },
        agent: false,
      },
      (response) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("end", () => {
          const headers = Object.fromEntries(
            KEPT_HEADERS.filter((name) => response.headers[name] !== undefined).map((name) => [
              name,
              response.headers[name],
            ]),
          );
          const encoding = response.headers["content-encoding"];
          let body = Buffer.concat(chunks);
          if (encoding !== undefined) body = decompress[encoding](body);
          resolve({
            status: response.statusCode,
            headers,
            // How the body was framed: with a length, or in chunks.
            framing: response.headers["content-length"] !== undefined ? "length" : "chunked",
            body: body
              .toString("utf8")
              .replace(/"traceId":"([0-9a-f]{32}|unavailable)"/, '"traceId":"<trace>"'),
          });
        });
      },
    );
    outgoing.on("error", reject);
    outgoing.end();
  });

const dump = (sql) =>
  Effect.gen(function* () {
    const tables = yield* sql`SELECT name FROM sqlite_schema WHERE type = 'table'
      AND (name IN ('orchestration_events', 'auth_sessions')
        OR name GLOB 'orchestration_v2_projection_*') ORDER BY name`;
    const result = {};
    for (const { name } of tables) {
      const columns = yield* sql.unsafe(`PRAGMA table_xinfo(${name})`);
      const stored = columns.filter((column) => column.hidden === 0).map((column) => column.name);
      const rows = yield* sql.unsafe(`SELECT ${stored.join(", ")} FROM ${name}`);
      if (rows.length > 0) {
        result[name] = [stored, ...rows.map((row) => stored.map((column) => row[column]))];
      }
    }
    // The routes read only each thread's newest sequence.
    const events = result.orchestration_events;
    if (events !== undefined) {
      const [columns, ...all] = events;
      const [payload, stream, sequence] = ["payload_json", "stream_id", "sequence"].map((name) =>
        columns.indexOf(name),
      );
      const newest = new Map();
      for (const row of all) {
        row[payload] = "{}";
        const held = newest.get(row[stream]);
        if (held === undefined || held[sequence] < row[sequence]) newest.set(row[stream], row);
      }
      result.orchestration_events = [columns, ...newest.values()];
    }
    return result;
  });

// The bodies of the byte budget are runs of this letter, written as their
// length so that the recordings stay small.
// Not a regular expression: V8's overflows its stack on tens of megabytes.
const LONG_RUN = "Z".repeat(100);
function condense(text) {
  let written = "";
  let from = 0;
  for (let at = text.indexOf(LONG_RUN); at !== -1; at = text.indexOf(LONG_RUN, from)) {
    let end = at + LONG_RUN.length;
    while (text.charCodeAt(end) === 90) end += 1;
    written += `${text.slice(from, at)}~Z${end - at}~`;
    from = end;
  }
  return written + text.slice(from);
}
const condenseRows = (rows) =>
  Object.fromEntries(
    Object.entries(rows).map(([name, table]) => [
      name,
      table.map((row) => row.map((value) => (typeof value === "string" ? condense(value) : value))),
    ]),
  );

/** One recorded world: what `convert` makes, its events, then the requests `ask` makes. */
async function world(name, events, ask, convert) {
  if (!name.includes(only)) return;
  const directory = NodeFS.realpathSync(
    NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-http-")),
  );
  let running;
  try {
    running = await start(directory, convert);
    const { runtime, nodeServer } = running;
    const sessions = await runtime.runPromise(
      Effect.gen(function* () {
        const sink = yield* EventSink.EventSinkV2;
        yield* sink.write({ events: events.map((event) => decodeEvent(event)) });
        const auth = yield* EnvironmentAuth.EnvironmentAuth;
        const read = yield* auth.issueSession({ scopes: ["orchestration:read"] });
        const none = yield* auth.issueSession({ scopes: ["terminal:operate"] });
        return { read: read.token, none: none.token };
      }),
    );
    const now = await runtime.runPromise(Effect.map(DateTime.now, DateTime.toEpochMillis));
    const rows = await runtime.runPromise(Effect.flatMap(SqlClient.SqlClient, dump));
    const requests = [];
    const get = async (label, path, options = {}) => {
      const headers = {
        "x-t3-orchestration-protocol": "2",
        authorization: `Bearer ${sessions.read}`,
        ...options.headers,
      };
      if (options.session === null) delete headers.authorization;
      else if (options.session !== undefined) {
        headers.authorization = `Bearer ${sessions[options.session] ?? options.session}`;
      }
      for (const [key, value] of Object.entries(headers)) {
        if (value === null) delete headers[key];
      }
      const request = { path, headers, ...(options.method ? { method: options.method } : {}) };
      const response = await send(nodeServer.address().port, request);
      requests.push({ name: label, request, response });
      return response;
    };
    await ask(get);
    // Many requests get the same body: each is written once, by number.
    const bodies = [];
    const written = requests.map(({ response: { body, ...response }, ...one }) => {
      const kept = condense(body);
      let number = bodies.indexOf(kept);
      if (number < 0) number = bodies.push(kept) - 1;
      return { ...one, response: { ...response, body: number } };
    });
    NodeFS.mkdirSync(out, { recursive: true });
    const text = `${JSON.stringify({ now, signingKey: SIGNING_KEY, environmentId: ENVIRONMENT_ID, rows: condenseRows(rows), bodies, requests: written })}\n`;
    // Folds need long runs, which repeat themselves: packed they are small.
    if (name.startsWith("folded")) {
      const packed = NodeZlib.gzipSync(text, { level: 9 });
      NodeFS.writeFileSync(NodePath.join(out, `${name}.json.gz`), packed);
    } else {
      NodeFS.writeFileSync(NodePath.join(out, `${name}.json`), text);
    }
    const statuses = requests.map((one) => one.response.status);
    const count = (status) => statuses.filter((other) => other === status).length;
    console.log(
      name,
      `${requests.length} requests:`,
      [...new Set(statuses)].map((status) => `${status}×${count(status)}`).join(" "),
    );
  } finally {
    await running?.runtime.dispose();
    running?.nodeServer.close();
    NodeFS.rmSync(directory, { recursive: true, force: true });
  }
}

// ---- requests ---------------------------------------------------------------

const route = (threadId, rest = "") =>
  `/api/orchestration/threads/${encodeURIComponent(threadId)}${rest}`;

// What the web app asks the bounded route for (`boundedThreadSnapshotHttp.ts`).
const WEB =
  "compactTurnItems=1&dedupeBodies=1&compactIds=1&compactItemBodies=1&pruneOffWindowMessages=1";
// The same with its deferred-work flags.
const WEB_DEFERRED = `${WEB}&deferWork=1&deferTurns=1`;

/** Both snapshot routes, in the forms a client asks for. */
async function snapshots(get, label, threadId) {
  await get(`${label} full`, route(threadId));
  await get(`${label} transcript`, route(threadId, "/transcript"));
  await get(`${label} bounded`, route(threadId, "/bounded"));
  await get(`${label} web`, route(threadId, `/bounded?${WEB}`));
  await get(`${label} web gap`, route(threadId, `/bounded?${WEB}&historyGap=1`));
}

const synthetic = [manyTurns(), deepTurn(), bulky(), chat(), deleted()];
const [many, deep, big, talk, gone] = synthetic.map((thread) => thread.threadId);

await world(
  "synthetic",
  synthetic.flatMap((thread) => thread.events),
  async (get) => {
    for (const [label, threadId] of [
      ["many-turns", many],
      ["deep-turn", deep],
      ["bulky", big],
      ["chat", talk],
    ]) {
      await snapshots(get, label, threadId);
    }
    await get("chat web deferred", route(talk, `/bounded?${WEB_DEFERRED}`));
    await get("chat web deferred gap", route(talk, `/bounded?${WEB_DEFERRED}&historyGap=1`));
    for (const one of ["compactTurnItems", "dedupeBodies", "compactIds", "compactItemBodies", "pruneOffWindowMessages", "historyGap"]) {
      await get(`bulky only ${one}`, route(big, `/bounded?${one}=1`));
      await get(`deep only ${one}`, route(deep, `/bounded?${one}=1`));
    }
    await get("flags that are not 1", route(big, "/bounded?compactIds=true&dedupeBodies=0"));
    await get("unknown query keys", route(talk, "/bounded?nothing=here"));
    await get("a repeated key", route(talk, "/bounded?compactIds=1&compactIds=1"));
    await get("a repeated unknown key", route(talk, "/bounded?nothing=1&nothing=2"));
    await get("spaces around the id", route(`  ${talk} `, "/bounded"));

    // Compression: each algorithm, a body below the threshold, a refusal.
    for (const encoding of ["gzip", "br", "zstd", "deflate", "gzip, deflate, br, zstd", "identity", "compress"]) {
      await get(`encoded ${encoding} bounded`, route(talk, "/bounded"), {
        headers: { "accept-encoding": encoding },
      });
    }
    await get("encoded full", route(talk), { headers: { "accept-encoding": "gzip" } });

    // The ETag.
    const first = await get("etag first", route(many, `/bounded?${WEB}`));
    const etag = first.headers.etag;
    for (const [label, value] of [
      ["same", etag],
      ["strong", etag.replace(/^W\//, "")],
      ["list", `"other", ${etag}`],
      ["any", "*"],
      ["other", '"tbs-00000000000000000000000000000000"'],
      ["garbage", "not an etag"],
      ["spaced", `nonsense, \t${etag} ,x`],
      ["after a quoted comma", `"b,c",${etag}`],
      ["followed by text", `${etag} x`],
      ["preceded by text", `x ${etag}`],
      ["any among others", '*, "b"'],
      ["any spaced", " * "],
      ["lower-case weak", etag.replace(/^W\//, "w/")],
      ["upper-case tag", etag.toUpperCase()],
      ["unquoted", etag.replace(/^W\/|"/g, "")],
      ["inside an open quote", `"b,${etag}`],
    ]) {
      await get(`etag ${label}`, route(many, `/bounded?${WEB}`), {
        headers: { "if-none-match": value },
      });
    }
    await get("etag same, encoded", route(many, `/bounded?${WEB}`), {
      headers: { "if-none-match": etag, "accept-encoding": "gzip" },
    });
    await get("etag other encoded", route(many, `/bounded?${WEB}`), {
      headers: { "accept-encoding": "br" },
    });

    // Refusals.
    for (const [label, rest] of [
      ["full", ""],
      ["bounded", "/bounded"],
      ["transcript", "/transcript"],
    ]) {
      await get(`unknown thread ${label}`, route("thread:nowhere", rest));
      await get(`deleted thread ${label}`, route(gone, rest));
      await get(`no session ${label}`, route(talk, rest), { session: null });
      await get(`bad session ${label}`, route(talk, rest), { session: "not.a.token" });
      await get(`no scope ${label}`, route(talk, rest), { session: "none" });
      await get(`no protocol ${label}`, route(talk, rest), {
        headers: { "x-t3-orchestration-protocol": null },
      });
      await get(`old protocol ${label}`, route(talk, rest), {
        headers: { "x-t3-orchestration-protocol": "1" },
      });
    }
    await get("no session, no protocol", route(talk), {
      session: null,
      headers: { "x-t3-orchestration-protocol": null },
    });
    await get("no protocol, no scope", route(talk), {
      session: "none",
      headers: { "x-t3-orchestration-protocol": null },
    });
    await get("no scope, unknown thread", route("thread:nowhere"), { session: "none" });
    await get("an encoded refusal", route(talk, "/bounded"), {
      session: null,
      headers: { "accept-encoding": "gzip" },
    });
    await get("an empty id", "/api/orchestration/threads/%20/bounded");
    await get("the longest id the router takes", route("t".repeat(512), "/bounded"));

    // The history route's own refusals.
    await get("history no cursor", route(talk, "/history"));
    await get("history empty cursor", route(talk, "/history?cursor="));
    await get("history blank cursor", route(talk, "/history?cursor=%20"));
    await get("history bad cursor", route(talk, "/history?cursor=bm90IGpzb24"));
    await get("history bad cursor, unknown thread", route("thread:nowhere", "/history?cursor=x"));
    await get("history bad view", route(talk, "/history?cursor=bm90IGpzb24&view=nothing"));
    await get("history bad start", route(talk, "/history?cursor=bm90IGpzb24&throughStart=0"));
    await get("history repeated cursor", route(talk, "/history?cursor=x&cursor=x"));
    await get("history blank target", route(talk, "/history?cursor=x&throughEntryId=%20"));
    await get("history no session", route(talk, "/history?cursor=x"), { session: null });
    await get("history no scope", route(talk, "/history?cursor=x"), { session: "none" });
  },
);

// ---- transcripts too large to attach ----------------------------------------

const MiB = 1024 * 1024;

/** Tool output alone past the limit, which is found before the rows are read. */
function printed() {
  const thread = builder("printed");
  thread.run("Print a lot");
  thread.command("yes", "Z".repeat(51 * MiB));
  return thread;
}

/** The limit passed by text no estimate of tool output sees. */
function spoken() {
  const thread = builder("spoken");
  thread.run("Say a lot");
  thread.answer("Z".repeat(50 * MiB));
  return thread;
}

/** Just under it: tool output that the estimate lets through. */
function almost() {
  const thread = builder("almost");
  thread.run("Print nearly too much");
  thread.command("yes", "Z".repeat(49 * MiB));
  return thread;
}

const large = [printed(), spoken(), almost()];
await world(
  "transcript",
  large.flatMap((thread) => thread.events),
  async (get) => {
    for (const thread of large) {
      await get(thread.threadId, route(thread.threadId, "/transcript"));
    }
  },
);

// ---- history pages ----------------------------------------------------------

/** Asks for a page and then for those before it, as a client scrolling up. */
async function pages(get, label, threadId, cursor, flags = "", limit = 8) {
  for (let page = 1; cursor && page <= limit; page += 1) {
    const rest = `/history?cursor=${cursor}${flags}`;
    const response = await get(`${label} page ${page}`, route(threadId, rest));
    cursor = response.status === 200 ? JSON.parse(response.body).nextCursor : null;
  }
}

/** The thread as the whole route sends it, for cursors into it. */
async function visible(get, threadId) {
  const response = await get("rows", route(threadId));
  if (response.status !== 200) return { rows: [], sequence: 0 };
  const body = JSON.parse(response.body);
  return { rows: body.projection.visibleTurnItems, sequence: body.snapshotSequence };
}

/** A cursor before the given row, with what the caller changes. */
const before = (sequence, row, changes = {}) =>
  Paging.encodeThreadHistoryCursor({
    snapshotSequence: sequence,
    sourceThreadId: row.sourceThreadId,
    sourceItemId: row.sourceItemId,
    position: row.position,
    ordinal: row.visibility === "local" ? row.item.ordinal : undefined,
    ...changes,
  });

/** Takes the turns of a thread away from the person. */
function byAgent(thread, keep = 0) {
  let turn = 0;
  for (const event of thread.events) {
    const user =
      (event.type === "turn-item.updated" && event.payload.type === "user_message") ||
      (event.type === "message.updated" && event.payload.role === "user");
    if (!user) continue;
    if (event.type === "message.updated") turn += 1;
    if (turn > keep) event.payload.createdBy = "agent";
  }
  return thread;
}

const stop = (thread, type) => thread.item(type, { message: "Stop" });

/** More turns than one older page holds, with work, thought and two stops. */
function paged() {
  const thread = builder("paged");
  for (let turn = 1; turn <= 68; turn += 1) {
    thread.run(`Question ${turn}`);
    if (turn % 5 === 0) thread.item("reasoning", { text: words("think", 40), streaming: false });
    if (turn % 20 === 3) stop(thread, "run_interrupt_request");
    thread.command(`ls ${turn}`, words("file", 12));
    if (turn % 20 === 3) stop(thread, "run_interrupt_result");
    thread.answer(`Answer ${turn}`);
  }
  return thread;
}

/** No person's turn: pages go by rows, and one splits a stop from its result. */
function agentic() {
  const thread = builder("agentic");
  for (let turn = 1; turn <= 4; turn += 1) {
    thread.run(`Task ${turn}`);
    thread.answer(`Done ${turn}`);
  }
  thread.run("A long task");
  stop(thread, "run_interrupt_request");
  for (let step = 1; step <= 220; step += 1) thread.command(`step ${step}`, "ok");
  stop(thread, "run_interrupt_result");
  thread.run("Carry on");
  for (let step = 1; step <= 100; step += 1) thread.command(`more ${step}`, "ok");
  thread.answer("Stopped.");
  return byAgent(thread);
}

/** One person's turn, then more turns of agents than a page may count. */
function handedOn() {
  const thread = builder("handed-on");
  for (let turn = 1; turn <= 360; turn += 1) {
    thread.run(`Turn ${turn}`);
    thread.answer(`Done ${turn}`);
  }
  return byAgent(thread, 1);
}

/** Answers that fill a page by their size. */
function wide() {
  const thread = builder("wide");
  for (let turn = 1; turn <= 16; turn += 1) {
    thread.run(`Write ${turn}`);
    thread.answer(`${turn} ${"Z".repeat(300000 + turn)}`);
  }
  return thread;
}

/** A person steering one long turn that another of theirs came before. */
function steered() {
  const thread = builder("steered");
  thread.run("The first question");
  thread.answer("The first answer");
  thread.run("Do a lot");
  for (let step = 1; step <= 1150; step += 1) {
    thread.command(`step ${step}`, "ok");
    if (step === 400) {
      thread.item("user_message", {
        createdBy: "user",
        creationSource: "web",
        messageId: "message:steered:steer",
        inputIntent: "steer",
        text: "Also this",
        attachments: [],
      });
    }
  }
  return thread;
}

const FLAGS = "&dedupeBodies=1&compactIds=1&compactItemBodies=1";
const WEB_HISTORY = `${FLAGS}&deferWork=1&deferTurns=1`;

const long = [paged(), agentic(), handedOn(), wide(), steered(), chat(), deleted()];
const [pagedId, agenticId, handedId, wideId, steeredId, chatId, goneId] = long.map(
  (thread) => thread.threadId,
);

await world(
  "history",
  long.flatMap((thread) => thread.events),
  async (get) => {
    const start = async (threadId) => {
      const response = await get("bounded", route(threadId, `/bounded?${WEB}`));
      return JSON.parse(response.body).historyCursor;
    };
    const first = await start(pagedId);
    await pages(get, "paged", pagedId, first);
    await pages(get, "paged compact", pagedId, first, FLAGS);
    await pages(get, "paged messages", pagedId, first, "&view=conversation");
    await pages(get, "paged activity", pagedId, first, "&view=activity", 1);
    for (const flag of ["dedupeBodies", "compactIds", "compactItemBodies"]) {
      await pages(get, `paged only ${flag}`, pagedId, first, `&${flag}=1`, 1);
    }
    await pages(get, "paged spaced", pagedId, `%20${first}%20`, "", 1);
    await pages(get, "agentic", agenticId, await start(agenticId));
    await pages(get, "agentic messages", agenticId, await start(agenticId), "&view=conversation");
    await pages(get, "handed on", handedId, await start(handedId), FLAGS);
    await pages(get, "wide", wideId, await start(wideId));
    await pages(get, "wide compact", wideId, await start(wideId), FLAGS);
    await pages(get, "steered", steeredId, await start(steeredId), "", 12);
    await pages(get, "chat", chatId, await start(chatId), WEB_HISTORY);

    // Jumps: to a message, to a row, to the start and to what is not there.
    const paged = await visible(get, pagedId);
    const at = (id) => paged.rows.find((row) => row.sourceItemId === id);
    const user = paged.rows.filter((row) => row.item.type === "user_message");
    const command = paged.rows.find((row) => row.item.type === "command_execution");
    for (const [label, rest] of [
      ["to a message", `&throughEntryId=${encodeURIComponent(user[2].item.messageId)}`],
      ["to a row", `&throughEntryId=${encodeURIComponent(command.sourceItemId)}`],
      ["to nowhere", "&throughEntryId=item%3Anowhere"],
      ["to a later message", `&throughEntryId=${encodeURIComponent(user.at(-1).item.messageId)}`],
      ["to the start", "&throughStart=1"],
      ["to the first message", "&throughStart=1&view=conversation"],
      ["messages to a message", `&view=conversation&throughEntryId=${encodeURIComponent(user[1].item.messageId)}`],
    ]) {
      await pages(get, `paged ${label}`, pagedId, first, rest, 2);
    }

    // Cursors a client would not be given.
    const middle = paged.rows[150];
    const made = (changes) => before(paged.sequence, middle, changes);
    for (const [label, cursor] of [
      ["inclusive", made({ inclusive: true })],
      ["of a row gone", made({ sourceItemId: "item:gone" })],
      ["of a row gone, inclusive", made({ sourceItemId: "item:gone", inclusive: true })],
      ["of a row gone, no ordinal", made({ sourceItemId: "item:gone", ordinal: undefined })],
      ["of a row gone, inclusive, no ordinal", made({ sourceItemId: "item:gone", ordinal: undefined, inclusive: true, position: middle.item.ordinal })],
      ["of another thread", made({ sourceThreadId: chatId, sourceItemId: "item:gone" })],
      ["past the end", made({ sourceItemId: "item:gone", ordinal: 10 ** 9 })],
      ["before the start", before(paged.sequence, paged.rows[0])],
      ["at the end", before(paged.sequence, paged.rows.at(-1), { inclusive: true })],
    ]) {
      await pages(get, `paged ${label}`, pagedId, cursor, "", 1);
    }
    await get("an encoded page", route(pagedId, `/history?cursor=${first}`), {
      headers: { "accept-encoding": "gzip" },
    });
    await get("a page of an unknown thread", route("thread:nowhere", `/history?cursor=${first}`));
    await get("a page of a deleted thread", route(goneId, `/history?cursor=${first}`));
    await get("a page without a session", route(pagedId, `/history?cursor=${first}`), {
      session: null,
    });
  },
);

// ---- detached pages ----------------------------------------------------------

/** Many short turns: a jump far back ends its page where a turn starts. */
function marathon() {
  const thread = builder("marathon");
  for (let turn = 1; turn <= 420; turn += 1) {
    thread.run(`Lap ${turn}`);
    thread.command(`lap ${turn}`, "ok");
    thread.answer(`Done ${turn}`);
  }
  return thread;
}

/** One turn so long that the page around a jump ends inside it. No work in
 * it: with `detach` upstream folds that away unasked, which talia does not do.
 * With `large`, a page that long is too heavy to reach back to the target. */
function grind(name, large) {
  const thread = builder(name);
  thread.run("Begin");
  thread.answer("Begun.");
  thread.run("Say a great deal");
  for (let step = 1; step <= 1400; step += 1) {
    const heavy = large && step > 100 && step <= 104;
    thread.answer(heavy ? `${step} ${"Z".repeat(300000 + step)}` : `step ${step}`);
  }
  return thread;
}

const far = [marathon(), grind("grind"), grind("heavy", true)];
await world(
  "detached",
  far.flatMap((thread) => thread.events),
  async (get) => {
    for (const { threadId } of far) {
      const name = threadId.split(":").at(-1);
      const response = await get(`${name} bounded`, route(threadId, `/bounded?${WEB}`));
      const cursor = JSON.parse(response.body).historyCursor;
      const jump = async (label, rest) => {
        const path = `/history?cursor=${cursor}&detach=1${rest}`;
        const answer = await get(`${name} ${label}`, route(threadId, path));
        return JSON.parse(answer.body).nextCursor;
      };
      const first = `&throughEntryId=message:${name}:run-1`;
      const before = await jump("start", "&throughStart=1");
      await jump("first message", first);
      await jump("first message, compact", `${first}${FLAGS}`);
      await jump("first message, conversation", `${first}&view=conversation`);
      await jump("second turn", `&throughEntryId=message:${name}:run-2`);
      // The pages that leave no gap, for one thread: they are long.
      if (name === "marathon") {
        await jump("a row", `&throughEntryId=item:${name}:700`);
        await jump("a near entry", `&throughEntryId=item:${name}:1200`);
        await jump("no such entry", "&throughEntryId=nothing");
        await jump("no target", "");
      }
      // What comes before the page around the jump, if anything does.
      await pages(get, `${name} before the start`, threadId, before, "", 2);
    }
  },
);

// ---- folded work ------------------------------------------------------------

const WORK = "deferWork=1";
const TURNS = "deferWork=1&deferTurns=1";

/** Opens the folds among `rows`, each to its first row. */
async function open(get, label, threadId, rows, flags = "") {
  for (const { sourceItemId, item } of rows) {
    if (item.deferredWork === undefined) continue;
    const through = `&view=work&throughEntryId=${encodeURIComponent(sourceItemId)}`;
    const name = `${label} opens ${sourceItemId}`;
    await pages(get, name, threadId, item.deferredWork.cursor, `${through}${flags}`);
  }
}

/** Everything a client asks of a thread that it lets the server fold: returns
 * the rows it got. */
async function unfold(get, label, threadId) {
  const full = await visible(get, threadId);
  const held = [];
  for (const [mode, name] of [
    [WORK, `${label} work`],
    [TURNS, `${label} turns`],
  ]) {
    const plain = await get(`${name} bounded`, route(threadId, `/bounded?${mode}`));
    await get(`${name} web gap`, route(threadId, `/bounded?${WEB}&historyGap=1&${mode}`));
    const window = JSON.parse(plain.body);
    const rows = [...window.projection.visibleTurnItems];
    const flags = `&${mode}`;
    let cursor = window.historyCursor;
    for (let page = 1; cursor && page <= 12; page += 1) {
      const rest = `/history?cursor=${cursor}${flags}`;
      const answer = await get(`${name} page ${page}`, route(threadId, rest));
      if (page === 1) await get(`${name} web page`, route(threadId, `${rest}${FLAGS}`));
      const body = JSON.parse(answer.body);
      rows.push(...body.items);
      cursor = body.nextCursor;
    }
    await open(get, name, threadId, rows);
    held.push(...rows.filter((row) => row.item.deferredWork !== undefined));
    // From the end, where nothing is folded yet, and from inside the work.
    if (full.rows.length === 0) continue;
    for (const [where, place] of [
      ["the end", full.rows.length - 1],
      ["the middle", full.rows.length >> 1],
      ["the third quarter", (full.rows.length * 3) >> 2],
    ]) {
      const from = before(full.sequence, full.rows[place]);
      await pages(get, `${name} from ${where}`, threadId, from, flags, 2);
    }
  }
  const [first] = held;
  if (first !== undefined) await open(get, `${label} compact`, threadId, [first], FLAGS);
  return held;
}

/** Jumps through folded work, and to a row inside of it. */
async function jumps(get, label, threadId) {
  const { rows, sequence } = await visible(get, threadId);
  const from = before(sequence, rows.at(-1), { inclusive: true });
  const user = rows.filter((row) => row.item.type === "user_message");
  const work = rows.filter((row) => row.item.type === "command_execution");
  const reply = rows.filter((row) => row.item.type === "assistant_message");
  for (const [where, rest] of [
    ["to a message", `&throughEntryId=${encodeURIComponent(user[1].item.messageId)}`],
    ["to work", `&throughEntryId=${encodeURIComponent(work[work.length >> 2].sourceItemId)}`],
    ["to a reply", `&throughEntryId=${encodeURIComponent(reply[1].item.messageId)}`],
    ["to the start", "&throughStart=1"],
    ["messages to the start", "&throughStart=1&view=conversation"],
  ]) {
    for (const [mode, name] of [
      [WORK, "work"],
      [TURNS, "turns"],
    ]) {
      for (const detach of ["", "&detach=1"]) {
        const flags = `&${mode}${detach}${rest}`;
        await pages(get, `${label} ${name}${detach} ${where}`, threadId, from, flags, 2);
      }
    }
  }
  await pages(get, `${label} messages`, threadId, from, `&${TURNS}&view=conversation`, 2);
}

for (const [name, { threads, events, later, undone, convert }] of Object.entries(folded)) {
  const held = new Map();
  const ask = async (get) => {
    for (const { threadId } of threads) {
      const label = threadId.split(":").at(-1);
      const old = held.get(threadId);
      // What a client folded before the thread changed.
      if (old !== undefined) await open(get, `${label} before`, threadId, old);
      held.set(threadId, [...(old ?? []), ...(await unfold(get, label, threadId))]);
    }
    if (["mixed", "live", "many"].includes(name)) await jumps(get, name, threads[0].threadId);
    if (name === "kinds") {
      const { threadId } = threads[1];
      await jumps(get, "imported", threadId);
      const { rows, sequence } = await visible(get, threadId);
      const from = before(sequence, rows.at(-1), { inclusive: true });
      const flags = "&throughStart=1&view=conversation";
      await pages(get, "imported messages to the start, whole", threadId, from, flags, 2);
      // From between the plan and the first message: the plan is the first entry.
      const last = rows.findLast((row) => row.item.runId === null);
      const above = before(sequence, last, { inclusive: true });
      await pages(get, "imported messages to the plan", threadId, above, flags, 2);
    }
    if (name === "converted") {
      for (const { threadId } of threads.slice(0, 2)) {
        const label = threadId.split(":").at(-1);
        await jumps(get, label, threadId);
        const { rows, sequence } = await visible(get, threadId);
        const from = before(sequence, rows.at(-1), { inclusive: true });
        for (const flags of ["", "&view=conversation"]) {
          const start = `&throughStart=1${flags}`;
          await pages(get, `${label} whole${flags} to the start`, threadId, from, start, 2);
          await pages(get, `${label} whole${flags}`, threadId, from, flags);
        }
      }
    }
    if (name !== "mixed") return;
    const [{ threadId }] = threads;
    const [fold] = held.get(threadId);
    const cursor = fold.item.deferredWork.cursor;
    const work = async (what, rest) =>
      get(`${name} ${what}`, route(threadId, `/history?view=work${rest}`));
    await work("opens nothing named", `&cursor=${cursor}`);
    await work("opens what is not there", `&cursor=${cursor}&throughEntryId=item%3Agone`);
    await work("opens a later row", `&cursor=${cursor}&throughEntryId=item%3Amixed%3A900`);
    await work("opens another row", `&cursor=${cursor}&throughEntryId=item%3Amixed%3A9`);
    await work("opens from the start", `&cursor=${cursor}&throughStart=1`);
    const lost = Paging.encodeThreadHistoryCursor({
      ...{ snapshotSequence: 0, sourceThreadId: threadId, sourceItemId: "item:gone" },
      ...{ position: fold.item.deferredWork.lastOrdinal, inclusive: true },
    });
    await work("opens to a row gone", `&cursor=${lost}&throughEntryId=${fold.sourceItemId}`);
    await get(
      `${name} opens in a thread gone`,
      route("thread:nowhere", `/history?view=work&cursor=${cursor}&throughEntryId=x`),
    );
    await get(`${name} turns alone`, route(threadId, "/bounded?deferTurns=1"));
  };
  await world(`folded-${name}`, events, ask, convert);
  if (later !== undefined) await world(`folded-${name}-later`, [...events, ...later], ask);
  if (undone !== undefined) {
    await world(`folded-${name}-undone`, [...events, ...later, ...undone], ask);
  }
}

// Recorded conversations of the pinned upstream.
for (const name of [
  "claudeAgent/multi_turn",
  "claudeAgent/subagent",
  "claudeAgent/tool_call_read_only",
  "claudeAgent/thread_rollback",
  "claudeAgent/message_steering",
  "codex/proposed_plan",
  "codex/subagent_v2_nested",
  "kiro/kiro_fork_from_turn",
]) {
  const events = recorded(name);
  const threadIds = [...new Set(events.map((event) => event.threadId))];
  await world(name.replace("/", "-"), events, async (get) => {
    for (const [index, threadId] of threadIds.entries()) {
      await snapshots(get, `thread ${index}`, threadId);
      const { rows, sequence } = await visible(get, threadId);
      if (rows.length === 0) continue;
      const last = before(sequence, rows.at(-1), { inclusive: true });
      const half = before(sequence, rows[rows.length >> 1]);
      await pages(get, `thread ${index} history`, threadId, last);
      await pages(get, `thread ${index} history compact`, threadId, last, FLAGS);
      await pages(get, `thread ${index} history messages`, threadId, last, "&view=conversation");
      await pages(get, `thread ${index} history half`, threadId, half);
    }
  });
}
process.exit(0);
