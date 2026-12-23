// Writes expected/spread.json: what the redesigned web app's own code answers for made-up machines
// and providers (`chooseLoadBalancedEnvironment`, `resolveReportedProviderEnabled`,
// `loadPreferenceForWeight`, `loadBalancingSendWarning`'s words).
// Needs `. scripts/upstream-env.sh`, then `node spread.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 26,
  });

// One top-level declaration: from its line to the first closing sign in the first column.
const declaration = (text, start) => {
  const lines = text.split("\n");
  const from = lines.findIndex((line) => line.replace(/^export /, "").startsWith(start));
  if (from < 0) throw new Error(`no ${start}`);
  if (lines[from].endsWith(";")) return lines[from];
  let to = from + 1;
  while (!/^[}\])](?!.*[{[(]$)/.test(lines[to])) to += 1;
  return lines.slice(from, to + 1).join("\n");
};

const settings = source("packages/contracts/src/settings.ts");
const balancing = source("apps/web/src/components/settings/LoadBalancingSettings.tsx");
const start = settings.indexOf("export const providerInstanceConfigEnabledFlag");
const last = settings.indexOf("export const resolveReportedProviderEnabled");
const code = [
  "const ProviderInstanceId = { make: (value) => value };",
  "const ProviderDriverKind = { make: (value) => value };",
  settings.slice(start, settings.indexOf("\n};\n", last) + 3),
  declaration(balancing, "function loadPreferenceForWeight"),
  source("packages/client-runtime/src/load-balancing.ts"),
  "export { loadPreferenceForWeight };",
].join("\n");

const scratch = mkdtempSync(join(tmpdir(), "talia-spread-"));
const file = join(scratch, "logic.ts");
writeFileSync(file, code.replace(/^import .*$/gm, ""));
const upstream = await import(file);
rmSync(scratch, { recursive: true });

// Its own generator, so that the cases are the same each time.
let seed = 78;
const random = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
const one = (list) => list[Math.floor(random() * list.length)];

const NOW = 1_000_000;
const machine = (name) => ({
  environmentId: name,
  weight: one([0, 1, 25, 50, 50, 50, 100]),
  alwaysOn: one([true, false, undefined, undefined]),
  receivedAt: one([NOW, NOW - 14_999, NOW - 15_000, NOW - 15_001, NOW + 5_000, NOW + 5_001]),
  resources:
    random() < 0.1
      ? null
      : {
          sampledAt: 5,
          cpuUtilization: one([null, 0, 0.2, 0.5, 0.949, 0.95, 1]),
          cpuCount: one([0, 2, 8, 8, 32]),
          totalMemoryBytes: one([0, 1000, 1000, 1000]),
          availableMemoryBytes: one([0, 50, 51, 300, 900]),
        },
});
const choices = Array.from({ length: 300 }, () => {
  const candidates = Array.from({ length: one([1, 2, 3, 4]) }, (_, at) => machine(`m${at}`));
  return { candidates, chosen: upstream.chooseLoadBalancedEnvironment(candidates, NOW) };
});

const provider = () => ({
  instanceId: one(["codex", "claudeAgent", "cursor", "mine", "grok"]),
  driver: one(["codex", "claudeAgent", "cursor", "grok"]),
  enabled: one([true, true, false]),
  installed: one([true, true, false]),
  availability: one([undefined, "available", "unavailable"]),
  auth: { status: one(["authenticated", "unauthenticated", "unknown"]) },
});
const instance = () => {
  const value = { driver: one(["codex", "claudeAgent", "cursor", "grok", "pi"]) };
  const enabled = one([undefined, true, false]);
  if (enabled !== undefined) value.enabled = enabled;
  const config = one([undefined, {}, { enabled: true }, { enabled: false }, "text"]);
  if (config !== undefined) value.config = config;
  return value;
};
const enabled = Array.from({ length: 400 }, () => {
  const reported = provider();
  const settings = { providerInstances: {}, projectSettingsOverrides: {} };
  if (random() < 0.6) settings.providerInstances[reported.instanceId] = instance();
  if (random() < 0.3) {
    settings.projectSettingsOverrides.p = {
      providerInstances: { [reported.instanceId]: { enabled: one([true, false]) } },
    };
  }
  return {
    provider: reported,
    settings,
    enabled: upstream.resolveReportedProviderEnabled(settings, "p", reported),
  };
});

const preferences = [0, 1, 24, 25, 49, 50, 51, 99, 100].map((weight) => [
  weight,
  upstream.loadPreferenceForWeight(weight),
]);

const words = source("apps/web/src/components/chat/composerSend.logic.ts");
const from = words.indexOf("export function loadBalancingSendWarning");
const said = [...words.slice(from, words.indexOf("\n}\n", from)).matchAll(/msg\(\s*"([^"]+)"/g)];

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/spread.json", import.meta.url),
  `${JSON.stringify({ now: NOW, choices, enabled, preferences, warnings: said.map((m) => m[1]) })}\n`,
);
