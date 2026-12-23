// Writes expected/diagnostics.json: what the redesigned web app says of figures, process names,
// process trees and background activity, from its own code. Needs `. scripts/upstream-env.sh`,
// then `node diagnostics.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const folder = mkdtempSync(join(tmpdir(), "diagnostics-"));
const stub = (name, code) => {
  const at = join(folder, "node_modules", name);
  mkdirSync(at, { recursive: true });
  writeFileSync(join(at, "package.json"), JSON.stringify({ type: "module", exports: "./index.js" }));
  writeFileSync(join(at, "index.js"), code);
};
// The translator: English, as the source has it.
stub(
  "gt-react",
  `const one = (value) => (typeof value === "string" ? value : String(Object.values(value)[0]));
   const text = (strings, values) => strings.reduce((out, part, at) =>
     out + part + (at < values.length ? one(values[at]) : ""), "");
   export const msg = (first, ...values) => {
     if (Array.isArray(first)) return text(first, values);
     if (typeof first === "string") return first;
     return (strings, ...rest) => text(strings, rest);
   };
   export const part = msg;
   export const plural = ({ count }, forms) => (count === 1 ? forms.one : forms.other);
   export const mSource = (words) => words;\n`,
);
// A duration is its milliseconds.
stub("effect", "export const x = 1;\n");

const local = (name, path, edit = (code) => code) => writeFileSync(join(folder, name), edit(read(path)));
writeFileSync(join(folder, "locale.ts"), 'export const getFormattingLocale = () => "en-US";\n');
const web = "apps/web/src";
local("formatBytes.ts", `${web}/lib/formatBytes.ts`, (code) => code.replace("../i18n/runtime", "./locale.ts"));
local("diagnostics.ts", `${web}/components/settings/DiagnosticsSettings.logic.ts`, (code) =>
  code.replace("../../lib/formatBytes", "./formatBytes.ts"),
);
local("telemetry.ts", `${web}/components/settings/ResourceTelemetryDiagnostics.logic.ts`, (code) =>
  code.replace("../../lib/formatBytes", "./formatBytes.ts").replace("../../i18n/runtime", "./locale.ts"),
);
writeFileSync(
  join(folder, "duration.ts"),
  `export const seconds = (n: number) => n * 1000;
   export const minutes = (n: number) => n * 60000;
   export const toMillis = (n: number) => n;\n`,
);
const contract = read("packages/contracts/src/settings.ts");
const constant = (name) => contract.match(new RegExp(`export const ${name}(: \\w+)? = ([^;]+);`))[2];
writeFileSync(
  join(folder, "contracts.ts"),
  `import * as Duration from "./duration.ts";
   export const DEFAULT_AUTOMATIC_GIT_FETCH_INTERVAL = ${constant("DEFAULT_AUTOMATIC_GIT_FETCH_INTERVAL")};
   export const DEFAULT_PROVIDER_HEALTH_REFRESH_INTERVAL = ${constant("DEFAULT_PROVIDER_HEALTH_REFRESH_INTERVAL")};
   export const DEFAULT_BACKGROUND_ACTIVITY_PROFILE = ${constant("DEFAULT_BACKGROUND_ACTIVITY_PROFILE")};\n`,
);
local("background.ts", "packages/shared/src/backgroundActivitySettings.ts", (code) =>
  code.replace('"@t3tools/contracts"', '"./contracts.ts"').replace('"effect/Duration"', '"./duration.ts"'),
);
const panels = read(`${web}/components/settings/SettingsPanels.logic.ts`);
const take = (name) => panels.match(new RegExp(`^export function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"))[0];
writeFileSync(
  join(folder, "panels.ts"),
  [
    'import * as Duration from "./duration.ts";',
    'import { getBackgroundActivityBaseProfile, normalizeBackgroundActivitySettings, normalizeServerBackgroundActivitySettings, resolveServerBackgroundActivitySettings } from "./background.ts";',
    take("resolveBackgroundActivityProfileOption"),
    take("backgroundActivitySharedPolicySettings"),
    take("durationToSeconds"),
    take("backgroundActivityOverrideSettings"),
  ].join("\n"),
);

const bytes = await import(join(folder, "formatBytes.ts"));
const diagnostics = await import(join(folder, "diagnostics.ts"));
const telemetry = await import(join(folder, "telemetry.ts"));
const background = await import(join(folder, "background.ts"));
const panel = await import(join(folder, "panels.ts"));
rmSync(folder, { recursive: true });

const each = (values, format) => values.map((value) => [value, format(value)]);
const SIZES = [0, 1, 500.4, 1023, 1023.6, 1024, 1536, 10239, 102400, 1048575, 1048576, 5.5e9, 2e12];
const DURATIONS = [0, 0.4, 999.4, 999.5, 1000, 1005, 1234.5, 2000, 9999, 10000, 10050, 123456];
const PERCENTS = [0, 0.05, 0.15, 0.25, 1.25, 3.14159, 12.35, 99.95, 100, 412.5];
const CPU_SECONDS = [0, 0.005, 1.005, 9.999, 10, 12.25, 59.949, 59.96, 60, 61, 90, 599.9, 600, 3599, 3600, 5400, 86400];
const MICROS = [0, 1, 999, 999.6, 1000, 1500, 999994, 999995, 1000000, 2500000];
const SECONDS = [0, 0.005, 1, 1.5, 2.675, 100.125];
const INTERVALS = [0, 250, 999, 1000, 1500, 2000, 2050, 15000];
const NAMES = [
  { command: "claude --model x" },
  { command: "/usr/bin/node server.js", name: "node" },
  { command: '"/opt/My App/bin/tool" run' },
  { command: "C:\\tools\\git.exe status" },
  { command: "   " },
  { command: "", name: "" },
  { command: "/a/very-long-program-name-that-goes-on-and-on-and-on-for-ever" },
];

const row = (pid, ppid, depth) => ({ identity: { pid, startTimeMs: pid }, ppid, depth });
const TREE = [row(1, 0, 0), row(2, 1, 1), row(3, 2, 2), row(4, 1, 1), row(5, 1, 0), row(6, 5, 1)];
const FOLDS = [[], [1], [2], [1, 5], [5], [3]];

const base = { backgroundActivity: { schemaVersion: 1, profile: "balanced", overrides: {} }, backgroundActivityProfile: "balanced", automaticGitFetchInterval: 30000, providerHealthRefreshInterval: 300000 };
const own = (backgroundActivity) => ({ ...base, backgroundActivity: { schemaVersion: 1, overrides: {}, ...backgroundActivity } });
const SETTINGS = [
  base,
  own({ profile: "performance" }),
  own({ profile: "battery-saver" }),
  own({ profile: "custom", baseProfile: "performance", overrides: { pauseWhenOnBattery: true } }),
  own({ profile: "custom", baseProfile: "balanced", overrides: { automaticGitFetchInterval: 90000, hostPowerMonitorIdleInterval: 60000 } }),
  own({ profile: "custom", baseProfile: "battery-saver", overrides: { automaticGitFetchInterval: 0 } }),
  own({ profile: "custom", overrides: {} }),
  { ...base, backgroundActivityProfile: "performance" },
  { ...base, automaticGitFetchInterval: 0 },
  { ...base, backgroundActivityProfile: "battery-saver", providerHealthRefreshInterval: 120000 },
  { ...own({ profile: "performance" }), automaticGitFetchInterval: 0 },
];
const CHANGES = [
  ["automaticGitFetchInterval", 45000],
  ["providerHealthRefreshInterval", 0],
  ["pauseWhenHostLocked", false],
  ["pauseWhenOnBattery", true],
];

const out = {
  bytes: each(SIZES, bytes.formatBytes),
  durations: each(DURATIONS, diagnostics.formatDiagnosticsDuration),
  percents: each(PERCENTS, telemetry.formatCpuPercent),
  cpuTimes: each(CPU_SECONDS, (value) => telemetry.formatCpuTime(value)),
  micros: each(MICROS, telemetry.formatDurationMicros),
  seconds: each(SECONDS, telemetry.formatDurationSeconds),
  windows: each([300000, 900000, 1800000, 3600000, 7200000], (value) => telemetry.formatHistoryWindowLabel(value)),
  sampling: each(INTERVALS, (value) => telemetry.formatSamplingStatus(value)),
  names: NAMES.map((one) => [one.command, one.name ?? null, diagnostics.formatProcessName(one), diagnostics.formatShortProcessName(one)]),
  tree: TREE.map((one) => [one.identity.pid, one.ppid, one.depth]),
  folds: FOLDS.map((folded) => [
    folded,
    telemetry
      .visibleResourceTelemetryProcesses(TREE, new Set(folded.map((pid) => `${pid}:${pid}`)))
      .map((one) => one.identity.pid),
  ]),
  background: SETTINGS.map((settings) => {
    const resolved = background.resolveServerBackgroundActivitySettings(settings);
    return {
      settings,
      resolved,
      option: panel.resolveBackgroundActivityProfileOption(settings),
      policies: ["balanced", "performance", "battery-saver"].map((profile) => [
        profile,
        panel.backgroundActivitySharedPolicySettings(settings, profile),
      ]),
      changes: CHANGES.map(([key, value]) => [
        key,
        value,
        panel.backgroundActivityOverrideSettings(settings.backgroundActivity, resolved, { [key]: value })
          .backgroundActivity,
      ]),
      // The "Reset" of the health check's interval on the page Providers, and what it shows without.
      healthReset: panel.backgroundActivityOverrideSettings(settings.backgroundActivity, resolved, {
        providerHealthRefreshInterval: undefined,
      }).backgroundActivity,
      healthDefault: panel.durationToSeconds(
        background.getBackgroundActivityPresetSettings(resolved.profile).providerHealthRefreshInterval,
      ),
    };
  }),
};
writeFileSync(new URL("expected/diagnostics.json", import.meta.url), `${JSON.stringify(out)}\n`);
