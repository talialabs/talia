// Runs upstream's own HeldHooksWaker on a clock that the script moves, and
// writes down when it asks the account service for held webhooks, and how, to
// expected/wake.json, which tests/it/wake.rs compares with. Started by
// record.sh; nothing is written inside the upstream checkout.

import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
const importFile = (relative) => import(pathToFileURL(NodePath.join(upstream, relative)).href);
const requireFromServer = createRequire(NodePath.join(upstream, "apps/server/package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const Effect = await importPackage("effect/Effect");
const Layer = await importPackage("effect/Layer");
const Logger = await importPackage("effect/Logger");
const Option = await importPackage("effect/Option");
const Queue = await importPackage("effect/Queue");
const Stream = await importPackage("effect/Stream");
const HttpClient = await importPackage("effect/http/HttpClient");
const HttpClientRequest = await importPackage("effect/http/HttpClientRequest");
const HttpClientResponse = await importPackage("effect/http/HttpClientResponse");
const TestClock = await importPackage("effect/testing/TestClock");
const Config = await importFile("apps/server/src/cloud/config.ts");
const { CloudManagedEndpointRuntime } = await importFile(
  "apps/server/src/cloud/ManagedEndpointRuntime.ts",
);
const { ServerSecretStore } = await importFile("apps/server/src/auth/ServerSecretStore.ts");
const { ServerEnvironment } = await importFile("apps/server/src/environment/ServerEnvironment.ts");
const Waker = await importFile("apps/server/src/relay/HeldHooksWaker.ts");

const environmentId = "7a11a000-0000-4000-8000-000000000001";
const STEP = 100;
const LONG = 40_000;
const had = { status: 200, body: { pending: true } };
const none = { status: 200, body: { pending: false } };
const broken = { status: 500, body: {} };
const unknown = {
  status: 401,
  body: {
    _tag: "RelayAuthInvalidError",
    code: "auth_invalid",
    reason: "invalid_bearer",
    traceId: "t",
  },
};

// `at` milliseconds: a connection to Cloudflare, or the setting. An answer
// serves one request; the last one, all that follow.
const scenarios = [
  { name: "four connections", events: [0, 200, 400, 1200].map((at) => ({ at, connects: true })), answers: [had] },
  { name: "nothing is held", events: [{ at: 0, connects: true }], answers: [none] },
  { name: "holding is off", hold: false, events: [{ at: 0, connects: true }], answers: [had] },
  { name: "one that connects again", events: [0, 10_000].map((at) => ({ at, connects: true })), answers: [none, had] },
  { name: "the service is broken", events: [{ at: 0, connects: true }], answers: [broken] },
  { name: "the service was broken", events: [{ at: 0, connects: true }], answers: [broken, broken, had] },
  { name: "the service did not know the link", events: [{ at: 0, connects: true }], answers: [unknown, had] },
  {
    name: "switched off between two tries",
    events: [{ at: 0, connects: true }, { at: 6000, hold: false }],
    answers: [broken],
  },
  {
    name: "switched on after it connected",
    hold: false,
    events: [{ at: 0, connects: true }, { at: 2000, hold: true }],
    answers: [had],
  },
  {
    name: "one more connection between two tries",
    events: [{ at: 0, connects: true }, { at: 6000, connects: true }],
    answers: [broken, broken, had],
  },
];

const bytes = (text) => new TextEncoder().encode(text);
const run = ({ name, hold = true, events, answers }) => {
  const secrets = new Map([
    [Config.RELAY_URL_SECRET, "https://connect.example"],
    [Config.RELAY_ENVIRONMENT_CREDENTIAL_SECRET, "the-credential"],
    [Config.HOLD_WEBHOOKS_WHILE_OFFLINE_SECRET, String(hold)],
  ]);
  const left = [...answers];
  const asked = [];
  let now = 0;
  return Effect.gen(function* () {
    const connections = yield* Queue.unbounded();
    const client = HttpClient.make((request) =>
      Effect.gen(function* () {
        const web = yield* HttpClientRequest.toWeb(request);
        const body = yield* Effect.promise(() => web.text());
        asked.push({
          at: now,
          method: web.method,
          path: new URL(web.url).pathname,
          authorization: web.headers.get("authorization"),
          body,
        });
        const answer = left.length > 1 ? left.shift() : left[0];
        return HttpClientResponse.fromWeb(
          request,
          new Response(JSON.stringify(answer.body), {
            status: answer.status,
            headers: { "content-type": "application/json" },
          }),
        );
      }),
    );
    const surroundings = Layer.mergeAll(
      Layer.succeed(HttpClient.HttpClient, client),
      Layer.succeed(CloudManagedEndpointRuntime, {
        tunnelConnected: Stream.fromQueue(connections),
      }),
      Layer.succeed(ServerSecretStore, {
        get: (key) =>
          Effect.sync(() => Option.fromNullishOr(secrets.get(key)).pipe(Option.map(bytes))),
      }),
      Layer.succeed(ServerEnvironment, { getEnvironmentId: Effect.succeed(environmentId) }),
    );
    yield* Layer.build(Waker.layer.pipe(Layer.provide(surroundings)));
    const settle = Effect.promise(() => new Promise((resolve) => setTimeout(resolve, 2)));
    yield* settle;
    for (; now <= LONG; now += STEP) {
      if (now > 0) yield* TestClock.adjust(STEP);
      yield* settle;
      for (const event of events.filter(({ at }) => at === now)) {
        if (event.connects) yield* Queue.offer(connections, undefined);
        if (event.hold !== undefined) {
          secrets.set(Config.HOLD_WEBHOOKS_WHILE_OFFLINE_SECRET, String(event.hold));
        }
      }
      yield* settle;
    }
    return { name, hold, events, answers, asked };
  }).pipe(Effect.scoped, Effect.provide(TestClock.layer()), Effect.provide(Logger.layer([])));
};

const recorded = [];
for (const scenario of scenarios) recorded.push(await Effect.runPromise(run(scenario)));
NodeFS.writeFileSync(
  NodePath.join(here, "expected/wake.json"),
  `${JSON.stringify({ environmentId, scenarios: recorded }, null, 1)}\n`,
);
