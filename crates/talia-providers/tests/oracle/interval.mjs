// Runs upstream's own periodic check (`makeManagedServerProvider`) under
// Effect's test clock, on invented answers and times, and records what it asks
// for and what it shows. Also upstream's answers to the two drivers' rules and
// to the interval of the settings:
//   . scripts/upstream-env.sh
//   node crates/talia-providers/tests/oracle/interval.mjs
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const crates = path.resolve(here, "../../..");
const upstream = process.env.TALIA_UPSTREAM;
const core = path.join(upstream, "packages/provider-core");
const load = (file) => import(pathToFileURL(path.join(core, file)).href);
const effect = (name) => load(`node_modules/effect/dist/${name}.js`);
const [Clock, Duration, Effect, Queue, Ref, Stream, TestClock] = await Promise.all(
  ["Clock", "Duration", "Effect", "Queue", "Ref", "Stream", "testing/TestClock"].map(effect),
);
const { DEFAULT_SERVER_SETTINGS } = await load("node_modules/@t3tools/contracts/src/index.ts");
const { resolveServerBackgroundActivitySettings } = await load(
  "node_modules/@t3tools/shared/src/backgroundActivitySettings.ts",
);
const ProviderHost = await load("src/server/ProviderHost.ts");
const { makeManagedServerProvider } = await load("src/server/managedProvider.ts");

// The two rules of a driver's own, taken from its source as it stands.
function rule(file, from, to) {
  const source = fs.readFileSync(path.join(upstream, file), "utf8");
  const start = source.indexOf(from);
  const end = source.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`the rule of ${file} has moved`);
  // In brackets: the source begins on a line of its own.
  const read = new Function("snapshot", `return (${source.slice(start + from.length, end)});`);
  return (snapshot) => {
    const answer = read(snapshot);
    if (typeof answer !== "boolean") throw new Error(`the rule of ${file} does not answer`);
    return answer;
  };
}
const rules = {
  opencode: rule(
    "packages/provider-opencode/src/server/driver.ts",
    "refreshOnInterval: (snapshot) =>",
    ",\n      initialSnapshot:",
  ),
  codex: rule(
    "apps/server/src/provider/CodexProvider.ts",
    "shouldRefreshCodexProviderOnInterval = (snapshot: ServerProvider): boolean =>",
    ";\n",
  ),
};

const iso = (millis) => new Date(millis).toISOString();

// Limits, written short: nothing, how much of one window is used, or why
// there are none.
function limits(short, now) {
  if (short === null || short === undefined) return undefined;
  if (typeof short === "number") {
    const window = { id: "w", kind: "session", label: "Session", usedPercent: short };
    return { checkedAt: iso(now), windows: [window] };
  }
  return { checkedAt: iso(now), windows: [], unavailable: { reason: short } };
}
const short = (read) =>
  read === undefined ? null : (read.unavailable?.reason ?? read.windows[0]?.usedPercent ?? null);

function snapshot(answer, now) {
  const usageLimits = limits(answer.limits, now);
  return {
    instanceId: "kiro",
    driver: "kiro",
    enabled: answer.enabled ?? true,
    installed: answer.installed ?? true,
    version: "1.0.0",
    status: answer.status,
    auth: { status: answer.auth },
    checkedAt: iso(now),
    models: [],
    slashCommands: [],
    skills: [],
    ...(usageLimits ? { usageLimits } : {}),
  };
}

const ready = (read) => ({ status: "ready", auth: "authenticated", limits: read ?? null });
const error = { status: "error", auth: "authenticated", limits: null };
const loading = { status: "warning", auth: "unknown", limits: null };
const signedOut = { status: "error", auth: "unauthenticated", limits: null };

const minute = 60_000;
const advance = (ms) => ({ advance: ms });
const ticks = (count) => Array.from({ length: count }, () => advance(5 * minute));
const refresh = { refresh: true };
const watching = (on) => ({ watching: on });
const interval = (ms) => ({ interval: ms });

// Each answer is used once; the last one stays.
const scenarios = [
  {
    name: "a ready agent is checked each interval while somebody looks",
    checks: [ready()],
    actions: [advance(5 * minute - 1), advance(1), ...ticks(2), watching(false), ...ticks(2), watching(true), ...ticks(1)],
  },
  {
    name: "a failed periodic check over a ready agent is looked at again before it is shown",
    checks: [ready(), error, ready(), error, error, error, ready()],
    actions: [
      advance(5 * minute),
      advance(30_000 - 1),
      advance(1),
      advance(5 * minute),
      advance(30_000),
      advance(30_000),
      advance(4.5 * minute),
      ...ticks(1),
    ],
  },
  {
    name: "a signed-out answer is shown at once",
    checks: [ready(), signedOut],
    actions: [...ticks(1), advance(30_000), advance(4.5 * minute)],
  },
  {
    name: "a failure over an agent that was not ready is shown at once",
    checks: [loading, error, loading],
    actions: [...ticks(2), advance(30_000)],
  },
  {
    name: "a refresh while the second look waits",
    checks: [ready(), error, ready(), error, ready()],
    actions: [advance(5 * minute), refresh, advance(30_000), ...ticks(1)],
  },
  {
    name: "a failed refresh is shown at once",
    checks: [ready(), error],
    actions: [refresh, ...ticks(1)],
  },
  {
    name: "the second look waits while nobody looks",
    checks: [ready(), error, error],
    actions: [...ticks(1), watching(false), advance(30_000), advance(30_000), watching(true), advance(30_000)],
  },
  {
    name: "the interval follows the settings",
    checks: [ready()],
    actions: [
      advance(2 * minute),
      interval(minute),
      advance(minute),
      advance(minute),
      interval(0),
      ...ticks(3),
      interval(10 * minute),
      ...ticks(2),
    ],
  },
  {
    name: "a switched-off agent is left alone",
    checks: [{ status: "disabled", auth: "unknown", enabled: false, installed: false }],
    actions: ticks(2),
  },
  {
    flavor: "codex",
    name: "a ready Codex is left alone",
    checks: [ready(20)],
    reads: [30],
    actions: ticks(3),
  },
  {
    flavor: "codex",
    name: "a Codex that failed is checked until it is ready",
    checks: [error, error, ready()],
    reads: [30],
    actions: ticks(4),
  },
  {
    flavor: "codex",
    name: "a signed-out Codex waits for the user",
    checks: [signedOut],
    actions: ticks(2),
  },
  {
    flavor: "codex",
    name: "limits that could not be read bring the whole check of Codex",
    checks: [ready("probeFailed"), error, ready("probeFailed"), ready(40)],
    reads: [30],
    actions: [...ticks(1), advance(30_000), ...ticks(3)],
  },
  {
    flavor: "opencode",
    name: "OpenCode on an account without Go is not asked again",
    checks: [ready("unsupported")],
    reads: [10],
    actions: ticks(12),
  },
  {
    flavor: "opencode",
    name: "OpenCode with no key of Go is not asked again",
    checks: [ready()],
    reads: [10],
    actions: ticks(3),
  },
  {
    flavor: "opencode",
    name: "OpenCode Go's windows are read again, and nothing else",
    checks: [ready(10)],
    reads: [20, "probeFailed", 30],
    actions: ticks(4),
  },
  {
    flavor: "opencode",
    name: "a failed reading of OpenCode's limits is tried again",
    checks: [ready("probeFailed")],
    reads: ["probeFailed", 20],
    actions: ticks(3),
  },
  {
    flavor: "opencode",
    name: "a Go account that lapses is read no more",
    checks: [ready(10)],
    reads: ["unsupported", 20],
    actions: ticks(3),
  },
  {
    flavor: "opencode",
    name: "an OpenCode list that loads is checked until it is ready",
    checks: [loading, loading, ready()],
    reads: [10],
    actions: ticks(4),
  },
  {
    flavor: "opencode",
    name: "an OpenCode failure that names who is signed in waits for the user",
    checks: [error],
    reads: [10],
    actions: ticks(2),
  },
];

const runScenario = (scenario) =>
  Effect.gen(function* () {
    const flavor = scenario.flavor ?? "default";
    let checks = 0;
    let reads = 0;
    let demand = true;
    const calls = [];
    const next = (list, index) => list[Math.min(index, list.length - 1)];
    const settingsOf = (ms) => ({
      ...DEFAULT_SERVER_SETTINGS,
      providerHealthRefreshInterval: Duration.millis(ms),
    });
    const settings = yield* Ref.make(DEFAULT_SERVER_SETTINGS);
    const changes = yield* Queue.unbounded();
    const host = {
      compatibility: () => Effect.undefined,
      paths: { cwd: "/x", baseDir: "/x", stateDir: "/x", providerStatusCacheDir: "/x", attachmentsDir: "/x" },
      settings: {
        get: Ref.get(settings),
        withSnapshot: (use) => Ref.get(settings).pipe(Effect.flatMap(use)),
        changes: Stream.empty,
        subscribe: Effect.succeed(Stream.fromQueue(changes)),
      },
      shouldRunBackgroundWork: () => Effect.sync(() => demand),
      resolveAttachmentPath: () => null,
      credentials: () => Effect.die("unused"),
    };
    const settle = Effect.gen(function* () {
      for (let i = 0; i < 50; i++) yield* Effect.yieldNow;
    });
    const check = Effect.gen(function* () {
      const now = yield* Clock.currentTimeMillis;
      calls.push([now, "check"]);
      return snapshot(next(scenario.checks, checks++), now);
    });
    const read = Effect.gen(function* () {
      const now = yield* Clock.currentTimeMillis;
      calls.push([now, "limits"]);
      return limits(next(scenario.reads ?? [null], reads++), now);
    });
    const own = {
      default: {},
      codex: { refreshOnInterval: rules.codex, checkUsageLimits: read },
      opencode: {
        refreshOnInterval: rules.opencode,
        checkUsageLimits: read,
        recoverUsageOnInterval: true,
        refreshUsageOnInterval: read,
      },
    }[flavor];
    const provider = yield* makeManagedServerProvider({
      resolveMaintenance: () => Effect.succeed({}),
      getSettings: Effect.succeed({}),
      streamSettings: Stream.empty,
      haveSettingsChanged: () => false,
      initialSnapshot: () =>
        Effect.succeed(snapshot({ status: "warning", auth: "unknown", installed: false }, 0)),
      checkProvider: check,
      ...own,
    }).pipe(Effect.provideService(ProviderHost.ProviderHost, host));
    yield* settle;

    const steps = [];
    const record = (action) =>
      Effect.gen(function* () {
        const shown = yield* provider.getSnapshot;
        steps.push({
          action,
          calls: calls.splice(0),
          shown: { status: shown.status, auth: shown.auth.status, limits: short(shown.usageLimits) },
        });
      });
    yield* record(null);
    for (const action of scenario.actions) {
      if (action.advance !== undefined) yield* TestClock.adjust(Duration.millis(action.advance));
      else if (action.refresh) yield* provider.refresh;
      else if (action.watching !== undefined) demand = action.watching;
      else if (action.interval !== undefined) {
        yield* Ref.set(settings, settingsOf(action.interval));
        yield* Queue.offer(changes, settingsOf(action.interval));
      }
      yield* settle;
      yield* record(action);
    }
    const { name, checks: answers, reads: readings } = scenario;
    return { name, flavor, checks: answers, reads: readings ?? [], steps };
  }).pipe(Effect.scoped, Effect.provide(TestClock.layer()));

const runs = [];
for (const scenario of scenarios) runs.push(await Effect.runPromise(runScenario(scenario)));

// The two rules on every entry there is to make of what they read.
const table = [];
for (const enabled of [true, false])
  for (const installed of [true, false])
    for (const status of ["ready", "warning", "error", "disabled"])
      for (const auth of ["unknown", "authenticated", "unauthenticated"])
        for (const read of [null, 10, "probeFailed", "unsupported"]) {
          const entry = snapshot({ enabled, installed, status, auth, limits: read }, 0);
          table.push({ entry, opencode: rules.opencode(entry), codex: rules.codex(entry) });
        }

// The interval the settings give.
const activity = (profile, rest = {}) => ({ schemaVersion: 1, profile, overrides: {}, ...rest });
const own = (ms) => ({ overrides: { providerHealthRefreshInterval: ms } });
const settingCases = [
  {},
  { providerHealthRefreshInterval: 60_000 },
  { providerHealthRefreshInterval: 0 },
  { backgroundActivity: activity("performance") },
  { backgroundActivity: activity("battery-saver"), providerHealthRefreshInterval: 1_000 },
  { backgroundActivity: activity("balanced", { baseProfile: "performance" }), providerHealthRefreshInterval: 1_000 },
  { backgroundActivity: activity("balanced", own(45_000)), providerHealthRefreshInterval: 1_000 },
  { backgroundActivity: activity("performance", own(45_000)) },
  { backgroundActivity: activity("custom", own(45_000)) },
  { backgroundActivity: activity("custom", own(0)) },
  { backgroundActivity: activity("custom", { baseProfile: "battery-saver" }) },
  { backgroundActivity: activity("custom"), providerHealthRefreshInterval: 1_000 },
].map((patch) => {
  const { backgroundActivity, providerHealthRefreshInterval } = patch;
  const durations = (overrides) =>
    Object.fromEntries(Object.entries(overrides).map(([key, ms]) => [key, Duration.millis(ms)]));
  const settings = {
    ...DEFAULT_SERVER_SETTINGS,
    ...(backgroundActivity
      ? { backgroundActivity: { ...backgroundActivity, overrides: durations(backgroundActivity.overrides) } }
      : {}),
    ...(providerHealthRefreshInterval === undefined
      ? {}
      : { providerHealthRefreshInterval: Duration.millis(providerHealthRefreshInterval) }),
  };
  const resolved = resolveServerBackgroundActivitySettings(settings);
  return { patch, millis: Duration.toMillis(resolved.providerHealthRefreshInterval) };
});

const write = (crate, value) => {
  const file = path.join(crates, crate, "tests/fixtures/interval.json");
  fs.writeFileSync(file, `${JSON.stringify(value)}\n`);
};
write("talia-providers", { scenarios: runs, rules: table, settings: settingCases });
write("talia-codex", table.map(({ entry, codex }) => ({ entry, checks: codex })));
write("talia-opencode", table.map(({ entry, opencode }) => ({ entry, checks: opencode })));
console.log(`${runs.length} scenarios, ${table.length} entries, ${settingCases.length} settings`);
