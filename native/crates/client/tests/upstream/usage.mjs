// Writes expected/usage.json: what the redesigned web app's usage page says of made-up summaries,
// from its own code (`usageMerge.ts`, `usageFormat.ts`). Needs `. scripts/upstream-env.sh`, then
// `node usage.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const ZONE = "Europe/Madrid";
process.env.TZ = ZONE;
const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const folder = mkdtempSync(join(tmpdir(), "usage-"));
const contracts = join(folder, "node_modules/@t3tools/contracts");
mkdirSync(contracts, { recursive: true });
writeFileSync(join(contracts, "package.json"), JSON.stringify({ type: "module", exports: "./index.js" }));
writeFileSync(
  join(contracts, "index.js"),
  "export const UsageDay = { make: (day) => day };\nexport const USAGE_MERGE_COMPATIBLE_SINCE = 4;\n",
);
for (const name of ["usageFormat.ts", "usageMerge.ts"]) {
  writeFileSync(join(folder, name), read(`packages/shared/src/${name}`));
}
const format = await import(join(folder, "usageFormat.ts"));
const { mergeUsage } = await import(join(folder, "usageMerge.ts"));

// What the access question calls a login (`providerInstanceDisplay.ts`), with the names that
// `model.ts` gives the drivers.
const KINDS = {
  CODEX: "codex",
  CLAUDE: "claudeAgent",
  CURSOR: "cursor",
  GROK: "grok",
  FX: "fx",
  KIRO: "kiro",
  MUSE: "muse",
  ACP_REGISTRY: "acpRegistry",
  PI: "pi",
  OPENCODE: "opencode",
};
const table = read("packages/contracts/src/model.ts").match(/PROVIDER_DISPLAY_NAMES[^=]*= \{([\s\S]*?)\n\};/)[1];
const NAMES = Object.fromEntries(
  [...table.matchAll(/\[(?:(\w+)_DRIVER_KIND|ProviderDriverKind\.make\("(\w+)"\))\]: "([^"]+)"/g)].map(
    ([, constant, made, name]) => [made ?? KINDS[constant], name],
  ),
);
const display = read("packages/client-runtime/src/state/providerInstanceDisplay.ts");
writeFileSync(
  join(folder, "display.ts"),
  [
    `const PROVIDER_DISPLAY_NAMES = ${JSON.stringify(NAMES)};`,
    "const defaultInstanceIdForDriver = (driver) => driver;",
    display.match(/^function humanizeSlug\([\s\S]*?\n}\n/m)[0],
    display.match(/^export function resolveProviderInstanceDisplayName\([\s\S]*?\n}\n/m)[0],
  ].join("\n"),
);
const { resolveProviderInstanceDisplayName } = await import(join(folder, "display.ts"));
rmSync(folder, { recursive: true });

const print = (provider, path, more) => ({
  hostId: "host",
  provider,
  resolvedHomePath: path,
  volumeId: "1:2",
  ...more,
});
const source = (provider, path, more = {}) => ({
  fingerprint: print(provider, path, more.print),
  status: "ok",
  scannedFiles: 3,
  skippedFiles: 0,
  malformedRecords: 0,
  distinctSessions: 2,
  message: null,
  ...more.source,
});
const bucket = (day, provider, model, tokens, costUsd, more = {}) => ({
  day,
  provider,
  model,
  totals: {
    uncachedInputTokens: tokens[0],
    cachedInputTokens: tokens[1],
    cacheCreationTokens: tokens[2],
    outputTokens: tokens[3],
    reasoningTokens: tokens[4],
  },
  costUsd,
  cacheSavingsUsd: costUsd / 4,
  costSource: "modelPriced",
  records: 4,
  unpricedRecords: 0,
  sessions: 1,
  ...more,
});
const summary = (buckets, sources, more = {}) => ({
  contractVersion: 6,
  readAt: "2026-12-21T12:00:00.000Z",
  timeZone: ZONE,
  sinceDay: "2026-12-15",
  untilDay: "2026-12-21",
  buckets,
  sources,
  pricing: { status: "fresh", source: "made up", fetchedAt: null, knownModels: 3 },
  scanDurationMs: 4,
  ...more,
});

const SUMMARIES = {
  plain: summary(
    [
      bucket("2026-12-20", "claude", "claude-opus-5-5", [1200, 880000, 22000, 9100, 3000], 4.2, {
        sourcePath: "/a",
        categoryCostUsd: { input: 0.5, cacheRead: 1.5, cacheWrite: 1, output: 1.2 },
        fastCostUsd: 1,
        speedPremiumUsd: 0.4,
      }),
      bucket("2026-12-21", "claude", "claude-sonnet-5-5", [10, 500, 20, 90, 0], 0.031, {
        sourcePath: "/a",
        pricedCachedInputTokens: 100,
      }),
      bucket("2026-12-21", "codex", "gpt-6-sol", [5000, 1000, 0, 700, 200], 0, {
        costSource: "unpriced",
        unpricedRecords: 4,
      }),
      bucket("2026-12-19", "codex", "gpt-6-luna", [100, 0, 0, 10, 0], 9.005),
    ],
    [source("claude", "/a"), source("codex", "/c", { source: { distinctSessions: 5 } })],
  ),
  duplicate: summary(
    [
      bucket("2026-12-21", "claude", "m", [1, 2, 3, 4, 0], 1, { sourcePath: "/a" }),
      bucket("2026-12-21", "claude", "m", [10, 20, 30, 40, 0], 10, { sourcePath: "/b" }),
    ],
    [
      source("claude", "/a", { print: { physicalSourceId: "same" } }),
      source("claude", "/b", { print: { physicalSourceId: "same" } }),
    ],
  ),
  broken: summary(
    [bucket("2026-12-21", "claude", "m", [1, 2, 3, 4, 0], 1)],
    [
      source("claude", "/a", {
        source: {
          status: "partial",
          malformedRecords: 2,
          message:
            "One folder was not read. 2 malformed or inconsistent usage record(s) were skipped; usage may be incomplete.",
        },
      }),
      source("codex", "/c", { source: { status: "missing", message: "Not there." } }),
      source("opencode", "/o", { source: { status: "failed", message: "Could not open." } }),
    ],
  ),
  hourly: summary(
    [
      bucket("2026-10-25", "claude", "m", [1, 0, 0, 1, 0], 1, { hourStart: "2026-10-25T00:00:00.000Z" }),
      bucket("2026-10-25", "claude", "m", [2, 0, 0, 2, 0], 2, { hourStart: "2026-10-25T01:00:00.000Z" }),
    ],
    [source("claude", "/a")],
  ),
  behind: summary([], [], { contractVersion: 3 }),
};

// Several servers: each its environment, its name and its answer.
const part = (path, more = {}) => ({ source: { status: "partial", ...more.source }, print: more.print });
const at = (time) => ({ readAt: `2026-12-21T${time}:00.000Z` });
const claude = (model, cost, path = "/a", more = {}) =>
  bucket("2026-12-21", "claude", model, [1, 2, 3, 4, 0], cost, { sourcePath: path, ...more });
const TOGETHER = {
  apart: [
    ["a", "desk", summary([claude("m", 1)], [source("claude", "/a")])],
    ["b", "lap", summary([claude("m", 10, "/b"), claude("n", 2, "/b")], [source("claude", "/b", { print: { hostId: "other" } })])],
  ],
  shared: [
    ["a", "desk", summary([claude("m", 1)], [source("claude", "/a")], at("10:00"))],
    ["b", "lap", summary([claude("m", 10)], [source("claude", "/a", { source: { distinctSessions: 9 } })], at("11:00"))],
  ],
  shared_same_time: [
    ["b", "lap", summary([claude("m", 10)], [source("claude", "/a")])],
    ["a", "desk", summary([claude("m", 1)], [source("claude", "/a")])],
  ],
  better_read_wins: [
    ["a", "desk", summary([claude("m", 1)], [source("claude", "/a")], at("10:00"))],
    ["b", "lap", summary([claude("m", 10)], [source("claude", "/a", part("/a"))], at("10:00"))],
  ],
  newer_partial_adds: [
    ["a", "desk", summary([claude("m", 1)], [source("claude", "/a")], at("10:00"))],
    ["b", "lap", summary([claude("m", 10), claude("new", 3)], [source("claude", "/a", part("/a", { source: { distinctSessions: 7 } }))], at("11:00"))],
    ["c", "third", summary([claude("new", 30), claude("newer", 4)], [source("claude", "/a", part("/a"))], at("12:00"))],
  ],
  newer_partial_other_filter: [
    ["a", "desk", summary([claude("m", 1)], [source("claude", "/a")], at("10:00"))],
    ["b", "lap", summary([claude("new", 3)], [source("claude", "/a", part("/a"))], { ...at("11:00"), modelFilter: { include: ["new"] } })],
  ],
  older_partial_adds_nothing: [
    ["a", "desk", summary([claude("m", 1)], [source("claude", "/a")], at("11:00"))],
    ["b", "lap", summary([claude("new", 3)], [source("claude", "/a", part("/a"))], at("10:00"))],
  ],
  one_physical_two_paths: [
    ["a", "desk", summary([claude("m", 1)], [source("claude", "/a", { print: { physicalSourceId: "p" } })], at("11:00"))],
    ["b", "wsl", summary([claude("m", 10, "/mnt/a")], [source("claude", "/mnt/a", { print: { physicalSourceId: "p", hostId: "w" } })], at("10:00"))],
  ],
  unpathed_buckets: [
    ["a", "desk", summary([bucket("2026-12-21", "codex", "g", [1, 2, 3, 4, 0], 5)], [source("codex", "/c")], at("11:00"))],
    ["b", "lap", summary([bucket("2026-12-21", "codex", "g", [10, 2, 3, 4, 0], 7)], [source("codex", "/c")], at("10:00"))],
  ],
  one_behind: [
    ["a", "desk", summary([claude("m", 1)], [source("claude", "/a")])],
    ["b", "old", summary([claude("m", 10, "/b")], [source("claude", "/b", part("/b", { source: { message: "Half read." } }))], { contractVersion: 3 })],
    ["c", "new", summary([claude("m", 10, "/c")], [source("claude", "/c")], { contractVersion: 9 })],
    ["d", "older", summary([claude("o", 2, "/d")], [source("claude", "/d")], { contractVersion: 4 })],
  ],
};

const merged = (value) => mergedOf([{ environmentId: "e", label: "desk", summary: value }]);

const mergedOf = (environments) => {
  const usage = mergeUsage(environments, 6);
  return {
    duplicates: usage.duplicateSources,
    mismatches: usage.contractMismatches.map((one) => [one.environmentId, one.direction]),
    cost: usage.costUsd,
    tokens: usage.totalTokens,
    sessions: usage.sessions,
    unpriced: usage.costQuality.unpricedShare,
    savings: [usage.costQuality.cacheSavingsUsd, usage.costQuality.cacheSavingsStatus],
    providers: usage.providers.map((one) => [
      one.provider,
      one.costUsd,
      one.totalTokens,
      one.sessions,
      one.costShare,
      one.tokenShare,
    ]),
    models: usage.models.map((one) => [one.provider, one.model, one.costUsd, one.totalTokens, one.tokenShare]),
    daily: usage.daily.map((one) => [one.day, one.costUsd, one.totalTokens]),
    hourly: usage.hourly.map((one) => [one.hourStart, one.costUsd, one.totalTokens]),
    categories: [
      usage.categoryCost.input,
      usage.categoryCost.cacheRead,
      usage.categoryCost.cacheWrite,
      usage.categoryCost.output,
    ],
    fast: usage.speedCost.fast,
    // The page words the warning itself (`usageFormatCopy.ts`, which needs the translator).
    messages: format.usageSourceMessages(
      environments.flatMap((one) => one.summary.sources),
      (count) =>
        `${count} malformed or inconsistent usage ${count === 1 ? "record was" : "records were"} skipped; usage may be incomplete.`,
    ),
    mismatch: usage.contractMismatches[0]?.direction ?? null,
  };
};

const AMOUNTS = [
  0, 0.004, 0.005, 1.005, 2.675, 9.995, 12.3456, 999.995, 1234.5, 1234567.891, -3.5,
];
const TOKENS = [
  0, 1, 999, 999.4, 999.5, 1000, 1005, 1250, 9999, 10_000, 12_345, 99_950, 100_500, 999_499, 999_500,
  1_000_000, 1_500_000, 123_456_789, 2_000_000_000, 5e12, 7e15,
];
const SHARES = [0, 0.0001, 0.001, 0.0025, 0.005, 0.12345, 0.5, 0.99949, 0.9995, 0.99999, 1];
const NOWS = ["2026-12-21T12:34:56.789Z", "2026-10-25T01:30:00.000Z", "2026-03-30T00:10:00.000Z"];

const LOGINS = [
  ["claudeAgent", "claudeAgent", null],
  ["claudeAgent", "claudeAgent", "Claude"],
  ["claude_work", "claudeAgent", null],
  ["claude_work", "claudeAgent", "Claude"],
  ["claudeWorkAccount", "claudeAgent", ""],
  ["claude-2", "claudeAgent", "  "],
  ["spare", "claudeAgent", " My login "],
  ["codex", "codex", null],
  ["codex-2", "codex", "Codex"],
  ["cursor", "cursor", null],
  ["grok_b", "grok", null],
  ["fx2", "fx", null],
  ["someNewThing", "someNewThing", null],
  ["a.b c'd__e", "claudeAgent", null],
  ["__", "claudeAgent", null],
];

const out = {
  zone: ZONE,
  logins: LOGINS.map(([instanceId, driver, displayName]) => [
    instanceId,
    driver,
    displayName,
    resolveProviderInstanceDisplayName({ instanceId, driver, ...(displayName === null ? {} : { displayName }) }),
  ]),
  summaries: Object.fromEntries(
    Object.entries(SUMMARIES).map(([name, value]) => [name, { summary: value, usage: merged(value) }]),
  ),
  together: Object.fromEntries(
    Object.entries(TOGETHER).map(([name, all]) => [
      name,
      {
        answers: all.map(([id, label, value]) => ({ id, label, summary: value })),
        usage: mergedOf(all.map(([environmentId, label, value]) => ({ environmentId, label, summary: value }))),
      },
    ]),
  ),
  usd: AMOUNTS.map((value) => [value, format.formatUsd(value)]),
  count: AMOUNTS.map((value) => [value, format.formatCount(value)]),
  tokens: TOKENS.map((value) => [value, format.formatTokens(value)]),
  percent: SHARES.map((value) => [value, format.formatPercent(value)]),
  windows: NOWS.flatMap((now) =>
    [1, 7, 30, 90].map((days) => {
      const window = format.makeWindow(days, new Date(now), days === 1 ? "hour" : "day");
      const hours =
        window.sinceTime === undefined ? [] : format.enumerateHourStarts(window.sinceTime, window.untilTime);
      return {
        now: Date.parse(now),
        days,
        payload: window,
        periods:
          days === 1
            ? hours.map((at) => [format.formatHourShort(at, ZONE), format.formatDateTimeShort(at, ZONE)])
            : format.enumerateDays(window.sinceDay, window.untilDay).map((day) => format.formatDayShort(day)),
      };
    }),
  ),
};
writeFileSync(new URL("expected/usage.json", import.meta.url), `${JSON.stringify(out)}\n`);
