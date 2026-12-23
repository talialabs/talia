// Records how busy upstream's `HostResources.read` says the processor is, for
// askings at made-up times over made-up `/proc/stat` readings, into
// expected/load.json: each asking's readings (at its start and 200 ms later)
// and what was answered.
//
//   . scripts/upstream-env.sh
//   env -u XDG_RUNTIME_DIR node crates/talia-host/tests/upstream/make-load.mjs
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
const Process = await dependency("effect/process");
const TestClock = await dependency("effect/testing/TestClock");
const NodeServices = await dependency("@effect/platform-node/NodeServices");
const HostProcess = await load(NodePath.join(upstream, "packages/shared/src/HostProcess.ts"));
const Config = await load(NodePath.join(server, "src/config.ts"));
const HostResources = await load(NodePath.join(server, "src/resourceTelemetry/HostResources.ts"));
const Telemetry = await load(NodePath.join(server, "src/resourceTelemetry/NativeTelemetryClient.ts"));

/** `/proc/stat` of a machine with one processor, after `busy` and `idle` ticks and `waiting` for its disks. */
const stat = (busy, idle, waiting = 0) => {
  const counters = `${busy} 0 0 ${idle} ${waiting} 0 0 0 0 0`;
  return `cpu  ${counters}\ncpu0 ${counters}\n`;
};

// When each is asked, in milliseconds, and what the machine reads then and 200 ms later.
const askings = [
  { at: 0, before: stat(100, 900), after: stat(115, 905) },
  // Kept: these read nothing.
  { at: 1_000, before: stat(500, 900), after: stat(520, 900) },
  { at: 5_199, before: stat(500, 900), after: stat(520, 900) },
  // Read anew, not the average since the last reading.
  { at: 5_200, before: stat(9_000, 9_000), after: stat(9_019, 9_001) },
  // Long after: a machine that has just become busy does not look free.
  { at: 600_000, before: stat(10_000, 90_000), after: stat(10_020, 90_000) },
  // All idle.
  { at: 700_000, before: stat(10_000, 90_000), after: stat(10_000, 90_020) },
  // No tick passed.
  { at: 800_000, before: stat(10_000, 90_000), after: stat(10_000, 90_000) },
  // Waiting for a disk counts as idle, and its count can go back.
  { at: 900_000, before: stat(100, 900, 10), after: stat(110, 902, 18) },
  { at: 1_000_000, before: stat(100, 900, 50), after: stat(140, 902, 40) },
  { at: 1_100_000, before: stat(100, 900), after: stat(101, 902) },
];

let current = "";
const files = FileSystem.layerNoop({
  readFileString: (path) => {
    if (path === "/proc/stat") return Effect.succeed(current);
    if (path === "/proc/self/status") return Effect.succeed("Cpus_allowed_list:\t0\n");
    if (path === "/proc/meminfo") {
      return Effect.succeed("MemTotal: 4194304 kB\nMemAvailable: 2097152 kB\n");
    }
    return Effect.fail(
      PlatformError.systemError({
        _tag: "NotFound",
        module: "FileSystem",
        method: "readFileString",
        pathOrDescriptor: path,
      }),
    );
  },
});
const probes = Layer.succeed(HostResources.HostSystemProbes, {
  realpath: (path) => Promise.resolve(path),
  statfs: () => Promise.resolve({ bavail: 1, blocks: 2, bsize: 512 }),
  totalmem: () => 0,
  freemem: () => 0,
  loadavg: () => [0, 0, 0],
  availableParallelism: () => 1,
  cpus: () => [],
});
const layer = HostResources.layer.pipe(
  Layer.provide(
    Layer.mergeAll(
      files,
      probes,
      Layer.succeed(HostProcess.Platform, "linux"),
      Telemetry.layerTest(),
      Config.layerTest(process.cwd(), { prefix: "talia-load-" }).pipe(Layer.provide(NodeServices.layer)),
      Layer.succeed(
        Process.ChildProcessSpawner.ChildProcessSpawner,
        Process.ChildProcessSpawner.make(() => Effect.die("spawned on linux")),
      ),
    ),
  ),
);

const run = Effect.gen(function* () {
  const host = yield* HostResources.HostResources;
  const answers = [];
  for (const asking of askings) {
    yield* TestClock.setTime(asking.at);
    current = asking.before;
    const fiber = yield* Effect.forkChild(host.read);
    yield* Effect.promise(() => new Promise((done) => setTimeout(done, 20)));
    current = asking.after;
    // A kept answer is there already.
    if (fiber.pollUnsafe() === undefined) yield* TestClock.adjust("200 millis");
    const { sampledAt, cpuUtilization } = yield* Fiber.join(fiber);
    answers.push({ ...asking, sampledAt, cpuUtilization });
  }
  return answers;
});
const answers = await Effect.runPromise(
  run.pipe(Effect.provide(layer), Effect.provide(TestClock.layer()), Effect.scoped),
);
NodeFS.writeFileSync(
  NodePath.join(here, "expected/load.json"),
  `${JSON.stringify(answers, null, 2)}\n`,
);
console.log(answers.map((one) => `${one.at}: ${one.sampledAt} ${one.cpuUtilization}`).join("\n"));
process.exit(0);
