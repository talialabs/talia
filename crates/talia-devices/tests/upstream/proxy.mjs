// Runs upstream's DeviceHubProxy, with its real authentication and a faked hub,
// on the requests of proxy-cases.json. Run by regenerate.sh inside upstream's
// apps/server.
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Redacted from "effect/Redacted";
import * as Stream from "effect/Stream";
import { HttpClient, HttpClientError, HttpClientResponse, HttpRouter } from "effect/http";
import * as NodeFs from "node:fs";
import * as NodePath from "node:path";

const src = (name) => import(NodePath.join(process.cwd(), "src", name));
const EnvironmentAuth = await src("auth/EnvironmentAuth.ts");
const ServerSecretStore = await src("auth/ServerSecretStore.ts");
const SessionStore = await src("auth/SessionStore.ts");
const ServerConfig = await src("config.ts");
const ServerEnvironment = await src("environment/ServerEnvironment.ts");
const SqlitePersistence = await src("persistence/Sqlite.ts");
const ManagedPolicy = await src("policy/ManagedPolicy.ts");
const ServerSettings = await src("serverSettings.ts");
const DeviceHubProxy = await src("device/DeviceHubProxy.ts");
const DeviceService = await src("device/DeviceService.ts");

const [output, caseFile] = process.argv.slice(2);
const cases = JSON.parse(NodeFs.readFileSync(caseFile, "utf8"));

// A PNG of empty chunks: enough for the check that it is complete.
const chunk = (type, length) => [0, 0, 0, length, ...Buffer.from(type), ...new Array(length + 4).fill(0)];
const PNG = new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10, ...chunk("IHDR", 13), ...chunk("IEND", 0)]);

let running = true;
const unexpected = Effect.die("Unexpected device operation");
const ready = {
  nodePath: "node",
  hub: { origin: "http://hub.test", token: "hub-token" },
  devices: {
    list: Effect.succeed({
      devices: [
        { id: "udid-1", platform: "ios", name: "Phone", version: "27.0", booted: true, physical: false },
      ],
    }),
    boot: () => unexpected,
    attach: () => unexpected,
    shutdown: () => unexpected,
    screenshot: () => Effect.succeed(PNG),
  },
  run: () => unexpected,
  helpers: { serveSimAxSettings: null, serveSimCli: null },
};
const host = {
  id: "local",
  label: "This machine",
  summary: Effect.succeed({
    id: "local",
    kind: "local",
    label: "This machine",
    hubInstalled: true,
    agentDeviceInstalled: true,
    platforms: [{ platform: "ios", available: true }],
  }),
  platformAvailability: (platform) => Effect.succeed({ platform, available: true }),
  ensureReady: () => Effect.succeed(ready),
  ensureAgentReady: () => unexpected,
  current: Effect.suspend(() => Effect.succeed(running ? ready : null)),
  stopAgent: Effect.void,
  stop: Effect.void,
};

const layerAuth = EnvironmentAuth.layer.pipe(
  Layer.provideMerge(SqlitePersistence.layerMemory),
  Layer.provide(ManagedPolicy.layerTest()),
  Layer.provide(ServerSecretStore.layer),
  Layer.provide(ServerEnvironment.layerIdentity),
  Layer.provide(ServerConfig.layerTest(process.cwd(), { prefix: "device-proxy-" })),
  Layer.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
);

const program = Effect.gen(function* () {
  const clock = yield* Clock.Clock;
  const auth = yield* EnvironmentAuth.EnvironmentAuth;
  const sessions = yield* SessionStore.SessionStore;
  let answer;
  let reached = null;
  const client = HttpClient.make((request) =>
    Effect.gen(function* () {
      let body = "";
      if (request.body._tag === "Stream") {
        const parts = yield* Stream.runCollect(request.body.stream).pipe(Effect.orDie);
        body = Buffer.concat([...parts]).toString("latin1");
      }
      reached = { method: request.method, url: request.url, headers: { ...request.headers }, body };
      if (answer?.fail) {
        return yield* new HttpClientError.HttpClientError({
          reason: new HttpClientError.TransportError({ request, cause: new Error("refused") }),
        });
      }
      const { status, headers, body: text } =
        answer ?? { status: 200, headers: { "content-type": "text/plain" }, body: "frame" };
      return HttpClientResponse.fromWeb(
        request,
        new Response(request.method === "HEAD" ? null : text, { status, headers }),
      );
    }),
  );
  const layerDevices = Layer.effect(
    DeviceService.DeviceService,
    DeviceService.makeWithHosts(new Map([["local", host]])),
  ).pipe(
    Layer.provide(ServerSettings.layerTest({ enableDeviceSupport: true })),
    Layer.provide(NodeCrypto.layer),
  );
  const { handler, dispose } = HttpRouter.toWebHandler(
    DeviceHubProxy.layer.pipe(
      Layer.provideMerge(Layer.succeed(Clock.Clock, clock)),
      Layer.provideMerge(Layer.succeed(EnvironmentAuth.EnvironmentAuth, auth)),
      Layer.provideMerge(Layer.succeed(SessionStore.SessionStore, sessions)),
      Layer.provideMerge(layerDevices),
      Layer.provideMerge(Layer.succeed(HttpClient.HttpClient, client)),
    ),
    { disableLogger: true },
  );
  const viewer = yield* auth.issueSession({ scopes: ["orchestration:read"] });
  const ticket = Redacted.value(
    (yield* auth.issueWebSocketTicket(viewer, { use: "media" })).ticket,
  );
  const tokens = {
    read: viewer.token,
    operate: (yield* auth.issueSession({ scopes: ["orchestration:read", "orchestration:operate"] })).token,
  };

  const results = [];
  for (const one of cases) {
    running = one.name !== "not running";
    answer = one.hub;
    reached = null;
    const headers = { ...one.headers };
    if (one.auth && one.auth !== "ticket") headers.authorization = `Bearer ${tokens[one.auth]}`;
    const path = one.path.replace("TICKET", encodeURIComponent(ticket));
    const response = yield* Effect.promise(() =>
      handler(
        new Request(`http://app.test/api/device-hub${path}`, {
          method: one.method,
          headers,
          ...(one.body === undefined ? {} : { body: one.body }),
        }),
      ),
    );
    const bytes = Buffer.from(yield* Effect.promise(() => response.arrayBuffer()));
    let body = bytes.toString("latin1");
    if (response.status === 401 || response.status === 403) {
      body = body.replace(/"traceId":"[^"]*"/, '"traceId":"<trace>"');
    }
    const kept = [
      "content-type",
      "cache-control",
      "x-content-type-options",
      "content-security-policy",
      "set-cookie",
      "clear-site-data",
      "x-hub",
    ];
    const answered = Object.fromEntries(
      kept.flatMap((name) => {
        const value = response.headers.get(name);
        return value === null ? [] : [[name, value]];
      }),
    );
    if (reached) {
      // The last two are upstream's tracing.
      for (const name of ["host", "content-length", "accept-encoding", "b3", "traceparent"]) {
        delete reached.headers[name];
      }
    }
    results.push({ name: one.name, status: response.status, headers: answered, body, reached });
  }
  yield* Effect.promise(dispose);
  return results;
});

const results = await Effect.runPromise(
  program.pipe(Effect.scoped, Effect.provide(layerAuth), Effect.provide(NodeServices.layer)),
);
NodeFs.writeFileSync(output, `${JSON.stringify(results, null, 1)}\n`);
process.exit(0);
