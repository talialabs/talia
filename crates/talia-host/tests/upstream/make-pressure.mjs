// Records what upstream's `HostResources` makes of the made-up machines in
// pressure.json, into expected/pressure.json: the pressure it streams while
// somebody listens, and `nextPressureLevels` over made-up samples.
//
//   . scripts/upstream-env.sh
//   env -u XDG_RUNTIME_DIR node crates/talia-host/tests/upstream/make-pressure.mjs
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh");
const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const server = NodePath.join(upstream, "apps/server");
const require = NodeModule.createRequire(NodePath.join(server, "package.json"));
const load = (path) => import(NodeURL.pathToFileURL(path).href);
const dependency = (name) => load(require.resolve(name));

const Effect = await dependency("effect/Effect");
const Fiber = await dependency("effect/Fiber");
const FileSystem = await dependency("effect/FileSystem");
const Layer = await dependency("effect/Layer");
const PlatformError = await dependency("effect/PlatformError");
const Stream = await dependency("effect/Stream");
const Process = await dependency("effect/process");
const TestClock = await dependency("effect/testing/TestClock");
const NodeServices = await dependency("@effect/platform-node/NodeServices");
const shared = (name) => load(NodePath.join(upstream, "packages/shared/src", `${name}.ts`));
const AgentScope = await shared("AgentScope");
const HostProcess = await shared("HostProcess");
const Config = await load(NodePath.join(server, "src/config.ts"));
const HostResources = await load(NodePath.join(server, "src/resourceTelemetry/HostResources.ts"));
const Telemetry = await load(NodePath.join(server, "src/resourceTelemetry/NativeTelemetryClient.ts"));

const made = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "pressure.json"), "utf8"));

/** Each path serves its values in order and repeats the last one. */
function machine(one) {
  const reads = new Map();
  const files = FileSystem.layerNoop({
    readFileString: (path) => {
      const values = one.files[path];
      if (!values) {
        return Effect.fail(
          PlatformError.systemError({
            _tag: "NotFound",
            module: "FileSystem",
            method: "readFileString",
            pathOrDescriptor: path,
          }),
        );
      }
      const index = reads.get(path) ?? 0;
      reads.set(path, index + 1);
      return Effect.succeed(values[Math.min(index, values.length - 1)]);
    },
  });
  let disks = 0;
  const probes = Layer.succeed(HostResources.HostSystemProbes, {
    realpath: (path) => Promise.resolve(path),
    statfs: () => {
      // Both folders are asked in each sample.
      const [free, total] = one.disk[Math.min(Math.floor(disks++ / 2), one.disk.length - 1)];
      return Promise.resolve({ bavail: free, blocks: total, bsize: 1 });
    },
    totalmem: () => 0,
    freemem: () => 0,
    loadavg: () => [0, 0, 0],
    availableParallelism: () => 1,
    cpus: () => [],
  });
  const agents = Layer.succeed(AgentScope.AgentScope, {
    controlGroups: Effect.succeed(
      one.agents && {
        slice: "/agents",
        scopes: one.agents.map((agent) => ({
          path: `/agents/${agent.scope}`,
          threadId: agent.thread ?? undefined,
          agent: agent.agent,
        })),
      },
    ),
  });
  return HostResources.layer.pipe(
    Layer.provide(
      Layer.mergeAll(
        files,
        probes,
        agents,
        Layer.succeed(HostProcess.Platform, "linux"),
        Telemetry.layerTest(),
        Config.layerTest(process.cwd(), { prefix: "talia-pressure-" }).pipe(Layer.provide(NodeServices.layer)),
        Layer.succeed(
          Process.ChildProcessSpawner.ChildProcessSpawner,
          Process.ChildProcessSpawner.make(() => Effect.die("spawned on linux")),
        ),
      ),
    ),
  );
}

async function streamed(one) {
  const seen = [];
  const run = Effect.gen(function* () {
    const host = yield* HostResources.HostResources;
    const fiber = yield* Effect.forkChild(
      Stream.runForEach(host.pressure, (pressure) => Effect.sync(() => seen.push(pressure))),
    );
    // The first sample and, a little over five seconds apart, those after it.
    for (let sample = 0; sample < one.samples; sample++) {
      yield* TestClock.adjust(sample === 0 ? "200 millis" : "5 seconds");
      yield* Effect.promise(() => new Promise((done) => setTimeout(done, 20)));
      yield* TestClock.adjust("200 millis");
      yield* Effect.promise(() => new Promise((done) => setTimeout(done, 20)));
    }
    yield* Fiber.interrupt(fiber);
  });
  await Effect.runPromise(
    run.pipe(Effect.provide(machine(one)), Effect.provide(TestClock.layer()), Effect.scoped),
  );
  return seen.map((pressure) => {
    // When each episode began depends on how the clock was moved; which kinds
    // are severe does not.
    const { severeSince, ...rest } = pressure;
    return { ...rest, severe: Object.keys(severeSince) };
  });
}

// The same sequence of numbers in every run.
let seed = 7;
const random = (limit) => {
  seed = (seed * 48271) % 2147483647;
  return seed % limit;
};
const pick = (values) => values[random(values.length)];
const GiB = 1024 ** 3;
const sample = () => ({
  memorySome: pick([null, 0, 3.9, 4, 9.9, 10, 25]),
  memoryFull: pick([null, 0, 0.8, 2, 3.9, 4, 10, 40]),
  agentsMemoryFull: pick([null, null, 0, 1.9, 2, 4.9, 5, 8, 20, 50]),
  memoryAvailableShare: pick([null, 0.05, 0.0999, 0.1, 0.5]),
  darwinMemoryLevel: null,
  cpuSome: pick([null, null, 0, 9, 10, 24, 25, 59, 60, 90]),
  ioFull: pick([null, 0, 3.9, 4, 10, 12, 30, 70]),
  loadPerCpu: pick([null, 0, 0.6, 1.5, 3, 8]),
  cpuIdle: pick([null, 0, 0.09, 0.1, 0.2, 0.249, 0.25, 0.9]),
  diskFreeBytes: pick([null, 1 * GiB, 5 * GiB, 6 * GiB, 20 * GiB, 24 * GiB, 25 * GiB, 80 * GiB]),
  diskTotalBytes: pick([null, 40 * GiB, 1000 * GiB]),
});
const samples = Array.from({ length: 400 }, sample);
let levels = HostResources.CALM;
const graded = samples.map((one) => (levels = HostResources.nextPressureLevels(levels, one)));

const pressure = {};
for (const one of made) pressure[one.name] = await streamed(one);
NodeFS.writeFileSync(
  NodePath.join(here, "expected/pressure.json"),
  `${JSON.stringify({ pressure, samples, graded })}\n`,
);
console.log(Object.entries(pressure).map(([name, seen]) => `${name}: ${seen.length}`).join("\n"));
process.exit(0);
