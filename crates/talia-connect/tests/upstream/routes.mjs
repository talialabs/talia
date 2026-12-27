// Runs upstream's own code for the routes a signed-in client calls to switch
// the link on and off, over HTTP, with a scripted account service and a scripted
// connector, and writes every request with its answer to expected/routes.json.
// The tests in tests/it send the same to talia-connect and compare. Also what
// upstream makes of each thing a check of the tunnel can find. Started by
// record.sh.

import * as NodeCryptoBuiltin from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeHttp from "node:http";
import { createRequire } from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { calls, facts } from "./calls.mjs";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
const importFile = (relative) => import(pathToFileURL(NodePath.join(upstream, relative)).href);
const requireFromServer = createRequire(NodePath.join(upstream, "apps/server/package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const Clock = await importPackage("effect/Clock");
const Duration = await importPackage("effect/Duration");
const Effect = await importPackage("effect/Effect");
const Layer = await importPackage("effect/Layer");
const Logger = await importPackage("effect/Logger");
const ManagedRuntime = await importPackage("effect/ManagedRuntime");
const Option = await importPackage("effect/Option");
const SecureRandom = await importPackage("effect/crypto/SecureRandom");
const Etag = await importPackage("effect/http/Etag");
const HttpClient = await importPackage("effect/http/HttpClient");
const HttpClientRequest = await importPackage("effect/http/HttpClientRequest");
const HttpClientResponse = await importPackage("effect/http/HttpClientResponse");
const HttpPlatform = await importPackage("effect/http/HttpPlatform");
const HttpRouter = await importPackage("effect/http/HttpRouter");
const HttpServer = await importPackage("effect/http/HttpServer");
const HttpApi = await importPackage("effect/http-api/HttpApi");
const HttpApiBuilder = await importPackage("effect/http-api/HttpApiBuilder");
const NetAddress = await importPackage("effect/net/NetAddress");
const NodeCrypto = await importPackage("@effect/platform-node/NodeCrypto");
const NodeHttpServer = await importPackage("@effect/platform-node/NodeHttpServer");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");

const contracts = await importFile("packages/contracts/src/index.ts");
const cloud = (name) => importFile(`apps/server/src/cloud/${name}.ts`);
const ServerConfig = await importFile("apps/server/src/config.ts");
const ServerEnvironment = await importFile("apps/server/src/environment/ServerEnvironment.ts");
const ServerSettings = await importFile("apps/server/src/serverSettings.ts");
const Sqlite = await importFile("apps/server/src/persistence/Sqlite.ts");
const EnvironmentAuth = await importFile("apps/server/src/auth/EnvironmentAuth.ts");
const ServerSecretStore = await importFile("apps/server/src/auth/ServerSecretStore.ts");
const AuthHttp = await importFile("apps/server/src/auth/http.ts");
const ManagedPolicy = await importFile("apps/server/src/policy/ManagedPolicy.ts");
const CliTokenManager = await cloud("CliTokenManager");
const CloudLink = await cloud("CloudLink");
const CloudConfig = await cloud("config");
const CloudHttp = await cloud("http");
const ConnectReachability = await cloud("ConnectReachability");
const EnvironmentKeys = await cloud("environmentKeys");
const ManagedEndpointRuntime = await cloud("ManagedEndpointRuntime");

const ENVIRONMENT_ID = "7a11a000-0000-4000-8000-000000000001";
const START = Date.parse("2026-01-02T03:04:05.678Z");
const SERVICE = "https://connect.example";
const PORT = 3773;
const PID = 4242;
const DESCRIPTOR = {
  environmentId: ENVIRONMENT_ID,
  label: "recorded",
  platform: { os: "linux", arch: "x64" },
  serverVersion: "0.0.0",
  capabilities: { repositoryIdentity: true },
};

// Keys for these recordings only.
const seeded = (seed) =>
  NodeCryptoBuiltin.createPrivateKey({
    key: Buffer.concat([
      Buffer.from("302e020100300506032b657004220420", "hex"),
      Buffer.alloc(32, seed),
    ]),
    format: "der",
    type: "pkcs8",
  });
const keys = { service: seeded(1), server: seeded(3) };
const privatePem = (key) => key.export({ format: "pem", type: "pkcs8" });
const publicPem = (key) =>
  NodeCryptoBuiltin.createPublicKey(key).export({ format: "pem", type: "spki" });

const state = { uuids: [], count: 0, sent: [], answers: [], connector: null, latest: null };
const clock = {
  currentTimeMillisUnsafe: () => START,
  currentTimeMillis: Effect.succeed(START),
  currentTimeNanosUnsafe: () => BigInt(START) * 1_000_000n,
  currentTimeNanos: Effect.succeed(BigInt(START) * 1_000_000n),
  monotonicTimeNanosUnsafe: () => BigInt(START) * 1_000_000n,
  monotonicTimeNanos: Effect.succeed(BigInt(START) * 1_000_000n),
  // The pauses between two tries pass at once; the patience with a request, 10
  // seconds and more, never ends.
  sleep: (duration) => {
    const millis = Duration.toMillis(duration);
    if (process.env.TRACE_ASK) console.error(`  ${millis} ms`);
    return millis < 10_000 ? Effect.void : Effect.never;
  },
};
const chunk = (label, size) => {
  const hash = NodeCryptoBuiltin.createHash("sha512");
  return hash.update(`${label}:${state.count++}`).digest().subarray(0, size);
};
const random = {
  randomBytes: (size) => Effect.sync(() => new Uint8Array(chunk("bytes", size))),
  uuidV4: () =>
    Effect.sync(() => {
      state.count += 1;
      const uuid = `7a11a000-0000-4000-9000-${String(state.count).padStart(12, "0")}`;
      state.uuids.push(uuid);
      return uuid;
    }),
};

const base = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "routes-")));
const secrets = NodePath.join(base, "userdata/secrets");
NodeFS.mkdirSync(secrets, { recursive: true, mode: 0o700 });
const secret = (name, text) => NodeFS.writeFileSync(NodePath.join(secrets, `${name}.bin`), text);
NodeFS.writeFileSync(NodePath.join(base, "userdata/environment-id"), `${ENVIRONMENT_ID}\n`);
secret(
  "cloud-link-ed25519-key-pair",
  JSON.stringify({ privateKey: privatePem(keys.server), publicKey: publicPem(keys.server) }),
);

// The account service: each request gets the next answer.
const respond = (request) =>
  Effect.gen(function* () {
    const web = yield* HttpClientRequest.toWeb(request);
    const body = yield* Effect.promise(() => web.text());
    state.sent.push({
      method: web.method,
      path: new URL(web.url).pathname,
      authorization: web.headers.get("authorization"),
      contentType: web.headers.get("content-type"),
      body: body === "" ? null : JSON.parse(body),
    });
    const next = state.answers.shift();
    if (next === undefined) throw new Error(`no answer for ${web.url}`);
    const answer = { status: 200, headers: {}, ...next };
    const response = new Response(JSON.stringify(answer.body), {
      status: answer.status,
      headers: { "content-type": "application/json", ...answer.headers },
    });
    return HttpClientResponse.fromWeb(request, response);
  });

const nothing = (tag) => Layer.succeed(tag, {});
const layerServices = CloudLink.layerWithAwarenessCatchUp().pipe(
  // The server these requests come to has a port of its own.
  Layer.provide(
    Layer.succeed(HttpServer.HttpServer, {
      address: NetAddress.inetAddressFromIpStringUnsafe("127.0.0.1", PORT),
    }),
  ),
  Layer.provideMerge(EnvironmentKeys.layer),
  Layer.provideMerge(
    Layer.succeed(ConnectReachability.ConnectReachability, {
      check: Effect.sync(() => state.latest),
      latest: () => Effect.sync(() => Option.fromNullishOr(state.latest)),
    }),
  ),
  Layer.provideMerge(
    Layer.succeed(ManagedEndpointRuntime.CloudManagedEndpointRuntime, {
      applyConfig: (config) =>
        Effect.succeed(
          config === null
            ? { status: "disabled" }
            : {
                status: "running",
                providerKind: "cloudflare_tunnel",
                pid: PID,
                ...(config.tunnelId ? { tunnelId: config.tunnelId } : {}),
                ...(config.tunnelName ? { tunnelName: config.tunnelName } : {}),
              },
        ),
      withLinkStateLock: (effect) => effect,
      inspectConnector: Effect.sync(() => state.connector),
      requestRecovery: () => Effect.void,
    }),
  ),
  Layer.provideMerge(nothing(CliTokenManager.CloudCliTokenManager)),
  Layer.provideMerge(Layer.succeed(HttpClient.HttpClient, HttpClient.make(respond))),
  Layer.provideMerge(ServerSettings.ServerSettingsService.layerTest()),
  Layer.provideMerge(EnvironmentAuth.layer),
  Layer.provideMerge(ManagedPolicy.layerTest()),
  Layer.provideMerge(Sqlite.layerMemory),
  Layer.provideMerge(ServerSecretStore.layer),
  Layer.provideMerge(
    Layer.succeed(ServerEnvironment.ServerEnvironment, {
      getEnvironmentId: Effect.succeed(ENVIRONMENT_ID),
      getDescriptor: Effect.succeed(DESCRIPTOR),
    }),
  ),
  Layer.provideMerge(ServerEnvironment.layerIdentity),
  Layer.provideMerge(ServerConfig.layerTest(base, base)),
);
const ConnectApi = HttpApi.make("environment").add(contracts.EnvironmentHttpApi.groups.connect);
const nodeServer = NodeHttp.createServer();
const layerAll = HttpRouter.serve(
  HttpApiBuilder.layer(ConnectApi).pipe(
    Layer.provide(CloudHttp.layer),
    Layer.provide(AuthHttp.layerAuthenticatedAuth),
  ),
  { disableLogger: true, disableListenLog: true },
).pipe(
  Layer.provideMerge(layerServices),
  Layer.provideMerge(NodeHttpServer.layer(() => nodeServer, { port: 0, host: "127.0.0.1" })),
  Layer.provideMerge(Layer.succeed(SecureRandom.SecureRandom, random)),
  Layer.provideMerge(
    HttpPlatform.layer.pipe(
      Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
      Layer.provideMerge(Etag.layerWeak),
    ),
  ),
  Layer.provideMerge(Layer.succeed(Clock.Clock, clock)),
  Layer.provideMerge(
    Logger.layer(
      process.env.RECORD_LOGS ? [Logger.make((entry) => console.error(entry.message))] : [],
    ),
  ),
);
const runtime = ManagedRuntime.make(layerAll);
await runtime.runPromise(Effect.void);

const tokens = new Map();
const token = async (scopes) => {
  const name = scopes.join(" ");
  if (!tokens.has(name)) {
    const issued = await runtime.runPromise(
      Effect.flatMap(EnvironmentAuth.EnvironmentAuth, (auth) => auth.issueSession({ scopes })),
    );
    tokens.set(name, issued.token);
  }
  return tokens.get(name);
};

const KEPT_HEADERS = ["content-type", "cache-control", "pragma"];
const send = ({ method, path, headers, body }) =>
  new Promise((resolve, reject) => {
    const length = body === null ? {} : { "content-length": String(Buffer.byteLength(body)) };
    const out = NodeHttp.request(
      {
        host: "127.0.0.1",
        port: nodeServer.address().port,
        method,
        path,
        headers: { ...headers, ...length },
        agent: false,
      },
      (response) => {
        const chunks = [];
        response.on("data", (one) => chunks.push(one));
        response.on("end", () =>
          resolve({
            status: response.statusCode,
            headers: Object.fromEntries(
              KEPT_HEADERS.filter((name) => response.headers[name] !== undefined).map((name) => [
                name,
                response.headers[name],
              ]),
            ),
            body: Buffer.concat(chunks).toString("utf8"),
          }),
        );
      },
    );
    out.on("error", reject);
    if (body !== null) out.write(body);
    out.end();
  });

const steps = [];
/** One request. `scopes` null: nobody is signed in. `service`: its answers. */
const ask = async (note, { method = "POST", path, scopes, headers = {}, body = null, service = [], ...more }) => {
  const session = scopes === null ? {} : { authorization: `Bearer ${await token(scopes)}` };
  state.uuids = [];
  state.sent = [];
  state.answers = [...service];
  if (process.env.TRACE_ASK) console.error(note);
  const answer = await send({ method, path, headers: { ...headers, ...session }, body });
  // A number of its own for each refusal.
  answer.body = answer.body.replace(/"traceId":"[0-9a-f]+"/u, '"traceId":"…"');
  // What talia's state of a link says beyond upstream's, whose own fields stay as they came. The
  // test's server is one whose commands have no other name.
  if (path === "/api/connect/link-state" && answer.status === 200) {
    const more = ',"connectCommand":"talia connect"}';
    answer.body = answer.body.replace(/\}$/u, more);
  }
  steps.push({
    note,
    ...more,
    request: { method, path, scopes, headers, body },
    service,
    uuids: state.uuids,
    sent: state.sent,
    answer,
  });
  return answer;
};
await calls({
  ask,
  service: SERVICE,
  serviceKey: publicPem(keys.service),
  revoke: () => {
    secret(CloudConfig.CLOUD_LINK_REVOKED, "true");
    steps.push({ note: "revoked", act: "revoke" });
  },
  /** What the connector says of itself, and the last check of the tunnel. */
  tunnel: (connector, latest) => {
    state.connector = connector;
    state.latest = latest;
    steps.push({ note: "the tunnel", act: "tunnel", connector, latest });
  },
});
await runtime.dispose();
NodeFS.rmSync(base, { recursive: true, force: true });

const at = "2026-01-02T03:04:05.678Z";
/** As `t3 connect status` prints it. */
const words = (result) =>
  result.status === "reachable"
    ? `✓ Other devices can reach this machine · ${contracts.formatConnectReachable(result)}`
    : ConnectReachability.formatReachabilityFailure(result);
const found = facts().map((one) => {
  const result = ConnectReachability.classifyReachability(one, at);
  return { facts: one, result, said: words(result) };
});

const expected = NodePath.join(here, "expected");
NodeFS.mkdirSync(expected, { recursive: true });
NodeFS.writeFileSync(
  NodePath.join(expected, "routes.json"),
  `${JSON.stringify(
    {
      service: SERVICE,
      port: PORT,
      pid: PID,
      environmentId: ENVIRONMENT_ID,
      descriptor: DESCRIPTOR,
      steps,
      reachability: { at, found },
    },
    null,
    1,
  )}\n`,
);
console.log(`${steps.length} steps of the routes, ${found.length} findings`);
process.exit(0);
