// Runs upstream's own ConnectReachability on a clock that the script moves, and
// writes down when it asks for the machine's address, when it has cloudflared
// started again and what it says, to expected/reach.json, which
// src/reach/times.rs compares with. Started by record.sh; nothing is written
// inside the upstream checkout.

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
const HttpClientError = await importPackage("effect/http/HttpClientError");
const HttpClientResponse = await importPackage("effect/http/HttpClientResponse");
const TestClock = await importPackage("effect/testing/TestClock");
const { ChildProcessSpawner } = await importPackage("effect/process/ChildProcessSpawner");
const HostProcess = await importFile("packages/shared/src/HostProcess.ts");
const { SpawnExecutableResolution } = await importFile("packages/shared/src/shell.ts");
const { CloudManagedEndpointRuntime } = await importFile(
  "apps/server/src/cloud/ManagedEndpointRuntime.ts",
);
const { ServerSecretStore } = await importFile("apps/server/src/auth/ServerSecretStore.ts");
const Reach = await importFile("apps/server/src/cloud/ConnectReachability.ts");

const host = "prod-0123456789.connect.example";
const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
// As long as the time between two regular checks.
const GOOD = 5 * MINUTE;
const good = { status: 200 };
const dead = { status: 530, cloudflare: 1033 };
const moved = { status: 530, cloudflare: 1016 };
const broken = { status: 502 };
const offline = { network: false };

// Each begins with five good minutes, which are not written down. Then, `at`
// milliseconds: how the address answers from then on, that an app asks, or
// that the tunnel changed. A restart makes another process, unless it is
// `stuck`.
const scenarios = [
  {
    name: "the edge is behind for some seconds",
    until: 12 * MINUTE,
    events: [
      { at: 1 * SECOND, answers: dead, changes: true },
      { at: 10 * SECOND, answers: good },
    ],
  },
  {
    name: "switched off and on: a minute and a half",
    until: 12 * MINUTE,
    events: [
      { at: 1 * SECOND, answers: dead, changes: true },
      { at: 91 * SECOND, answers: good },
    ],
  },
  {
    name: "another check comes before the second look",
    until: 6 * MINUTE,
    events: [
      { at: 1 * SECOND, answers: dead, asks: true },
      { at: 9 * SECOND, asks: true },
      { at: 20 * SECOND, answers: good, asks: true },
    ],
  },
  {
    name: "no network for a while",
    until: 11 * MINUTE,
    events: [
      { at: 1 * SECOND, answers: offline, asks: true },
      { at: 40 * SECOND, asks: true },
      { at: 50 * SECOND, answers: good },
    ],
  },
  {
    name: "nothing that a restart helps",
    until: 11 * MINUTE,
    events: [
      { at: 1 * SECOND, answers: moved, asks: true },
      { at: 4 * MINUTE, answers: broken, asks: true },
    ],
  },
  {
    name: "Cloudflare never knows it",
    until: 5 * HOUR,
    events: [{ at: 1 * SECOND, answers: dead, changes: true }],
  },
  {
    name: "the same process stays",
    stuck: true,
    until: 20 * MINUTE,
    events: [{ at: 1 * SECOND, answers: dead, asks: true }],
  },
  {
    name: "a good look makes the wait short again",
    until: 30 * MINUTE,
    events: [
      { at: 1 * SECOND, answers: dead, asks: true },
      { at: 8 * MINUTE + 30 * SECOND, answers: good },
      { at: 11 * MINUTE, answers: dead, asks: true },
      { at: 14 * MINUTE, answers: good, asks: true },
    ],
  },
  {
    name: "another reason between two dead looks",
    until: 9 * MINUTE,
    events: [
      { at: 1 * SECOND, answers: dead, asks: true },
      { at: 1 * MINUTE, answers: broken, asks: true },
      { at: 90 * SECOND, answers: dead, asks: true },
    ],
  },
];

const page = ({ status, cloudflare }) =>
  cloudflare === undefined ? "{}" : JSON.stringify({ status, error_code: cloudflare });

const run = ({ name, events, until, stuck = false }) => {
  let now = -GOOD;
  let pid = 1;
  let answer = good;
  const looks = [];
  const restarts = [];
  const said = [];
  return Effect.gen(function* () {
    const changes = yield* Queue.unbounded();
    const client = HttpClient.make((request) =>
      Effect.suspend(() => {
        const { hostname } = new URL(request.url);
        if (hostname === "1.1.1.1") {
          return Effect.succeed(HttpClientResponse.fromWeb(request, Response.json({ Status: 0 })));
        }
        if (now > 0) looks.push(now);
        if (answer.network === false) {
          const cause = Object.assign(new Error("no route"), { code: "ENETUNREACH" });
          return Effect.fail(
            new HttpClientError.HttpClientError({
              reason: new HttpClientError.TransportError({ request, cause }),
            }),
          );
        }
        const web = new Response(page(answer), { status: answer.status });
        return Effect.succeed(HttpClientResponse.fromWeb(request, web));
      }),
    );
    const runtime = {
      inspectConnector: Effect.sync(() => ({
        pid,
        readyConnections: 4,
        hostname: host,
        origin: null,
        protocol: "quic",
      })),
      readinessChanged: Stream.fromQueue(changes),
      restartConnector: (which, stillDead) =>
        Effect.gen(function* () {
          if (!(yield* stillDead)) return false;
          restarts.push({ at: now, pid: which });
          if (!stuck) {
            pid += 1;
            yield* Queue.offer(changes, undefined);
          }
          return true;
        }),
    };
    const surroundings = Layer.mergeAll(
      Layer.succeed(HttpClient.HttpClient, client),
      Layer.succeed(CloudManagedEndpointRuntime, runtime),
      Layer.succeed(ServerSecretStore, {
        get: () => Effect.succeed(Option.some(new Uint8Array())),
        set: () => Effect.void,
      }),
      Layer.succeed(Reach.TcpConnector, () => Effect.succeed(true)),
      Layer.succeed(ChildProcessSpawner, {}),
      Layer.succeed(SpawnExecutableResolution, () => undefined),
      Layer.succeed(HostProcess.Platform, "linux"),
      Layer.succeed(HostProcess.Environment, {}),
    );
    const context = yield* Layer.build(Reach.layer.pipe(Layer.provide(surroundings)));
    const settle = Effect.promise(() => new Promise((resolve) => setImmediate(resolve)));
    yield* Effect.gen(function* () {
      const reach = yield* Reach.ConnectReachability;
      yield* Queue.offer(changes, undefined);
      yield* settle;
      while (now <= until) {
        for (const event of events.filter(({ at }) => at === now)) {
          if (event.answers) answer = event.answers;
          if (event.changes) yield* Queue.offer(changes, undefined);
          if (event.asks) yield* reach.check;
        }
        yield* settle;
        const latest = yield* reach.latest({ configured: true, connectorPid: pid });
        const { status, cause = null } = Option.getOrElse(latest, () => ({ status: "none" }));
        const last = said.at(-1);
        const isNew = last?.status !== status || last?.cause !== cause;
        if (now >= 0 && isNew) said.push({ at: now, status, cause });
        now += SECOND;
        yield* TestClock.adjust(SECOND);
        yield* settle;
      }
    }).pipe(Effect.provide(context));
    return { name, stuck, until, events, looks, restarts, said };
  }).pipe(Effect.scoped, Effect.provide(TestClock.layer()), Effect.provide(Logger.layer([])));
};

const recorded = [];
for (const scenario of scenarios) recorded.push(await Effect.runPromise(run(scenario)));
NodeFS.writeFileSync(
  NodePath.join(here, "expected/reach.json"),
  `${JSON.stringify({ host, scenarios: recorded }, null, 1)}\n`,
);
