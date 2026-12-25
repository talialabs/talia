// Runs upstream's own code for linking, registering and recovering against
// scripted answers of an account service, and writes what it sent and what it
// made of the answers to expected/link.json. The tests in tests/it have
// talia-connect do the same and compare. Started by record.sh.

import * as NodeCryptoBuiltin from "node:crypto";
import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
const importFile = (relative) => import(pathToFileURL(NodePath.join(upstream, relative)).href);
const requireFromServer = createRequire(NodePath.join(upstream, "apps/server/package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const Clock = await importPackage("effect/Clock");
const ConfigProvider = await importPackage("effect/ConfigProvider");
const Effect = await importPackage("effect/Effect");
const Layer = await importPackage("effect/Layer");
const Logger = await importPackage("effect/Logger");
const ManagedRuntime = await importPackage("effect/ManagedRuntime");
const Option = await importPackage("effect/Option");
const SecureRandom = await importPackage("effect/crypto/SecureRandom");
const HttpClient = await importPackage("effect/http/HttpClient");
const HttpClientResponse = await importPackage("effect/http/HttpClientResponse");
const HttpClientRequest = await importPackage("effect/http/HttpClientRequest");
const HttpServer = await importPackage("effect/http/HttpServer");
const NetAddress = await importPackage("effect/net/NetAddress");
const NodeCrypto = await importPackage("@effect/platform-node/NodeCrypto");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");

const { signRelayJwt } = await importFile("packages/shared/src/relayJwt.ts");
const cloud = (name) => importFile(`apps/server/src/cloud/${name}.ts`);
const ServerConfig = await importFile("apps/server/src/config.ts");
const ServerEnvironment = await importFile("apps/server/src/environment/ServerEnvironment.ts");
const ServerSettings = await importFile("apps/server/src/serverSettings.ts");
const EnvironmentAuth = await importFile("apps/server/src/auth/EnvironmentAuth.ts");
const ServerSecretStore = await importFile("apps/server/src/auth/ServerSecretStore.ts");
const ManagedPolicy = await importFile("apps/server/src/policy/ManagedPolicy.ts");
const CliState = await cloud("CliState");
const CliTokenManager = await cloud("CliTokenManager");
const CloudLink = await cloud("CloudLink");
const CloudConfig = await cloud("config");
const ConnectReachability = await cloud("ConnectReachability");
const EnvironmentKeys = await cloud("environmentKeys");
const ManagedEndpointRuntime = await cloud("ManagedEndpointRuntime");
const RelayResponse = await cloud("relayResponse");

const ENVIRONMENT_ID = "7a11a000-0000-4000-8000-000000000001";
const START = Date.parse("2026-01-02T03:04:05.678Z");
const SERVICE = "https://connect.example";
const PORT = 3773;
const HERE = `http://127.0.0.1:${PORT}`;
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

const runToken = (tunnel) =>
  Buffer.from(JSON.stringify({ a: "account", t: tunnel, s: "c2VjcmV0" })).toString("base64");
const endpoint = {
  httpBaseUrl: "https://prod-0123456789.connect.example",
  wsBaseUrl: "wss://prod-0123456789.connect.example",
  providerKind: "cloudflare_tunnel",
};
const runtime = (tunnelId) => ({
  providerKind: "cloudflare_tunnel",
  connectorToken: runToken(tunnelId),
  tunnelId,
  tunnelName: "recorded",
});

const state = { uuids: [], count: 0, sent: [], answers: [] };
const clock = {
  currentTimeMillisUnsafe: () => START,
  currentTimeMillis: Effect.succeed(START),
  currentTimeNanosUnsafe: () => BigInt(START) * 1_000_000n,
  currentTimeNanos: Effect.succeed(BigInt(START) * 1_000_000n),
  monotonicTimeNanosUnsafe: () => BigInt(START) * 1_000_000n,
  monotonicTimeNanos: Effect.succeed(BigInt(START) * 1_000_000n),
  sleep: () => Effect.never,
};
const random = {
  randomBytes: (size) => Effect.succeed(new Uint8Array(size)),
  uuidV4: () =>
    Effect.sync(() => {
      state.count += 1;
      const uuid = `7a11a000-0000-4000-9000-${String(state.count).padStart(12, "0")}`;
      state.uuids.push(uuid);
      return uuid;
    }),
};

const encode = (text) => new TextEncoder().encode(text);
const values = new Map([
  [
    "cloud-link-ed25519-key-pair",
    encode(
      JSON.stringify({ privateKey: privatePem(keys.server), publicKey: publicPem(keys.server) }),
    ),
  ],
  [CliState.CLOUD_CLI_DESIRED_LINK_SECRET, encode("managed")],
]);
const store = {
  get: (name) => Effect.sync(() => Option.fromNullishOr(values.get(name))),
  set: (name, value) => Effect.sync(() => void values.set(name, value)),
  create: (name, value) => Effect.sync(() => void values.set(name, value)),
  getOrCreateRandom: (name, size) => Effect.sync(() => values.get(name) ?? new Uint8Array(size)),
  remove: (name) => Effect.sync(() => void values.delete(name)),
};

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
    const { status, headers, body: answer } = state.answers.shift();
    const response = new Response(JSON.stringify(answer), { status, headers });
    return HttpClientResponse.fromWeb(request, response);
  });

const running = { status: "running", providerKind: "cloudflare_tunnel", pid: 1 };
const nothing = (tag) => Layer.succeed(tag, {});
const layerAll = CloudLink.layerWithAwarenessCatchUp().pipe(
  Layer.provideMerge(EnvironmentKeys.layer),
  Layer.provideMerge(nothing(ConnectReachability.ConnectReachability)),
  Layer.provideMerge(nothing(EnvironmentAuth.EnvironmentAuth)),
  Layer.provideMerge(
    Layer.succeed(ManagedEndpointRuntime.CloudManagedEndpointRuntime, {
      applyConfig: (config) => Effect.succeed(config === null ? { status: "disabled" } : running),
      withLinkStateLock: (effect) => effect,
    }),
  ),
  Layer.provideMerge(
    Layer.succeed(CliTokenManager.CloudCliTokenManager, {
      getExisting: Effect.succeedSome({
        accessToken: "the-access-token",
        refreshToken: "unused",
        expiresAtEpochMs: Number.MAX_SAFE_INTEGER,
      }),
    }),
  ),
  Layer.provideMerge(Layer.succeed(HttpClient.HttpClient, HttpClient.make(respond))),
  Layer.provideMerge(
    Layer.succeed(HttpServer.HttpServer, {
      address: NetAddress.inetAddressFromIpStringUnsafe("127.0.0.1", PORT),
    }),
  ),
  Layer.provideMerge(ServerSettings.ServerSettingsService.layerTest()),
  Layer.provideMerge(ManagedPolicy.layerTest()),
  Layer.provideMerge(Layer.succeed(ServerSecretStore.ServerSecretStore, store)),
  Layer.provideMerge(
    Layer.succeed(ServerEnvironment.ServerEnvironment, {
      getEnvironmentId: Effect.succeed(ENVIRONMENT_ID),
      getDescriptor: Effect.succeed(DESCRIPTOR),
    }),
  ),
  Layer.provideMerge(ServerConfig.layerTest(process.env.HOME, process.env.HOME)),
  Layer.provideMerge(ConfigProvider.layer(ConfigProvider.fromEnv({ env: { T3CODE_RELAY_URL: SERVICE } }))),
  Layer.provideMerge(Layer.succeed(SecureRandom.SecureRandom, random)),
  Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
  Layer.provideMerge(Layer.succeed(Clock.Clock, clock)),
  Layer.provideMerge(
    Logger.layer(
      process.env.RECORD_LOGS ? [Logger.make((entry) => console.error(entry.message))] : [],
    ),
  ),
);
const program = ManagedRuntime.make(layerAll);

const steps = [];
const step = async (note, answers, act) => {
  state.uuids = [];
  state.sent = [];
  state.answers = answers.map((answer) => ({ status: 200, headers: {}, ...answer }));
  const result = await program.runPromise(
    Effect.flatMap(CloudLink.CloudLink, act).pipe(
      Effect.match({
        onSuccess: (value) => ({ value: value?.status ?? value }),
        onFailure: (error) => ({ rejection: error.rejection ?? error._tag }),
      }),
    ),
  );
  const revoked = values.has(CloudConfig.CLOUD_LINK_REVOKED);
  steps.push({ note, answers, uuids: state.uuids, sent: state.sent, result, revoked });
};

// Nobody checks who signed a challenge before it goes back to the service.
const unsigned = (claims) =>
  [{ alg: "EdDSA", typ: "t3-link-challenge+jwt" }, claims]
    .map((part) => Buffer.from(JSON.stringify(part)).toString("base64url"))
    .concat("c2lnbmF0dXJl")
    .join(".");
// The service's clock is ten minutes ahead of the server's.
const ahead = Math.floor(START / 1000) + 600;
const whole = await program.runPromise(
  signRelayJwt({
    privateKey: privatePem(keys.service),
    typ: "t3-link-challenge+jwt",
    payload: { iss: SERVICE, iat: ahead, exp: ahead + 300 },
  }),
);
const linked = {
  ok: true,
  cloudUserId: "user_recorded",
  environmentId: ENVIRONMENT_ID,
  endpoint,
  endpointRuntime: runtime("tunnel-1"),
  relayIssuer: SERVICE,
  environmentCredential: "the-credential",
  cloudMintPublicKey: publicPem(keys.service),
};
const expiresAt = "2026-01-02T03:09:05.678Z";
const link = (cloudLink) => cloudLink.reconcileDesiredLinkIfStillDesired(HERE);
for (const [note, text] of [
  ["a challenge that is not a note", "challenge"],
  ["a challenge of half a second", unsigned({ iss: SERVICE, iat: ahead + 0.5 })],
  ["a challenge from before all time", unsigned({ iss: SERVICE, iat: -ahead })],
  ["a challenge without a time", unsigned({ iss: SERVICE })],
  ["a challenge of another clock", whole],
]) {
  await step(`link: ${note}`, [{ body: { challenge: text, expiresAt } }, { body: linked }], link);
}
const register = (cloudLink) => cloudLink.registerManagedTunnelRecovery(HERE);
const recover = (cloudLink) => cloudLink.recoverManagedTunnel(HERE);
await step("register: ready", [{ body: { status: "ready" } }], register);
await step("register: recovery", [{ body: { status: "recovery_required" } }], register);
await step(
  "recover",
  [{ body: { endpoint, endpointRuntime: runtime("tunnel-2") } }],
  recover,
);
await step("register: the new tunnel", [{ body: { status: "ready" } }], register);
const unknown = {
  status: 401,
  body: {
    _tag: "RelayAuthInvalidError",
    code: "auth_invalid",
    reason: "not_authorized",
    traceId: "trace-1",
  },
};
await step("register: no longer known", [unknown], register);
await step("register: known again", [{ body: { status: "ready" } }], register);
await step("recover: no longer known", [unknown], recover);

// What an answer that is no yes means.
const error = (tag, code, more = {}) => ({ _tag: tag, code, traceId: "trace-1", ...more });
const refusals = [
  [401, {}, error("RelayAuthInvalidError", "auth_invalid", { reason: "not_authorized" })],
  [401, {}, error("RelayEnvironmentLinkProofExpiredError", "environment_link_proof_expired")],
  [401, {}, { _tag: "RelayEnvironmentLinkProofExpiredError" }],
  [401, {}, null],
  [
    400,
    {},
    error("RelayEnvironmentLinkProofInvalidError", "environment_link_proof_invalid", {
      reason: "environment_key_mismatch",
    }),
  ],
  [
    403,
    {},
    error("RelayEnvironmentLinkLimitExceededError", "environment_link_limit_exceeded", {
      maxTunnels: 3,
    }),
  ],
  [403, {}, "a page"],
  [404, {}, null],
  [408, {}, null],
  [409, { "retry-after": "5" }, null],
  [429, { "retry-after": "7" }, null],
  [429, { "retry-after": "0" }, null],
  [429, { "retry-after": " 9 " }, null],
  [429, { "retry-after": "soon" }, null],
  [500, {}, error("RelayInternalError", "internal_error", { reason: "internal_error" })],
  [
    503,
    { "retry-after": "86400" },
    error("RelayEnvironmentLinkUnavailableError", "environment_link_unavailable", {
      reason: "managed_endpoint_provisioning_failed",
    }),
  ],
  [502, {}, "a page"],
  [302, { location: "https://elsewhere.example/" }, null],
];
const meanings = [];
for (const [status, headers, body] of refusals) {
  const failure = await program.runPromise(
    RelayResponse.filterRelayResponse(
      HttpClientResponse.fromWeb(
        HttpClientRequest.get(SERVICE),
        new Response(JSON.stringify(body), { status, headers }),
      ),
    ).pipe(Effect.flip),
  );
  meanings.push({
    status,
    headers,
    body,
    rejection: failure.rejection,
    retryAfterMillis: failure.retryAfterMillis ?? null,
  });
}
await program.dispose();

const expected = NodePath.join(here, "expected");
NodeFS.mkdirSync(expected, { recursive: true });
NodeFS.writeFileSync(
  NodePath.join(expected, "link.json"),
  `${JSON.stringify(
    {
      at: START,
      service: SERVICE,
      port: PORT,
      environmentId: ENVIRONMENT_ID,
      descriptor: DESCRIPTOR,
      serverSeed: Buffer.alloc(32, 3).toString("hex"),
      steps,
      meanings,
    },
    null,
    1,
  )}\n`,
);
console.log(`${steps.length} steps of a link, ${meanings.length} refusals`);
process.exit(0);
