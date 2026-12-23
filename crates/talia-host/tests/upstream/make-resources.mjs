// Records what upstream's `HostResources.read` answers on made-up machines: Linux
// ones with cgroup limits and a Mac, into expected/resources.json together with
// the files and the programs' output it read.
//
//   . scripts/upstream-env.sh
//   env -u XDG_RUNTIME_DIR node crates/talia-host/tests/upstream/make-resources.mjs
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
const shared = (name) => load(NodePath.join(upstream, "packages/shared/src", `${name}.ts`));
const AgentScope = await shared("AgentScope");
const HostProcess = await shared("HostProcess");
const Config = await load(NodePath.join(server, "src/config.ts"));
const HostResources = await load(NodePath.join(server, "src/resourceTelemetry/HostResources.ts"));
const Telemetry = await load(NodePath.join(server, "src/resourceTelemetry/NativeTelemetryClient.ts"));

const GiB = 1024 ** 3;
const meminfo = (totalKiB, availableKiB) =>
  `MemTotal:       ${totalKiB} kB\nMemFree:         100 kB\nMemAvailable:   ${availableKiB} kB\n`;
/** `/proc/stat` with these counters for each CPU. */
const stat = (cpus) => {
  const sum = cpus[0].map((_, column) => cpus.reduce((total, cpu) => total + cpu[column], 0));
  const lines = cpus.map((cpu, id) => `cpu${id} ${cpu.join(" ")}`);
  return `cpu  ${sum.join(" ")}\n${lines.join("\n")}\nbtime 1000\n`;
};
// user nice system idle iowait irq softirq steal
const before = [
  [100, 0, 50, 1000, 10, 1, 2, 0],
  [200, 0, 60, 900, 5, 0, 1, 0],
  [300, 5, 70, 800, 0, 0, 0, 3],
  [400, 0, 80, 700, 20, 2, 0, 0],
];
const spent = [
  [15, 0, 3, 2, 0, 0, 0, 0],
  [10, 0, 2, 7, 1, 0, 0, 0],
  [1, 0, 1, 18, 0, 0, 0, 0],
  [2, 0, 1, 16, 1, 0, 0, 0],
];
const after = before.map((cpu, id) => cpu.map((value, column) => value + spent[id][column]));
const host = {
  "/proc/meminfo": [meminfo(32 * 1024 * 1024, 20 * 1024 * 1024)],
  "/proc/stat": [stat(before), stat(after)],
  "/proc/self/status": ["Name:\tserver\nCpus_allowed_list:\t0-3\n"],
  "/proc/self/mountinfo": ["30 23 0:26 / /sys/fs/cgroup rw - cgroup2 cgroup2 rw\n"],
};
const cgroup = (path, { cpu = "max 100000", usage, max = "max", current, inactive }) => {
  const files = { [`${path}/cpu.max`]: [`${cpu}\n`], [`${path}/memory.max`]: [`${max}\n`] };
  if (usage) files[`${path}/cpu.stat`] = usage.map((used) => `usage_usec ${used}\nuser_usec 1\n`);
  if (current !== undefined) files[`${path}/memory.current`] = [`${current}\n`];
  if (inactive !== undefined) {
    files[`${path}/memory.stat`] = [`anon 1\ninactive_file ${inactive}\nactive_file 2\n`];
  }
  return files;
};
const service = "/sys/fs/cgroup/t3.slice/server.scope";
const inService = { "/proc/self/cgroup": ["0::/t3.slice/server.scope\n"] };
const inContainer = { "/proc/self/cgroup": ["0::/\n"] };

const linux = {
  "no limits": {
    ...host,
    ...inService,
    ...cgroup(service, { usage: [0, 100], current: GiB, inactive: 1 }),
  },
  "a container with limits": {
    ...host,
    ...inContainer,
    ...cgroup("/sys/fs/cgroup", {
      cpu: "200000 100000",
      usage: [5_000_000, 5_300_000],
      max: 8 * GiB,
      current: 3 * GiB,
      inactive: GiB,
    }),
  },
  "a service with a quota below two CPUs on a busy host": {
    ...host,
    ...inService,
    ...cgroup(service, { cpu: "150000 100000", usage: [0, 1000], max: 64 * GiB, current: GiB }),
  },
  "a quota above the CPUs there are": {
    ...host,
    ...inService,
    ...cgroup(service, { cpu: "1600000 100000", usage: [0, 700_000] }),
  },
  "pinned to two CPUs": {
    ...host,
    ...inService,
    "/proc/self/status": ["Cpus_allowed_list:\t2-3\n"],
    ...cgroup(service, {}),
  },
  "v2 below the v1 controllers": {
    ...host,
    ...inService,
    "/proc/self/mountinfo": [
      "31 30 0:27 / /sys/fs/cgroup/unified rw - cgroup2 cgroup2 rw\n30 23 0:26 / /sys/fs/cgroup ro - tmpfs tmpfs ro\n",
    ],
    ...cgroup("/sys/fs/cgroup/unified/t3.slice/server.scope", {
      cpu: "100000 100000",
      usage: [0, 150_000],
      max: 2 * GiB,
      current: GiB,
      inactive: 0,
    }),
  },
  "no cpu.stat and no memory.current": {
    ...host,
    ...inService,
    ...cgroup(service, { cpu: "100000 100000", max: 2 * GiB }),
  },
  "more used than allowed": {
    ...host,
    ...inService,
    ...cgroup(service, { max: GiB, current: 2 * GiB, inactive: 1024 }),
  },
  "cgroup v1 only": {
    ...host,
    "/proc/self/cgroup": ["5:memory:/docker/abc\n4:cpu,cpuacct:/docker/abc\n"],
    "/sys/fs/cgroup/memory/memory.limit_in_bytes": [`${GiB}\n`],
    "/sys/fs/cgroup/cpu/cpu.cfs_quota_us": ["100000\n"],
    "/sys/fs/cgroup/cpu/cpu.cfs_period_us": ["100000\n"],
  },
};
const capped = { ...host, ...inService, ...cgroup(service, { max: GiB, current: GiB / 2 }) };
linux["agents in a slice outside the capped cgroup"] = capped;
linux["agents in a slice inside the capped cgroup"] = capped;
const slices = {
  "agents in a slice outside the capped cgroup": "/t3.slice/agents.slice",
  "agents in a slice inside the capped cgroup": "/t3.slice/server.scope/agents.slice",
};

const vmStat = `Mach Virtual Memory Statistics: (page size of 16384 bytes)
Pages free:                                5123.
Pages active:                            301245.
Pages inactive:                          298871.
Pages speculative:                         1922.
Pages throttled:                              0.
Pages wired down:                        119876.
Pages purgeable:                           2301.
"Translation faults":                 812345678.
Pages occupied by compressor:            204811.
`;
const mount = [
  "/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)",
  "devfs on /dev (devfs, local, nobrowse)",
  "/dev/disk3s5 on /System/Volumes/Data (apfs, local, journaled, nobrowse, protect, root data)",
  "/dev/disk3s7 on /Volumes/SharedPool (apfs, local, journaled)",
  "/dev/disk5s1 on /Volumes/Samsung T7 (apfs, local, nodev, nosuid, journaled)",
  "/dev/disk7s1 on /Volumes/Firefox (apfs, local, nodev, nosuid, read-only, noowners)",
  "/dev/disk8s2 on /Volumes/Backup (hfs, local, nodev, nosuid, journaled)",
  "//user@nas/share on /Volumes/NAS (smbfs, nodev, nosuid, mounted by user)",
  "",
].join("\n");
const mac = {
  "a Mac": { "/usr/bin/vm_stat": vmStat, "/sbin/mount": mount },
  "a Mac whose vm_stat says nothing": { "/usr/bin/vm_stat": "", "/sbin/mount": mount },
};
const BASE = "/Volumes/Samsung T7/talia";
/** Free and all bytes of the volumes of the Mac. */
const space = {
  [BASE]: [100 * GiB, 1000 * GiB],
  [`${BASE}/worktrees`]: [100 * GiB, 1000 * GiB],
  "/": [200 * GiB, 500 * GiB],
  "/Volumes/Samsung T7": [100 * GiB, 1000 * GiB],
  "/Volumes/SharedPool": [5 * GiB, 500 * GiB],
  "/Volumes/Backup": [50 * GiB, 2000 * GiB],
};

async function read({ platform, files = {}, programs = {}, slice, baseDir }) {
  const reads = new Map();
  const made = FileSystem.layerNoop({
    readFileString: (path) => {
      const values = files[path];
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
  let asked = 0;
  const probes = Layer.succeed(HostResources.HostSystemProbes, {
    realpath: (path) => Promise.resolve(path),
    statfs: (path) => {
      const [free, total] = space[path] ?? [GiB, 2 * GiB];
      return Promise.resolve({ bavail: free, blocks: total, bsize: 1 });
    },
    totalmem: () => 32 * GiB,
    freemem: () => 3 * GiB,
    loadavg: () => [0, 0, 0],
    availableParallelism: () => 4,
    // Two readings: a quarter of the time since the first was idle.
    cpus: () => {
      const busy = asked++ * 750;
      return Array.from({ length: 4 }, () => ({
        times: { user: busy, nice: 0, sys: 0, idle: 1000 + busy / 3, irq: 0 },
      }));
    },
  });
  const agents = Layer.succeed(AgentScope.AgentScope, {
    controlGroups: Effect.succeed(slice && { slice, scopes: [] }),
  });
  const config = Config.layerTest(process.cwd(), baseDir ?? { prefix: "talia-resources-" });
  const spawner = Process.ChildProcessSpawner.make(() => Effect.die("spawned"));
  const layer = HostResources.layer.pipe(
    Layer.provide(
      Layer.mergeAll(
        made,
        probes,
        agents,
        Layer.succeed(HostProcess.Platform, platform),
        Telemetry.layerTest(),
        config.pipe(Layer.provide(NodeServices.layer)),
        Layer.succeed(Process.ChildProcessSpawner.ChildProcessSpawner, {
          ...spawner,
          string: (command) => Effect.succeed(programs[command.command] ?? ""),
        }),
      ),
    ),
  );
  const run = Effect.gen(function* () {
    const resources = yield* HostResources.HostResources;
    const fiber = yield* Effect.forkChild(resources.read);
    for (let step = 0; step < 4; step++) {
      yield* Effect.promise(() => new Promise((done) => setTimeout(done, 20)));
      yield* TestClock.adjust("200 millis");
    }
    return yield* Fiber.join(fiber);
  });
  const snapshot = await Effect.runPromise(
    run.pipe(Effect.provide(layer), Effect.provide(TestClock.layer()), Effect.scoped),
  );
  const { sampledAt, diskFreeBytes, diskTotalBytes, disks, ...rest } = snapshot;
  return platform === "darwin" ? { ...rest, diskFreeBytes, diskTotalBytes, disks } : rest;
}

const recorded = { linux: [], mac: [] };
for (const [name, files] of Object.entries(linux)) {
  const slice = slices[name];
  recorded.linux.push({ name, files, slice, snapshot: await read({ platform: "linux", files, slice }) });
}
// The folders are only matched against the mounts, never made or read.
const state = NodeFS.mkdtempSync(NodePath.join(process.env.TMPDIR ?? "/tmp", "talia-mac-"));
for (const [name, programs] of Object.entries(mac)) {
  const fake = NodePath.join(state, "base");
  space[fake] = space[BASE];
  space[NodePath.join(fake, "worktrees")] = space[BASE];
  const snapshot = await read({ platform: "darwin", programs, baseDir: fake });
  recorded.mac.push({ name, programs, snapshot });
}
NodeFS.rmSync(state, { recursive: true });
NodeFS.writeFileSync(
  NodePath.join(here, "expected/resources.json"),
  `${JSON.stringify(recorded, null, 1)}\n`,
);
for (const one of [...recorded.linux, ...recorded.mac]) {
  const { cpuCount, cpuUtilization, availableMemoryBytes, totalMemoryBytes } = one.snapshot;
  console.log(one.name, cpuCount, cpuUtilization, availableMemoryBytes, totalMemoryBytes);
}
process.exit(0);
