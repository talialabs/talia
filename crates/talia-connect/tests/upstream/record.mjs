// Runs upstream's own code for the two routes that its account service calls,
// with a fixed clock and random source, and writes every request of
// questions.mjs with its answer to expected/questions.json. The tests in
// tests/it send the same requests to talia-connect and compare. Started by
// record.sh.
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

import { questions } from "./questions.mjs";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
const server = NodePath.join(upstream, "apps/server");
const importFile = (relative) => import(pathToFileURL(NodePath.join(upstream, relative)).href);
const requireFromServer = createRequire(NodePath.join(server, "package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const Clock = await importPackage("effect/Clock");
const DateTime = await importPackage("effect/DateTime");
const Effect = await importPackage("effect/Effect");
const Layer = await importPackage("effect/Layer");
const Logger = await importPackage("effect/Logger");
const ManagedRuntime = await importPackage("effect/ManagedRuntime");
const SecureRandom = await importPackage("effect/crypto/SecureRandom");
const Etag = await importPackage("effect/http/Etag");
const HttpClient = await importPackage("effect/http/HttpClient");
const HttpPlatform = await importPackage("effect/http/HttpPlatform");
const HttpRouter = await importPackage("effect/http/HttpRouter");
const HttpApi = await importPackage("effect/http-api/HttpApi");
const HttpApiBuilder = await importPackage("effect/http-api/HttpApiBuilder");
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
const ConnectReachability = await cloud("ConnectReachability");
const EnvironmentKeys = await cloud("environmentKeys");
const ManagedEndpointRuntime = await cloud("ManagedEndpointRuntime");
const CloudHttp = await cloud("http");
const CloudConfig = await cloud("config");

const ENVIRONMENT_ID = "7a11a000-0000-4000-8000-000000000001";
const START = Date.parse("2026-01-02T03:04:05.678Z");
const USER = "user_recorded";
const ISSUER = "https://connect.example";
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
const keys = { service: seeded(1), other: seeded(2), server: seeded(3) };
const pem = {
  private: (key) => key.export({ format: "pem", type: "pkcs8" }),
  public: (key) =>
    NodeCryptoBuiltin.createPublicKey(key).export({ format: "pem", type: "spki" }),
};

const state = { now: START, uuids: [], count: 0, codes: [] };
const chunk = (label, size) => {
  const hash = NodeCryptoBuiltin.createHash("sha512");
  return hash.update(`${label}:${state.count++}`).digest().subarray(0, size);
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
  randomBytes: (size) => Effect.sync(() => new Uint8Array(chunk("bytes", size))),
  uuidV4: () =>
    Effect.sync(() => {
      const hex = chunk("uuid", 16).toString("hex");
      const uuid = `${hex.slice(0, 8)}-${hex.slice(8, 12)}-4${hex.slice(13, 16)}-8${hex.slice(17, 20)}-${hex.slice(20)}`;
      state.uuids.push(uuid);
      return uuid;
    }),
};

const base = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "connect-")));
const secrets = NodePath.join(base, "userdata/secrets");
NodeFS.mkdirSync(secrets, { recursive: true, mode: 0o700 });
const secret = (name, text) => NodeFS.writeFileSync(NodePath.join(secrets, `${name}.bin`), text);
NodeFS.writeFileSync(NodePath.join(base, "userdata/environment-id"), `${ENVIRONMENT_ID}\n`);
secret(
  "cloud-link-ed25519-key-pair",
  JSON.stringify({ privateKey: pem.private(keys.server), publicKey: pem.public(keys.server) }),
);

const layerConfig = ServerConfig.layerTest(base, base);
const layerRandom = Layer.succeed(SecureRandom.SecureRandom, random);
const layerAuth = Layer.effect(
  EnvironmentAuth.EnvironmentAuth,
  Effect.map(EnvironmentAuth.EnvironmentAuth, (auth) => ({
    ...auth,
    // Its code is what the test's stand-in for sign-in hands out.
    issueConnectCredential: (input) =>
      auth.issueConnectCredential(input).pipe(
        Effect.tap((made) =>
          Effect.sync(() => {
            // The ids of the code belong to sign-in.
            state.uuids = [];
            state.codes.push({
              key: input.proofKeyThumbprint,
              ask: input.requireApproval,
              credential: made.credential,
              expiresAt: DateTime.formatIso(made.expiresAt),
            });
          }),
        ),
      ),
  })),
).pipe(Layer.provide(EnvironmentAuth.layer));
const nothing = (tag) => Layer.succeed(tag, {});

const layerServices = CloudLink.layerWithAwarenessCatchUp().pipe(
  Layer.provideMerge(EnvironmentKeys.layer),
  Layer.provideMerge(nothing(ConnectReachability.ConnectReachability)),
  Layer.provideMerge(nothing(ManagedEndpointRuntime.CloudManagedEndpointRuntime)),
  Layer.provideMerge(nothing(CliTokenManager.CloudCliTokenManager)),
  Layer.provideMerge(nothing(HttpClient.HttpClient)),
  Layer.provideMerge(ServerSettings.ServerSettingsService.layerTest()),
  Layer.provideMerge(layerAuth),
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
  Layer.provideMerge(layerConfig),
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
  Layer.provideMerge(layerRandom),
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

const KEPT_HEADERS = ["content-type", "cache-control", "pragma"];
const send = ({ path, headers, body }) =>
  new Promise((resolve, reject) => {
    const out = NodeHttp.request(
      {
        host: "127.0.0.1",
        port: nodeServer.address().port,
        method: "POST",
        path,
        headers: { ...headers, "content-length": String(Buffer.byteLength(body)) },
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
    out.write(body);
    out.end();
  });

const steps = [];
const ask = async (note, request) => {
  state.uuids = [];
  state.codes = [];
  const answer = await send(request);
  steps.push({ note, at: state.now, request, codes: state.codes, uuids: state.uuids, answer });
  return answer;
};
await questions({
  ask,
  keys,
  environmentId: ENVIRONMENT_ID,
  user: USER,
  issuer: ISSUER,
  now: () => state.now,
  advance: (ms) => {
    state.now += ms;
  },
  link: () => {
    secret(CloudConfig.CLOUD_MINT_PUBLIC_KEY, pem.public(keys.service));
    secret(CloudConfig.RELAY_ISSUER_SECRET, ISSUER);
    secret(CloudConfig.RELAY_URL_SECRET, ISSUER);
    secret(CloudConfig.CLOUD_LINKED_USER_ID, USER);
    steps.push({ note: "linked", link: true });
  },
  setApproval: async (on) => {
    await runtime.runPromise(
      Effect.flatMap(ServerSettings.ServerSettingsService, (settings) =>
        settings.updateSettings({ requireConnectDeviceApproval: on }),
      ),
    );
    steps.push({ note: `approval ${on}`, approval: on });
  },
});
await runtime.dispose();
NodeFS.rmSync(base, { recursive: true, force: true });

const expected = NodePath.join(here, "expected");
NodeFS.mkdirSync(expected, { recursive: true });
NodeFS.writeFileSync(
  NodePath.join(expected, "questions.json"),
  `${JSON.stringify(
    {
      environmentId: ENVIRONMENT_ID,
      descriptor: DESCRIPTOR,
      serverSeed: Buffer.alloc(32, 3).toString("hex"),
      serverPublicKey: pem.public(keys.server),
      link: { issuer: ISSUER, user: USER, serviceKey: pem.public(keys.service) },
      steps,
    },
    null,
    1,
  )}\n`,
);
console.log(`${steps.length} steps`);
process.exit(0);
