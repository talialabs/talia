// Writes expected/host-pressure.json: which warnings the redesigned web app shows for a machine
// that is short of something, in what words, and what "Dismiss notice" hides, from its own code.
// Needs `. scripts/upstream-env.sh`, then `node host-pressure.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

process.env.TZ = "UTC";
const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });
const pick = (source, pattern) => {
  const found = source.match(new RegExp(pattern, "m"));
  if (!found) throw new Error(`not in upstream: ${pattern}`);
  return found[0].replace(/^export /, "");
};
const func = (source, name) => pick(source, `^(export )?function ${name}\\([\\s\\S]*?\\n}\\n`);

const contract = read("packages/contracts/src/resourceTelemetry.ts");
const rules = read("packages/client-runtime/src/hostPressureDismissals.ts");
const bytes = read("apps/web/src/lib/formatBytes.ts");

const code = [
  // The messages as their English words.
  `const msg = (words, ...values) => typeof words === "string" ? words
     : words.reduce((all, part, at) => all + part + (at < values.length ? String(Object.values(values[at])[0]) : ""), "");`,
  `const getFormattingLocale = () => "en-US"; const formats = new Map();`,
  ...["formatFixed", "roundScaled", "formatBytes"].map((name) => func(bytes, name)),
  pick(contract, "^export const HOST_PRESSURE_KINDS = [^\\n]*\\n"),
  pick(contract, "^const HOST_PRESSURE_RANK = [^\\n]*\\n"),
  ...["severeHostPressureKinds", "hostPressureRanking", "hostPressureWarningKinds"].map((name) => func(contract, name)),
  pick(rules, "^const HOUR_MS = [^\\n]*\\n"),
  pick(rules, "^const episodeOf = [\\s\\S]*?;\\n"),
  ...[
    "hostPressureSummary",
    "hostPressureTitle",
    "hostPressureExplanation",
    "macOSMemoryMessage",
    "shownHostPressureKinds",
    "canHideHostPressureUntilClear",
    "tomorrowMorning",
    "hideHostPressure",
  ].map((name) => func(rules, name)),
  `export { formatBytes, hostPressureRanking, hostPressureWarningKinds, hostPressureSummary, hostPressureTitle,
     hostPressureExplanation, shownHostPressureKinds, canHideHostPressureUntilClear, hideHostPressure };`,
].join("\n");

const calm = { memory: "none", cpu: "none", io: "none", disk: "none", diskFreeBytes: null, heaviestAgents: [] };
const PRESSURES = {
  calm,
  elevated: { ...calm, memory: "elevated", cpu: "elevated", severeSince: {} },
  overloaded: { ...calm, cpu: "severe", severeSince: { cpu: 1000 } },
  all: {
    ...calm,
    memory: "severe",
    cpu: "severe",
    io: "severe",
    disk: "severe",
    diskFreeBytes: 1_610_612_736,
    severeSince: { memory: 10, cpu: 20, io: 30, disk: 40 },
  },
  old: { ...calm, disk: "severe", io: "severe" },
  macQuiet: { ...calm, memory: "severe", cpu: "severe", macOSMemory: null, severeSince: { cpu: 5 } },
  macWarns: { ...calm, memory: "elevated", macOSMemory: { since: 77, agentBytes: 3_221_225_472 }, severeSince: {} },
  macUnknown: { ...calm, memory: "elevated", disk: "severe", macOSMemory: { since: 78, agentBytes: null }, severeSince: { disk: 9 } },
};

const dir = mkdtempSync(join(tmpdir(), "host-pressure-"));
try {
  writeFileSync(join(dir, "rules.ts"), code);
  const up = await import(join(dir, "rules.ts"));
  const pressures = Object.entries(PRESSURES).map(([name, pressure]) => {
    const kinds = up.hostPressureWarningKinds(pressure);
    return {
      name,
      pressure,
      kinds,
      byMemory: up.hostPressureRanking(pressure) === "memory",
      titles: kinds.map((kind) => up.hostPressureTitle(kind, "Ridge")),
      bare: kinds.map((kind) => up.hostPressureTitle(kind, null)),
      explanations: kinds.map((kind) => up.hostPressureExplanation(kind, pressure, up.formatBytes)),
      general: kinds.map((kind) => up.hostPressureExplanation(kind, null, up.formatBytes)),
      untilClear: up.canHideHostPressureUntilClear([{ environmentId: "a", pressure }]),
    };
  });
  const summaries = [["cpu", "cpu"], ["memory", "memory"], ["disk", "disk", "disk"], ["io", "io"], ["cpu", "disk"]].map(
    (firsts) => ({ firsts, words: up.hostPressureSummary(firsts.map((kind) => ({ kinds: [kind] }))) }),
  );
  // Hidden at 15:30 on a day, looked at later.
  const at = Date.UTC(2026, 0, 14, 15, 30);
  const later = [0, 59 * 60_000, 61 * 60_000, 17 * 3_600_000, 18 * 3_600_000];
  const hidden = ["untilClear", "hour", "tomorrow"].flatMap((hide) =>
    ["overloaded", "all", "old", "macWarns"].map((name) => {
      const pressure = PRESSURES[name];
      const kinds = up.hostPressureWarningKinds(pressure);
      const dismissals = up.hideHostPressure([], [{ environmentId: "a", pressure, kinds }], hide, at);
      // The same trouble, and one that began anew.
      const anew = {
        ...pressure,
        severeSince: pressure.severeSince && Object.fromEntries(Object.keys(pressure.severeSince).map((k) => [k, 5000])),
        ...(pressure.macOSMemory ? { macOSMemory: { ...pressure.macOSMemory, since: 5000 } } : {}),
      };
      return {
        name,
        hide,
        at,
        dismissals,
        looks: later.map((after) => ({
          after,
          same: up.shownHostPressureKinds(dismissals, { environmentId: "a", pressure }, at + after),
          anew: up.shownHostPressureKinds(dismissals, { environmentId: "a", pressure: anew }, at + after),
          other: up.shownHostPressureKinds(dismissals, { environmentId: "b", pressure }, at + after),
        })),
      };
    }),
  );
  mkdirSync(new URL("expected", import.meta.url), { recursive: true });
  writeFileSync(
    new URL("expected/host-pressure.json", import.meta.url),
    `${JSON.stringify({ pressures, summaries, hidden }, null, 1)}\n`,
  );
} finally {
  rmSync(dir, { recursive: true });
}
