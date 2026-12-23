// What upstream's own functions make of a made-up configuration and usage
// summary, for the tests of `talia usage`. Run from the repository:
//
//   . scripts/upstream-env.sh
//   node crates/talia-cli/tests/oracle/usage.mjs
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("usage: see the top of this file");
const shared = (name) => import(path.join(upstream, "packages/shared/src", name));
const { collectHttpQuotaSources, collectLimitAccounts, remainingPercent } =
  await shared("usageLimits.ts");
const { collectLimitNotices } = await shared("usageLimitsCopy.ts");
const { CacheSavings } = await shared("usageMerge.ts");
// The notices come from upstream's message catalog, in English.
await shared("testing/i18n.ts");

const at = (hour) => `2026-02-02T${String(hour).padStart(2, "0")}:00:00.000Z`;
const window = (id, usedPercent, more = {}) => ({
  id,
  kind: "weekly",
  label: id,
  usedPercent,
  ...more,
});
const limits = (checkedAt, windows, more = {}) => ({ checkedAt, windows, ...more });
const provider = (instanceId, driver, usageLimits, more = {}, auth = {}) => ({
  instanceId,
  driver,
  enabled: true,
  installed: true,
  auth: { status: "authenticated", ...auth },
  ...(usageLimits ? { usageLimits } : {}),
  ...more,
});
const credits = (availableCount, nextCreditId) => ({
  availableCount,
  nextExpiresAt: at(20),
  ...(nextCreditId ? { nextCreditId } : {}),
});
const account = (id, driver, usageLimits, more = {}) => ({ id, driver, ...more, usageLimits });

const config = {
  environment: { environmentId: "environment-1", label: "Box", capabilities: {} },
  settings: { usageLimitSources: {} },
  providers: [
    provider(
      "claudeAgent",
      "claudeAgent",
      limits(at(9), [window("five_hour", 12.5, { resetsAt: at(14) }), window("seven_day", 99.6)]),
      {},
      { email: " Ada@Example.test ", label: "Max" },
    ),
    // The same login in a second instance, read later.
    provider(
      "claudeWork",
      "claudeAgent",
      limits(at(10), [window("five_hour", 40)], { resetCredits: credits(2) }),
      { displayName: " Work " },
      { email: "ada@example.test" },
    ),
    // Two workspaces of one login stay two rows.
    provider(
      "codex",
      "codex",
      limits(at(9), [window("primary", 0.4)]),
      {},
      { email: "bo@example.test", workspaceId: "one", label: "Plus" },
    ),
    provider(
      "codex2",
      "codex",
      limits(at(9), [window("primary", 50.5)]),
      { displayName: "Codex" },
      { email: "bo@example.test", workspaceId: "two" },
    ),
    provider("key", "codex", limits(at(9), [window("primary", 100)], { credentialFingerprint: "abc" })),
    provider("asks", "claudeAgent", limits(at(9), [], { needsUsageAccess: true })),
    provider("none", "claudeAgent", limits(at(9), [], { unavailable: { reason: "unsupported" } })),
    provider(
      "told",
      "claudeAgent",
      limits(at(9), [], { unavailable: { reason: "unsupported", message: "No limits here." } }),
    ),
    provider("failed", "pi", limits(at(9), [], { unavailable: { reason: "probeFailed" } })),
    provider("empty", "opencode", limits(at(9), []), { displayName: "Open" }),
    provider("off", "codex", limits(at(9), [window("primary", 1)]), { enabled: false }),
    provider("gone", "codex", limits(at(9), [window("primary", 1)]), { availability: "unavailable" }),
    provider("unread", "codex", undefined),
  ],
  usageLimitSources: [
    {
      id: "hub",
      kind: "cliproxy",
      label: "Hub",
      endpoint: "http://127.0.0.1:8317",
      checkedAt: at(11),
      accounts: [
        // Merges with the provider of this login, and has the newer reading.
        account("ada.json", "claudeAgent", limits(at(11), [window("five_hour", 70)], { resetCredits: credits(1, "credit-1") }), {
          email: "ada@example.test",
          plan: "Ultra",
        }),
        account("carl.JSON", "codex", limits(at(11), [window("primary", 3)])),
        account("broke.json", "codex", limits(at(11), [], { unavailable: { reason: "probeFailed", message: "Token expired." } })),
        account("dee", "codex", limits(at(11), [], { unavailable: { reason: "probeFailed" } }), {
          email: "dee@example.test",
          workspaceId: "w",
        }),
        // Fails, but its login has a row already.
        account("ada2", "claudeAgent", limits(at(11), [], { unavailable: { reason: "probeFailed" } }), {
          email: "ada@example.test",
        }),
      ],
    },
    {
      id: "far",
      kind: "cliproxy",
      label: "Far hub",
      endpoint: "https://hub.example.test/v0",
      checkedAt: at(8),
      accounts: [account("eve", "claudeAgent", limits(at(8), [window("five_hour", 1)]), { plan: "Pro" })],
    },
    { id: "down", kind: "cliproxy", label: "Down hub", checkedAt: at(8), accounts: [], error: "Could not connect." },
    { id: "other", kind: "cliproxy", label: "Other hub", checkedAt: at(8), accounts: [], unreadProviders: ["gemini", "qwen"] },
    { id: "bare", kind: "cliproxy", label: "Bare hub", checkedAt: at(8), accounts: [] },
    {
      id: "quota",
      kind: "http",
      label: "Quota",
      endpoint: "https://quota.example.test",
      checkedAt: at(7),
      accounts: [],
      quotaAccounts: [{ id: "old", label: "Old", windows: [window("day", 10)] }],
    },
    {
      id: "quota2",
      kind: "http",
      label: "Quota again",
      endpoint: "https://quota.example.test",
      checkedAt: at(9),
      accounts: [],
      quotaAccounts: [{ id: "new", label: "New", providerInstanceId: "codex", windows: [window("day", 33.5, { resetsAt: at(23) })] }],
    },
    { id: "quiet", kind: "http", label: "Quiet quota", checkedAt: at(9), accounts: [], quotaAccounts: [] },
  ],
};

// `limitsReport` and `usageReport` of `cli/usage.ts`, which does not export them.
const reportWindow = (value) => ({ ...value, remainingPercent: remainingPercent(value) });
function limitsReport(snapshot, readAt) {
  const presentations = new Map([
    [snapshot.environment.environmentId, { entry: { target: { label: snapshot.environment.label } }, serverConfig: snapshot }],
  ]);
  return {
    readAt,
    cached: true,
    accounts: collectLimitAccounts(presentations).map((entry) => ({
      id: entry.key,
      driver: entry.driver,
      displayName: entry.displayName,
      email: entry.email,
      plan: entry.plan,
      sourceLabel: entry.sourceLabel,
      limits: {
        checkedAt: entry.limits.checkedAt,
        windows: entry.limits.windows.map(reportWindow),
        ...(entry.limits.resetCredits
          ? {
              resetCredits: {
                availableCount: entry.limits.resetCredits.availableCount,
                nextExpiresAt: entry.limits.resetCredits.nextExpiresAt,
              },
            }
          : {}),
      },
    })),
    quotaSources: collectHttpQuotaSources(presentations).map((source) => ({
      id: source.id,
      label: source.label,
      checkedAt: source.checkedAt,
      accounts: source.quotaAccounts?.map((entry) => ({ ...entry, windows: entry.windows.map(reportWindow) })),
    })),
    notices: collectLimitNotices(presentations),
  };
}

function usageReport(name, summary) {
  if (name === "cost") {
    const savings = new CacheSavings();
    for (const bucket of summary.buckets) savings.add(bucket);
    return {
      ...summary,
      costKind: "api-equivalent",
      costUsd: summary.buckets.reduce((sum, bucket) => sum + bucket.costUsd, 0),
      cacheSavingsUsd: savings.amount,
      cacheSavingsStatus: savings.status,
      unpricedRecords: summary.buckets.reduce((sum, bucket) => sum + bucket.unpricedRecords, 0),
    };
  }
  const totals = {
    uncachedInputTokens: 0,
    cachedInputTokens: 0,
    cacheCreationTokens: 0,
    outputTokens: 0,
    reasoningTokens: 0,
  };
  for (const bucket of summary.buckets) {
    for (const key of Object.keys(totals)) totals[key] += bucket.totals[key];
  }
  return {
    ...summary,
    totals,
    totalTokens:
      totals.uncachedInputTokens + totals.cachedInputTokens + totals.cacheCreationTokens + totals.outputTokens,
  };
}

const bucket = (cached, more) => ({
  records: 2,
  unpricedRecords: 0,
  costUsd: 0.1,
  cacheSavingsUsd: 0.2,
  costSource: "modelPriced",
  totals: {
    uncachedInputTokens: 10,
    cachedInputTokens: cached,
    cacheCreationTokens: 3,
    outputTokens: 7,
    reasoningTokens: 2,
  },
  ...more,
});
const split = { input: 0.04, cacheRead: 0.01, cacheWrite: 0.02, output: 0.03 };
const summaries = {
  none: [],
  uncached: [bucket(0, {})],
  priced: [bucket(5, { pricedCachedInputTokens: 5 }), bucket(5, { categoryCostUsd: split }), bucket(1, {})],
  partly: [bucket(5, { pricedCachedInputTokens: 4 }), bucket(5, { unpricedRecords: 1, cacheSavingsUsd: 0 })],
  unknown: [bucket(5, { unpricedRecords: 2, cacheSavingsUsd: 0, costUsd: 0 })],
  unsplit: [bucket(5, { cacheSavingsUsd: 0, categoryCostUsd: split, costUsd: 0.5 })],
};

const here = path.dirname(fileURLToPath(import.meta.url));
const write = (name, value) =>
  fs.writeFileSync(path.join(here, "..", "fixtures", name), `${JSON.stringify(value)}\n`);
const readAt = "2026-02-02T12:00:00.000Z";
write("limits.json", { config, readAt, report: JSON.stringify(limitsReport(config, readAt)) });
write(
  "usage.json",
  Object.entries(summaries).map(([name, buckets]) => {
    const summary = { sinceDay: "2026-02-02", buckets };
    return {
      name,
      summary,
      tokens: JSON.stringify(usageReport("tokens", summary)),
      cost: JSON.stringify(usageReport("cost", summary)),
    };
  }),
);
