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

async function start(directory) {
  const file = NodePath.join(directory, "userdata/state.sqlite");
  const stateDir = NodePath.join(directory, "userdata");
  NodeFS.mkdirSync(NodePath.join(stateDir, "secrets"), { recursive: true, mode: 0o700 });
  NodeFS.writeFileSync(NodePath.join(stateDir, "secrets/server-signing-key.bin"), SIGNING_KEY);
  NodeFS.writeFileSync(NodePath.join(stateDir, "environment-id"), `${ENVIRONMENT_ID}\n`);
  await withDatabase(file, Migrations.runMigrations({}));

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
      const payload = events[0].indexOf("payload_json");
      for (const row of events.slice(1)) row[payload] = "{}";
    }
    return result;
  });

/** One recorded world: its events, then the requests `ask` makes. */
async function world(name, events, ask) {
  if (!name.includes(only)) return;
  const directory = NodeFS.realpathSync(
    NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-http-")),
  );
  let running;
  try {
    running = await start(directory);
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
      let number = bodies.indexOf(body);
      if (number < 0) number = bodies.push(body) - 1;
      return { ...one, response: { ...response, body: number } };
    });
    NodeFS.mkdirSync(out, { recursive: true });
    NodeFS.writeFileSync(
      NodePath.join(out, `${name}.json`),
      `${JSON.stringify({ now, signingKey: SIGNING_KEY, environmentId: ENVIRONMENT_ID, rows, bodies, requests: written })}\n`,
    );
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
// The same without its deferred-work flags, which talia does not build.
const WEB_DEFERRED = `${WEB}&deferWork=1&deferTurns=1`;

/** Both snapshot routes, in the forms a client asks for. */
async function snapshots(get, label, threadId) {
  await get(`${label} full`, route(threadId));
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
    }
  });
}
process.exit(0);
