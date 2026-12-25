// Runs upstream's own auth routes behind a real HTTP server, with a fixed
// signing key, clock and random source, sends them the requests of cases.mjs
// and writes every request with its answer to expected/<case>.json. The tests
// in tests/it send the same requests to talia-auth, with the same key, clock
// and random values, and compare. Started by record.sh.
//
// Nothing is written inside the upstream checkout: its modules are imported by
// absolute path, and packages resolve from apps/server's node_modules.

import * as NodeCryptoBuiltin from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeHttp from "node:http";
import { createRequire } from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { cases } from "./cases.mjs";
import { recordScopes } from "./scopes.mjs";
import { recordFunctions } from "./functions.mjs";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const expected = NodePath.join(here, "expected");
const upstream = process.env.TALIA_UPSTREAM;
const server = NodePath.join(upstream, "apps/server");
const importFile = (relative) => import(pathToFileURL(NodePath.join(upstream, relative)).href);
const requireFromServer = createRequire(NodePath.join(server, "package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const Clock = await importPackage("effect/Clock");
const Context = await importPackage("effect/Context");
const DateTime = await importPackage("effect/DateTime");
const Duration = await importPackage("effect/Duration");
const Effect = await importPackage("effect/Effect");
const Fiber = await importPackage("effect/Fiber");
const Layer = await importPackage("effect/Layer");
const Logger = await importPackage("effect/Logger");
const ManagedRuntime = await importPackage("effect/ManagedRuntime");
const Schema = await importPackage("effect/Schema");
const Stream = await importPackage("effect/Stream");
const SecureRandom = await importPackage("effect/crypto/SecureRandom");
const Etag = await importPackage("effect/http/Etag");
const HttpPlatform = await importPackage("effect/http/HttpPlatform");
const HttpRouter = await importPackage("effect/http/HttpRouter");
const HttpServer = await importPackage("effect/http/HttpServer");
const HttpServerRequest = await importPackage("effect/http/HttpServerRequest");
const HttpServerRespondable = await importPackage("effect/http/HttpServerRespondable");
const HttpServerResponse = await importPackage("effect/http/HttpServerResponse");
const HttpApi = await importPackage("effect/http-api/HttpApi");
const HttpApiBuilder = await importPackage("effect/http-api/HttpApiBuilder");
const SqlClient = await importPackage("effect/sql/SqlClient");
const NodeCrypto = await importPackage("@effect/platform-node/NodeCrypto");
const NodeHttpServer = await importPackage("@effect/platform-node/NodeHttpServer");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");

const contracts = await importFile("packages/contracts/src/index.ts");
const ServerConfig = await importFile("apps/server/src/config.ts");
const ServerEnvironment = await importFile("apps/server/src/environment/ServerEnvironment.ts");
const Sqlite = await importFile("apps/server/src/persistence/Sqlite.ts");
const EnvironmentAuth = await importFile("apps/server/src/auth/EnvironmentAuth.ts");
const PairingGrantStore = await importFile("apps/server/src/auth/PairingGrantStore.ts");
const SessionStore = await importFile("apps/server/src/auth/SessionStore.ts");
const ServerSecretStore = await importFile("apps/server/src/auth/ServerSecretStore.ts");
const AuthHttp = await importFile("apps/server/src/auth/http.ts");
const ManagedPolicy = await importFile("apps/server/src/policy/ManagedPolicy.ts");
const ws = await importFile("apps/server/src/ws.ts");

// A key for these recordings only.
const SIGNING_KEY = Buffer.from("talia-auth recordings, not a key");
const ENVIRONMENT_ID = "7a11a000-0000-4000-8000-000000000001";
const START = Date.parse("2026-01-02T03:04:05.678Z");
const PORT = 3773;

const only = process.argv[2] ?? "";

const deterministic = () => {
  const state = { now: START, uuids: [], bytes: [], count: 0 };
  const chunk = (label, size) => {
    let out = Buffer.alloc(0);
    while (out.length < size) {
      out = Buffer.concat([
        out,
        NodeCryptoBuiltin.createHash("sha256").update(`${label}:${state.count++}`).digest(),
      ]);
    }
    return out.subarray(0, size);
  };
  const clock = {
    currentTimeMillisUnsafe: () => state.now,
    currentTimeMillis: Effect.sync(() => state.now),
    currentTimeNanosUnsafe: () => BigInt(state.now) * 1_000_000n,
    currentTimeNanos: Effect.sync(() => BigInt(state.now) * 1_000_000n),
    monotonicTimeNanosUnsafe: () => BigInt(state.now) * 1_000_000n,
    monotonicTimeNanos: Effect.sync(() => BigInt(state.now) * 1_000_000n),
    sleep: () => Effect.never,
  };
  const random = {
    randomBytes: (size) =>
      Effect.sync(() => {
        const bytes = chunk("bytes", size);
        state.bytes.push(bytes.toString("hex"));
        return new Uint8Array(bytes);
      }),
    uuidV4: () =>
      Effect.sync(() => {
        const bytes = chunk("uuid", 16);
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        const hex = bytes.toString("hex");
        const uuid = [
          hex.slice(0, 8),
          hex.slice(8, 12),
          hex.slice(12, 16),
          hex.slice(16, 20),
          hex.slice(20),
        ].join("-");
        state.uuids.push(uuid);
        return uuid;
      }),
  };
  return { state, clock, random };
};

const AuthApi = HttpApi.make("environment").add(contracts.EnvironmentHttpApi.groups.auth);

/** The two ways upstream lets a socket or media request in, answered with who it is. */
const probe = (path, use) =>
  HttpRouter.add(
    "GET",
    path,
    Effect.gen(function* () {
      const request = yield* HttpServerRequest.HttpServerRequest;
      const auth = yield* EnvironmentAuth.EnvironmentAuth;
      const session = yield* auth.authenticateWebSocketUpgrade(request, use).pipe(
        Effect.catchIf(EnvironmentAuth.isServerAuthCredentialError, (error) =>
          AuthHttp.failEnvironmentAuthInvalid(
            EnvironmentAuth.serverAuthCredentialReason(error),
            EnvironmentAuth.serverAuthDpopFailureReason(error),
            EnvironmentAuth.serverAuthCredentialFailureReason(error),
          ),
        ),
        Effect.catchIf(EnvironmentAuth.isServerAuthInternalError, (error) =>
          AuthHttp.failEnvironmentInternal("internal_error", error),
        ),
      );
      return HttpServerResponse.jsonUnsafe({
        sessionId: session.sessionId,
        scopes: [...session.scopes].sort(),
      });
    }).pipe(
      Effect.catchTags({
        EnvironmentAuthInvalidError: HttpServerRespondable.toResponse,
        EnvironmentInternalError: HttpServerRespondable.toResponse,
      }),
    ),
  );

/** Who `/mcp` takes a request to be from. */
const probeMcp = HttpRouter.add(
  "GET",
  "/probe/mcp",
  Effect.gen(function* () {
    const request = yield* HttpServerRequest.HttpServerRequest;
    const auth = yield* EnvironmentAuth.EnvironmentAuth;
    return yield* auth.authenticateMcpClient(request).pipe(
      Effect.map((client) =>
        HttpServerResponse.jsonUnsafe({
          sessionId: client.sessionId,
          label: client.label,
          access: client.access,
          linked: client.peerLink,
          ...(client.linkExpiresAt === undefined
            ? {}
            : { linkExpiresAt: DateTime.formatIso(client.linkExpiresAt) }),
        }),
      ),
      Effect.catchIf(EnvironmentAuth.isServerAuthCredentialError, () =>
        Effect.succeed(HttpServerResponse.empty({ status: 401 })),
      ),
    );
  }),
);

/** A fresh state directory, clock and random source. */
const prepare = () => {
  const base = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "auth-")));
  const stateDir = NodePath.join(base, "userdata");
  NodeFS.mkdirSync(NodePath.join(stateDir, "secrets"), { recursive: true, mode: 0o700 });
  NodeFS.writeFileSync(NodePath.join(stateDir, "secrets/server-signing-key.bin"), SIGNING_KEY);
  NodeFS.writeFileSync(NodePath.join(stateDir, "environment-id"), `${ENVIRONMENT_ID}\n`);
  return { ...deterministic(), base };
};

/** Starts upstream's server; with `previous`, again on what that one had. */
const start = async (config, previous = prepare()) => {
  const { state, clock, random, base } = previous;

  const layerClock = Layer.succeed(Clock.Clock, clock);
  const layerRandom = Layer.succeed(SecureRandom.SecureRandom, random);
  const layerConfig = Layer.effect(
    ServerConfig.ServerConfig,
    Effect.map(ServerConfig.ServerConfig, (value) => ({
      ...value,
      mode: "web",
      port: PORT,
      host: config.host,
    })),
  ).pipe(Layer.provide(ServerConfig.layerTest(base, base)));
  const layerAuth = EnvironmentAuth.layer.pipe(
    Layer.provide(ManagedPolicy.layerTest()),
    Layer.provideMerge(Sqlite.layerMemory),
    Layer.provideMerge(ServerSecretStore.layer),
    Layer.provide(ServerEnvironment.layerIdentity),
    Layer.provideMerge(layerConfig),
  );
  const layerRoutes = Layer.mergeAll(
    HttpApiBuilder.layer(AuthApi).pipe(
      Layer.provide(AuthHttp.layer),
      Layer.provide(AuthHttp.layerAuthenticatedAuth),
    ),
    probe("/probe/rpc", "rpc"),
    probe("/probe/media", "media"),
    probeMcp,
  );
  const nodeServer = NodeHttp.createServer();
  const layerAll = HttpRouter.serve(layerRoutes, {
    disableLogger: true,
    disableListenLog: true,
  }).pipe(
    Layer.provideMerge(NodeHttpServer.layer(() => nodeServer, { port: 0, host: "127.0.0.1" })),
    Layer.provideMerge(layerAuth),
    Layer.provideMerge(layerRandom),
    Layer.provideMerge(
      HttpPlatform.layer.pipe(
        Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
        Layer.provideMerge(Etag.layerWeak),
      ),
    ),
    Layer.provideMerge(layerClock),
    Layer.provideMerge(
      Logger.layer(
        process.env.RECORD_LOGS ? [Logger.make((entry) => console.error(entry.message))] : [],
      ),
    ),
  );
  const runtime = ManagedRuntime.make(layerAll);
  const cookieName = await runtime.runPromise(
    Effect.map(SessionStore.SessionStore, (sessions) => sessions.cookieName),
  );
  // New arrays: after a restart the last step still holds the old ones.
  state.uuids = [];
  state.bytes = [];
  return { state, clock, random, runtime, nodeServer, cookieName, base };
};

const KEPT_HEADERS = [
  "content-type",
  "set-cookie",
  "cache-control",
  "pragma",
  "www-authenticate",
];

const send = (port, request) =>
  new Promise((resolve, reject) => {
    const out = NodeHttp.request(
      {
        host: "127.0.0.1",
        port,
        method: request.method,
        path: request.path,
        headers: { host: "127.0.0.1:3773", ...request.headers },
        agent: false,
      },
      (response) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("end", () =>
          resolve({
            status: response.statusCode,
            headers: Object.fromEntries(
              KEPT_HEADERS.filter((name) => response.headers[name] !== undefined).map((name) => [
                name,
                response.headers[name],
              ]),
            ),
            body: Buffer.concat(chunks)
              .toString("utf8")
              // Upstream has no trace id here: only its real server sets up tracing.
              .replace(/"traceId":"([0-9a-f]{32}|unavailable)"/, '"traceId":"<trace>"'),
          }),
        );
      },
    );
    out.on("error", reject);
    if (request.body !== undefined) out.write(request.body);
    out.end();
  });

/** In the order they were written, which events follow. */
const dumpAsWritten = (sql) =>
  Effect.all({
    auth_sessions: sql`SELECT * FROM auth_sessions ORDER BY rowid`,
    auth_pairing_links: sql`SELECT * FROM auth_pairing_links ORDER BY rowid`,
    auth_connect_devices: sql`SELECT * FROM auth_connect_devices ORDER BY rowid`,
  });

const dump = (sql) =>
  Effect.all({
    auth_sessions: sql`SELECT * FROM auth_sessions ORDER BY session_id`,
    auth_pairing_links: sql`SELECT * FROM auth_pairing_links ORDER BY id`,
    auth_connect_devices: sql`SELECT * FROM auth_connect_devices ORDER BY proof_key_thumbprint`,
  });

/** What a case uses; every call becomes one recorded step. */
const makeTools = (running, config, steps) => {
  const { state, cookieName } = running;
  const step = async (kind, input, run) => {
    state.uuids = [];
    state.bytes = [];
    const at = state.now;
    const output = await run();
    steps.push({ kind, at, ...input, uuids: state.uuids, bytes: state.bytes, ...output });
    return output;
  };
  const run = (effect) => running.runtime.runPromise(effect);
  const auth = (use) => run(Effect.flatMap(EnvironmentAuth.EnvironmentAuth, use));
  const sessions = (use) => run(Effect.flatMap(SessionStore.SessionStore, use));
  const links = (use) => run(Effect.flatMap(PairingGrantStore.PairingGrantStore, use));
  const sql = (use) => run(Effect.flatMap(SqlClient.SqlClient, use));

  let watchers = 0;

  const http = async (method, path, options = {}) => {
    const headers = { ...options.headers };
    let body = options.raw;
    if (options.json !== undefined) {
      body = JSON.stringify(options.json);
      headers["content-type"] ??= "application/json";
    }
    if (options.form !== undefined) {
      body = new URLSearchParams(options.form).toString();
      headers["content-type"] ??= "application/x-www-form-urlencoded";
    }
    if (body !== undefined) headers["content-length"] = String(Buffer.byteLength(body));
    else if (method === "POST") headers["content-length"] = "0";
    const request = { method, path, headers, ...(body === undefined ? {} : { body }) };
    const { response } = await step("http", { note: options.note, request }, async () => ({
      response: await send(running.nodeServer.address().port, request),
    }));
    return {
      ...response,
      json: () => JSON.parse(response.body),
      cookie: response.headers["set-cookie"]?.[0]?.split(";", 1)[0],
    };
  };

  const base64url = (value) => Buffer.from(value).toString("base64url");
  return {
    cookieName,
    now: () => state.now,
    http,
    get: (path, headers, note) => http("GET", path, { headers, note }),
    post: (path, json, headers, note) => http("POST", path, { json, headers, note }),
    form: (path, form, headers, note) => http("POST", path, { form, headers, note }),
    /** The pairing address a starting server prints. */
    startup: async (origin = "http://localhost:3773") => {
      const { url } = await step("startup", { origin }, async () => ({
        url: await auth((service) => service.issueStartupPairingUrl(origin)),
      }));
      return new URLSearchParams(new URL(url).hash.slice(1)).get("token");
    },
    /** What a device that the account service vouches for gets. */
    connectCode: (key, ask, note) =>
      step("connect-code", { key, ask, note }, async () => {
        const made = await auth((service) =>
          service.issueConnectCredential({ proofKeyThumbprint: key, requireApproval: ask }),
        );
        return { credential: made.credential, expiresAt: DateTime.formatIso(made.expiresAt) };
      }),
    advance: (ms) => {
      state.now += ms;
      steps.push({ kind: "advance", ms });
    },
    /**
     * Has upstream write rows talia-auth has no code for: the test copies them
     * into its own database, where the credentials made with them must work or
     * be refused as here.
     */
    rows: async (note, use) => {
      // The ids made here belong to no step.
      state.uuids = [];
      state.bytes = [];
      const result = await use({ auth, sessions, links, sql, DateTime, Duration, Effect });
      steps.push({ kind: "rows", note, rows: await sql(dumpAsWritten) });
      return result;
    },
    connected: (sessionId) =>
      step("connected", { sessionId }, () =>
        sessions((service) => service.markConnected(sessionId)),
      ),
    disconnected: (sessionId) =>
      step("disconnected", { sessionId }, () =>
        sessions((service) => service.markDisconnected(sessionId)),
      ),
    /** Subscribes to auth access; `drain` records the events since the last call. */
    subscribe: async (sessionId) => {
      const events = [];
      const watcher = watchers++;
      const encode = Schema.encodeUnknownSync(
        Schema.toCodecJson(contracts.AuthAccessStreamEvent),
      );
      const settle = async () => {
        for (let turn = 0; turn < 50; turn += 1) await new Promise((next) => setImmediate(next));
      };
      let fiber;
      await step("subscribe", { sessionId, watcher }, async () => {
        fiber = running.runtime.runFork(
          Effect.gen(function* () {
            const handler = yield* ws.AuthAccessWsRpcGroup.accessHandler(
              contracts.WS_METHODS.subscribeAuthAccess,
            );
            yield* handler({}, {}).pipe(
              Stream.runForEach((event) => Effect.sync(() => events.push(encode(event)))),
            );
          }).pipe(Effect.scoped, Effect.provide(ws.layerAuthAccessWsRpc(sessionId))),
        );
        await settle();
        return { events: events.splice(0) };
      });
      return {
        drain: async () => {
          await settle();
          steps.push({ kind: "events", watcher, events: events.splice(0) });
        },
        close: () => run(Fiber.interrupt(fiber)),
      };
    },
    /** A token over any claims, signed with the server's key. */
    sign: (claims, key = SIGNING_KEY) => {
      const payload = base64url(typeof claims === "string" ? claims : JSON.stringify(claims));
      const signature = NodeCryptoBuiltin.createHmac("sha256", key).update(payload).digest();
      return `${payload}.${base64url(signature)}`;
    },
    /**
     * Stops the server and starts it again on the same files. Its database is in
     * memory, so the rows are carried over; the proofs used are files.
     */
    restart: async () => {
      const kept = await sql(dumpAsWritten);
      await running.runtime.dispose();
      Object.assign(running, await start(config, running));
      await sql((db) =>
        Effect.forEach(
          Object.entries(kept).flatMap(([table, rows]) => rows.map((row) => [table, row])),
          ([table, row]) => db`INSERT INTO ${db(table)} ${db.insert(row)}`,
        ),
      );
      steps.push({ kind: "restart" });
    },
    /** The last id a recorded step made. */
    lastId: () => steps.findLast((one) => one.uuids?.length > 0).uuids.at(-1),
    contracts,
  };
};

NodeFS.mkdirSync(expected, { recursive: true });
const write = (name, value) =>
  NodeFS.writeFileSync(
    NodePath.join(expected, `${name}.json`),
    `${JSON.stringify(value, null, 1)}\n`,
  );
const writeCase = (name, value) =>
  NodeFS.writeFileSync(
    NodePath.join(expected, `${name}.json`),
    // A loopback server's cookie name hashes its state directory, here a
    // temporary one. A fixed name keeps recordings the same from run to run.
    `${JSON.stringify(value, null, 1).replace(/t3_session_(\d+)_[0-9a-f]{12}/g, "t3_session_$1_000000000000")}\n`,
  );

for (const [name, definition] of Object.entries(cases)) {
  if (!name.includes(only)) continue;
  const config = definition.config ?? {};
  const running = await start(config);
  const steps = [];
  try {
    await definition.run(makeTools(running, config, steps));
    const rows = await running.runtime.runPromise(Effect.flatMap(SqlClient.SqlClient, dump));
    writeCase(name, { host: config.host ?? null, cookieName: running.cookieName, steps, rows });
    console.log(`${name}: ${steps.length} steps`);
  } finally {
    await running.runtime.dispose();
    NodeFS.rmSync(running.base, { recursive: true, force: true });
  }
}

if ("scopes".includes(only)) write("scopes", await recordScopes({ importFile, importPackage }));
if ("functions".includes(only)) {
  const run = (effect) => Effect.runPromise(effect.pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer))));
  write("functions", await recordFunctions({ importFile, run }));
}
process.exit(0);
