// Runs upstream's automatic update over the scenarios of auto-scenarios.json,
// with a made-up registry and runner, and its look for other servers' work over
// made-up lock folders, and records both into expected-auto.json.
//
//   . scripts/upstream-env.sh
//   node crates/talia-maintenance/tests/upstream/make-auto.mjs
import * as NodeFS from "node:fs";
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh");
const server = NodePath.join(upstream, "apps/server");
const require = NodeModule.createRequire(NodePath.join(server, "package.json"));
const load = (path) => import(NodeURL.pathToFileURL(path).href);
const dependency = (name) => load(require.resolve(name));
const source = (path) => load(NodePath.join(server, "src", path));
const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const read = (name) => JSON.parse(NodeFS.readFileSync(NodePath.join(here, name), "utf8"));

const Effect = await dependency("effect/Effect");
const Clock = await dependency("effect/Clock");
const SqlClient = await dependency("effect/sql/SqlClient");
const NodeServices = await dependency("@effect/platform-node/NodeServices");
const Settings = await source("serverSettings.ts");
const Registry = await source("provider/ProviderRegistry.ts");
const Runner = await source("provider/providerMaintenanceRunner.ts");
const Coordinator = await source("provider/providerMaintenanceCommandCoordinator.ts");
const AutoUpdate = await source("provider/ProviderAutoUpdate.ts");

/** The snapshot of one of a scenario's instances, with what a sweep reads. */
const snapshot = (instance) => ({
  instanceId: instance.id,
  driver: "codex",
  enabled: instance.enabled ?? true,
  versionAdvisory: {
    status: instance.status ?? "behind_latest",
    canUpdate: instance.canUpdate ?? true,
    latestVersion: instance.latest === undefined ? "1.0.0" : instance.latest,
  },
  ...(instance.compatibility
    ? { compatibilityAdvisory: { latestVersionStatus: instance.compatibility } }
    : {}),
});

async function scenario({ name, instances, steps }) {
  const settings = { autoUpdateProviders: true, enableProviderUpdateChecks: true };
  const state = { work: false, machine: false, now: 0, ended: 0 };
  const list = instances.map((instance) => ({ ...instance }));
  const snapshots = new Map();
  const shown = () =>
    list.map((instance) => ({ ...snapshot(instance), ...snapshots.get(instance.id) }));
  const installationOf = (id) => list.find((instance) => instance.id === id).installation;
  const seen = new Map();
  const results = [];
  for (const step of steps) {
    Object.assign(settings, step.settings);
    if (step.work !== undefined) state.work = step.work;
    if (step.machine !== undefined) state.machine = step.machine;
    if (step.advance) state.now += step.advance;
    for (const [id, change] of Object.entries(step.instances ?? {})) {
      Object.assign(
        list.find((instance) => instance.id === id),
        change,
      );
    }
    if (!step.sweep) continue;
    const log = [];
    let asked = 0;
    const machineBusy = Effect.sync(() => {
      asked += 1;
      return state.machine || (step.busyFrom !== undefined && asked >= step.busyFrom);
    });
    const registry = {
      refresh: () => Effect.sync(() => (log.push("refresh"), shown())),
      getProviders: Effect.sync(shown),
      getProviderMaintenanceCapabilitiesForInstance: (id) =>
        Effect.sync(() => {
          const lockKey = installationOf(id);
          return lockKey
            ? { update: { lockKey, executable: "npm", args: ["install"] } }
            : { update: null };
        }),
    };
    const runner = {
      updateProvider: (target) =>
        Effect.sync(() => {
          log.push(`update ${target.instanceId} ${shown().find((p) => p.instanceId === target.instanceId).versionAdvisory.latestVersion}`);
          if (step.drop?.includes(target.instanceId)) return;
          state.ended += 1;
          const installation = installationOf(target.instanceId);
          for (const instance of list) {
            if (instance.id !== target.instanceId && (!installation || instance.installation !== installation))
              continue;
            snapshots.set(instance.id, { updateState: { finishedAt: `end-${state.ended}` } });
          }
        }),
    };
    await Effect.runPromise(
      AutoUpdate.sweep(machineBusy, seen).pipe(
        Effect.provideService(Settings.ServerSettingsService, {
          getSettings: Effect.sync(() => ({ ...settings })),
        }),
        // The one question the sweep asks the database: whether there is work.
        Effect.provideService(SqlClient.SqlClient, () =>
          Effect.sync(() => [{ active: state.work ? 1 : 0 }]),
        ),
        Effect.provideService(Registry.ProviderRegistry, registry),
        Effect.provideService(Runner.ProviderMaintenanceRunner, runner),
        Effect.provideService(Clock.Clock, {
          currentTimeMillisUnsafe: () => state.now,
          currentTimeMillis: Effect.sync(() => state.now),
          currentTimeNanosUnsafe: () => BigInt(state.now) * 1_000_000n,
          currentTimeNanos: Effect.sync(() => BigInt(state.now) * 1_000_000n),
          sleep: () => Effect.void,
        }),
      ),
    );
    results.push(log);
  }
  return { name, results };
}

// Lock folders as other servers leave them. `age` is in seconds.
const layouts = [
  { name: "no folder", entries: null },
  { name: "nothing in it", entries: [] },
  { name: "an update's lock", entries: [{ name: "0123456789abcdef.lock", age: 0 }] },
  { name: "a lease", entries: [{ name: "work-a.lock", age: 0 }] },
  { name: "a lease nobody renews", entries: [{ name: "work-a.lock", age: 120 }] },
  {
    name: "a dead lease beside a live one",
    entries: [
      { name: "work-a.lock", age: 120 },
      { name: "work-b.lock", age: 30 },
    ],
  },
  { name: "a name without the ending", entries: [{ name: "work-a", age: 0 }] },
  { name: "a lease that is a file", entries: [{ name: "work-a.lock", age: 0, file: true }] },
  { name: "a folder that is a file", entries: "file" },
];

async function machine({ name, entries }) {
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-auto-"));
  try {
    const locks = NodePath.join(root, "locks");
    if (entries === "file") NodeFS.writeFileSync(locks, "");
    else if (entries) {
      NodeFS.mkdirSync(locks);
      for (const entry of entries) {
        const path = NodePath.join(locks, entry.name);
        if (entry.file) NodeFS.writeFileSync(path, "");
        else NodeFS.mkdirSync(path);
        const at = new Date(Date.now() - entry.age * 1000);
        NodeFS.utimesSync(path, at, at);
      }
    }
    const work = await Effect.runPromise(
      Coordinator.machineHasWork(locks).pipe(Effect.provide(NodeServices.layer)),
    );
    return { name, entries, work };
  } finally {
    NodeFS.rmSync(root, { recursive: true, force: true });
  }
}

const sweeps = [];
for (const each of read("auto-scenarios.json")) sweeps.push(await scenario(each));
const folders = [];
for (const each of layouts) folders.push(await machine(each));
NodeFS.writeFileSync(
  NodePath.join(here, "expected-auto.json"),
  `${JSON.stringify({ sweeps, folders }, null, 1)}\n`,
);
