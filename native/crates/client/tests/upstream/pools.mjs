// Writes expected/pools.json: what the redesigned web app's Limits tab says of made-up providers and
// usage limit sources, from its own code (`usageLimits.ts`, `usageLimitsCopy.ts`). Needs
// `. scripts/upstream-env.sh`, then `node pools.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const NOW = 1_797_854_400_000;
const at = (minutes) => new Date(NOW + minutes * 60_000).toISOString();
const window = (id, kind, label, usedPercent, resets, minutes) => ({
  id,
  kind,
  label,
  usedPercent,
  ...(resets === undefined ? {} : { resetsAt: at(resets) }),
  ...(minutes === undefined ? {} : { windowDurationMins: minutes }),
});
const session = (used, resets = 180) => window("five_hour", "session", "Session", used, resets, 300);
const week = (used, resets = 4000) => window("seven_day", "weekly", "Weekly", used, resets, 10_080);
const primary = (used, resets = 120) => window("primary", "session", "Session", used, resets, 300);
const secondary = (used, resets = 5000) => window("secondary", "weekly", "Weekly", used, resets, 10_080);
const limits = (windows, more = {}) => ({ checkedAt: at(-1), windows, ...more });
const provider = (instanceId, driver, windows, more = {}) => ({
  instanceId,
  driver,
  enabled: true,
  installed: true,
  status: "ready",
  models: [],
  auth: { status: "authenticated", email: `${instanceId.toLowerCase()}@example.com`, ...more.auth },
  usageLimits: limits(windows, more.limits),
  ...more.provider,
});
const claude = (windows, more) => provider("claudeAgent", "claudeAgent", windows, more);
const codex = (windows, more) => provider("codex", "codex", windows, more);
const hub = (more) => ({ id: "hub", kind: "cliproxy", label: "Hub", checkedAt: at(-1), accounts: [], ...more });
const hubAccount = (id, driver, windows, more = {}) => ({
  id,
  driver,
  ...more.account,
  usageLimits: limits(windows, more.limits),
});

const CASES = {
  plain: [[claude([session(12), week(40)]), codex([primary(64), secondary(8)])]],
  two_plans: [
    [
      claude([session(90), week(20)], { auth: { label: "Max" }, provider: { displayName: "Work" } }),
      provider("Second", "claudeAgent", [session(10, 90), week(60, 2000)], { auth: { label: "Pro" } }),
      codex([primary(100, 60)], { auth: { label: "ChatGPT Plus Subscription" } }),
      provider("codex2", "codex", [primary(70, 240)], { auth: { label: "ChatGPT Pro 200 Subscription" } }),
    ],
  ],
  week_spent: [
    [
      claude([session(10, 100), week(100, 3000)]),
      provider("second", "claudeAgent", [session(100, 40), week(100, 20)]),
      codex([primary(20, 250), secondary(100, 100)]),
    ],
  ],
  same_account_twice: [
    [
      claude([session(10), week(10)], { auth: { email: "one@example.com" }, limits: { checkedAt: at(-30) } }),
      provider("second", "claudeAgent", [session(55)], {
        auth: { email: "One@Example.com", label: "Max" },
        provider: { displayName: "Spare" },
        limits: { resetCredits: { availableCount: 2 } },
      }),
    ],
  ],
  workspaces: [
    [
      codex([primary(10)], { auth: { email: "one@example.com", workspaceId: "a" } }),
      provider("codex2", "codex", [primary(30)], { auth: { email: "one@example.com", workspaceId: "b" } }),
    ],
  ],
  hub_accounts: [
    [claude([session(20)], { auth: { email: "one@example.com" } })],
    [
      hub({
        accounts: [
          hubAccount("one.json", "claudeAgent", [session(80)], { account: { email: "one@example.com", plan: "Max" } }),
          hubAccount("Team.JSON", "codex", [primary(5)], {}),
          hubAccount("broken.json", "codex", [], { limits: { unavailable: { reason: "probeFailed" } } }),
          hubAccount("credit.json", "codex", [primary(45)], {
            account: { email: "credit@example.com" },
            limits: { resetCredits: { availableCount: 1, nextCreditId: "c" } },
          }),
        ],
      }),
      hub({ id: "bad", label: "Other hub", error: "The hub did not answer." }),
      hub({ id: "skipped", label: "Third hub", unreadProviders: ["gemini", "qwen"] }),
      hub({ id: "empty", label: "Fourth hub" }),
    ],
  ],
  quota: [
    [claude([session(20)])],
    [
      hub({
        id: "s",
        kind: "http",
        label: "Proxy",
        quotaAccounts: [{ id: "q", label: "Team", providerInstanceId: "claudeAgent", windows: [week(65), session(2, 30)] }],
      }),
    ],
  ],
  external: [
    [
      codex([], {
        limits: {
          externalUsage: { label: "ChatGPT usage", url: "https://chatgpt.com/#settings/Usage" },
          unavailable: { reason: "unsupported", message: "This connection has no limits here." },
        },
      }),
      provider("codex2", "codex", [], {
        provider: { displayName: "Other" },
        limits: { externalUsage: { label: "ChatGPT usage", url: "https://chatgpt.com/#settings/Usage" } },
      }),
      claude([session(20)], { limits: { externalUsage: { label: "Claude usage", url: "https://example.com/u" } } }),
    ],
  ],
  notices: [
    [
      claude([], { limits: { unavailable: { reason: "unsupported" } } }),
      provider("a", "claudeAgent", [], { limits: { unavailable: { reason: "unsupported", message: "An API key has none." } } }),
      provider("b", "claudeAgent", [], { limits: { unavailable: { reason: "probeFailed" } } }),
      provider("c", "codex", []),
      provider("d", "codex", [], { limits: { needsUsageAccess: true }, provider: { displayName: "Mine" } }),
      provider("e", "codex", [primary(1)], { provider: { enabled: false } }),
      provider("f", "codex", [primary(1)], { provider: { installed: false } }),
      provider("g", "codex", [primary(1)], { provider: { availability: "unavailable" } }),
    ],
  ],
  cursor: [
    [
      provider("cursor", "cursor", [
        window("apiPercentUsed", "monthly", "API", 10, 9000, 43_200),
        window("totalPercentUsed", "monthly", "Total", 30, 9000, 43_200),
        window("autoPercentUsed", "monthly", "Auto", 40, 9000, 43_200),
      ]),
    ],
  ],
  cursor_total_twice: [
    [
      provider("cursor", "cursor", [
        window("totalPercentUsed", "monthly", "Total", 30, 9000),
        window("autoPercentUsed", "monthly", "Auto", 30, 9000),
      ], { limits: { zeroSpendCap: true } }),
      provider("cursor2", "cursor", [], { limits: { zeroSpendCap: true } }),
    ],
  ],
  antigravity: [
    [
      provider("antigravity", "antigravity", [
        window("3p-weekly", "weekly", "Claude and GPT weekly", 5, 9000),
        window("gemini-weekly", "weekly", "Weekly", 15, 9000),
        window("3p-session", "session", "Claude and GPT session", 25, 200),
        window("gemini-session", "session", "Session", 35, 200),
      ]),
    ],
  ],
  edges: [
    [
      claude([session(50, 0), week(99.5, 0.5), window("other", "other", "Extra", 33.5)]),
    ],
  ],
};

// Several environments: each its id, its name, its providers (null: no configuration yet) and its
// sources.
const quotaHub = (id, more) =>
  hub({
    id,
    kind: "http",
    label: "Proxy",
    quotaAccounts: [{ id: "q", label: "Team", providerInstanceId: "claudeAgent", windows: [week(65)] }],
    ...more,
  });
const external = { externalUsage: { label: "ChatGPT usage", url: "https://chatgpt.com/#settings/Usage" } };
const TOGETHER = {
  one_login_on_two: [
    ["b", "Laptop", [claude([session(10)], { auth: { email: "one@example.com" }, limits: { checkedAt: at(-30) } })]],
    ["a", "Desk", [claude([session(55)], { auth: { email: "one@example.com", label: "Max" }, limits: { resetCredits: { availableCount: 2 } } }), codex([primary(20)])]],
  ],
  same_instance_ids: [
    ["a", "Desk", [provider("codex", "codex", [primary(10)], { auth: { email: undefined } })]],
    ["b", "Laptop", [provider("codex", "codex", [primary(90)], { auth: { email: undefined } })]],
    ["c", "Cold", null],
  ],
  only_one_answered: [
    ["a", "Desk", [claude([session(10)])], [hub({ accounts: [hubAccount("x.json", "codex", [primary(40)])] })]],
    ["b", "Laptop", null],
  ],
  workspaces_across: [
    ["a", "Desk", [codex([primary(10)], { auth: { email: "one@example.com", workspaceId: "w" } })]],
    ["b", "Laptop", [codex([primary(30)], { auth: { email: "one@example.com" } })]],
  ],
  local_hubs_are_apart: [
    ["a", "Desk", [], [hub({ endpoint: "http://127.0.0.1:8317/", accounts: [hubAccount("x.json", "codex", [primary(40)])] })]],
    ["b", "Laptop", [], [hub({ endpoint: "http://localhost:8317", accounts: [hubAccount("x.json", "codex", [primary(70)])] })]],
    ["c", "Third", [], [hub({ endpoint: "http://[::1]:8317", accounts: [hubAccount("x.json", "codex", [primary(5)])] })]],
    ["d", "Fourth", [], [hub({ endpoint: "http://api.localhost.", accounts: [hubAccount("x.json", "codex", [primary(6)])] })]],
    ["e", "Fifth", [], [hub({ accounts: [hubAccount("x.json", "codex", [primary(8)])] })]],
  ],
  a_far_hub_is_one: [
    ["a", "Desk", [], [hub({ endpoint: "https://hub.example.com/v0", accounts: [hubAccount("x.json", "codex", [primary(40)])] })]],
    ["b", "Laptop", [], [hub({ endpoint: "https://hub.example.com/v0", accounts: [hubAccount("x.json", "codex", [primary(70)], { limits: { checkedAt: at(-0.5) } })] })]],
  ],
  quotas_shared_and_not: [
    ["a", "Desk", [], [quotaHub("s", { endpoint: "https://p.example.com", checkedAt: at(-9) }), quotaHub("own")]],
    ["b", "Laptop", [], [quotaHub("s", { endpoint: "https://p.example.com" })]],
  ],
  links_and_notices: [
    ["a", "Desk", [codex([], { limits: { ...external, unavailable: { reason: "unsupported", message: "No limits here." } } }), provider("b", "claudeAgent", [], { limits: { unavailable: { reason: "probeFailed" } } })], [hub({ id: "bad", label: "Hub", error: "No answer." })]],
    ["b", "Laptop", [codex([], { limits: external }), provider("b", "claudeAgent", [], { limits: { unavailable: { reason: "probeFailed" } } })], [hub({ id: "empty", label: "Empty" }), hub({ id: "s", label: "Skip", unreadProviders: ["gemini"] })]],
  ],
  a_failure_shown_elsewhere: [
    ["a", "Desk", [], [hub({ accounts: [hubAccount("x.json", "codex", [], { account: { email: "one@example.com" }, limits: { unavailable: { reason: "probeFailed" } } })] })]],
    ["b", "Laptop", [codex([primary(30)], { auth: { email: "one@example.com" } })]],
    ["c", "Third", [], [hub({ accounts: [hubAccount("z.json", "codex", [], { account: { email: "two@example.com" }, limits: { unavailable: { reason: "probeFailed" } } })] })]],
  ],
};

const dir = mkdtempSync(join(tmpdir(), "pools-"));
try {
  const put = (name, text) => writeFileSync(join(dir, name), text);
  const local = (text) =>
    text
      .replaceAll('"@t3tools/contracts"', '"./contracts.ts"')
      .replaceAll('"@t3tools/shared/usageLimits"', '"./usageLimits.ts"')
      .replaceAll('"gt-i18n"', '"./gt.ts"')
      .replaceAll('"effect/DateTime"', '"./date-time.ts"');
  for (const name of ["usageLimits", "usageLimitsCopy", "hostClassification"]) {
    put(`${name}.ts`, local(read(`packages/shared/src/${name}.ts`)));
  }
  put(
    "contracts.ts",
    `export const PROVIDER_DISPLAY_NAMES = ${JSON.stringify({
      antigravity: "Antigravity",
      codex: "Codex",
      claudeAgent: "Claude",
      cursor: "Grok Build",
    })};
export const isProviderAvailable = (snapshot) => snapshot.availability !== "unavailable";
export const resolveProjectProviderInstanceEnabled = () => true;
export const EnvironmentId = { make: (id) => id };
`,
  );
  put("date-time.ts", "export const makeUnsafe = (at) => at;\nexport const formatIso = (at) => new Date(at).toISOString();\n");
  put(
    "gt.ts",
    `const say = (strings, ...values) =>
  typeof strings === "string"
    ? strings
    : strings.reduce((text, part, index) => text + part + (index < values.length ? Object.values(values[index])[0] : ""), "");
export const msg = (first, ...rest) =>
  typeof first === "object" && !Array.isArray(first) ? say : say(first, ...rest);
export const mSource = (message) => message;
export const plural = () => "";
export const part = () => "";
`,
  );
  const page = read("apps/web/src/components/usage/UsageLimitsPooled.tsx");
  const initials = page.match(/^export function accountInitials\([\s\S]*?\n}\n/m)[0];
  put("initials.ts", initials);

  const shared = await import(join(dir, "usageLimits.ts"));
  const copy = await import(join(dir, "usageLimitsCopy.ts"));
  const { accountInitials } = await import(join(dir, "initials.ts"));

  // What the components of `UsageLimitsPooled` put on the page, their steps in their order.
  const spoken = (member) => {
    const account = member.account;
    const remaining = shared.remainingPercent(member.window);
    const timeLeft = shared.paceRemainingPercent(member.window, NOW);
    const credits = account.limits.resetCredits?.availableCount ?? 0;
    const name = account.displayName ?? (account.email ? accountInitials(account.email) : account.driver);
    return [
      `${name}: ${remaining}% left`,
      copy.formatResetsIn(member.window, NOW),
      timeLeft === null ? null : `${timeLeft}% of the window left`,
      credits ? `${credits} reset ${credits === 1 ? "credit" : "credits"} banked` : null,
    ]
      .filter(Boolean)
      .join(", ");
  };
  const say = (places) => {
    const presentations = new Map(
      places.map(({ id, label, config }) => [id, { entry: { target: { label } }, serverConfig: config }]),
    );
    const pools = shared.collectLimitPools(shared.collectLimitAccounts(presentations), NOW).map((pool) => ({
      driver: pool.driver,
      accounts: pool.accounts.length,
      windows: shared.displayLimitWindows(pool).map((window) => {
        const details = pool.driver === "cursor" ? copy.cursorUsageWindowDetails(window.id, pool) : undefined;
        const next = window.resets.find((reset) => reset.at > NOW && reset.restoresPercent > 0);
        return {
          label: details?.label === null ? null : (details?.label ?? window.label),
          description: details?.description ?? null,
          remaining: window.remainingPercent,
          pace: window.pace,
          refill:
            next && window.columns.length > 1
              ? [next.restoresPercent, copy.formatDuration(next.at - NOW)]
              : null,
          columns: window.columns.map((member) => {
            if (!member.window) {
              return window.kind === "monthly" && member.account.limits.zeroSpendCap
                ? { cap: member.account.displayName ?? null }
                : null;
            }
            const reset = window.resets.find((one) => one.member.account.key === member.account.key);
            return {
              spoken: spoken(member),
              remaining: shared.remainingPercent(member.window),
              timeLeft: shared.paceRemainingPercent(member.window, NOW),
              refill: copy.formatResetsIn(member.window, NOW, undefined, "refill"),
              refillPercent: reset ? member.refillPercent : 0,
              restores: reset ? reset.restoresPercent : 0,
              plan: member.account.plan ?? null,
              name: member.account.displayName,
              initials: member.account.email ? accountInitials(member.account.email) : null,
              signedIn: member.account.environments.length > 0,
              via:
                member.account.environments.length > 0
                  ? member.account.environments.map((one) => one.label).join(", ")
                  : member.account.sourceLabel,
              credits: member.account.limits.resetCredits?.availableCount ?? 0,
            };
          }),
        };
      }),
    }));
    return {
      pools,
      notices: copy.collectLimitNotices(presentations),
      links: copy.collectExternalUsageLinks(presentations).map((link) => ({
        label: link.label,
        url: link.url,
        driver: link.driver,
        message: link.message ?? null,
        accounts: link.accounts,
      })),
      quotas: shared.collectHttpQuotaSources(presentations).map((source) => ({
        label: source.label,
        accounts: source.quotaAccounts.map((account) => ({
          label: account.label,
          windows: account.windows.map((window) => [
            window.label,
            shared.remainingPercent(window),
            copy.formatResetsIn(window, NOW),
          ]),
        })),
      })),
    };
  };

  const out = {};
  for (const [name, [providers, sources]] of Object.entries(CASES)) {
    const config = { providers, usageLimitSources: sources ?? [] };
    out[name] = { config, said: say([{ id: "env", label: "This machine", config }]) };
  }
  const together = {};
  for (const [name, machines] of Object.entries(TOGETHER)) {
    const places = machines.map(([id, label, providers, sources]) => ({
      id,
      label,
      config: providers === null ? null : { providers, usageLimitSources: sources ?? [] },
    }));
    together[name] = { places, said: say(places) };
  }
  writeFileSync(
    new URL("expected/pools.json", import.meta.url),
    `${JSON.stringify({ now: NOW, cases: out, together }, null, 1)}\n`,
  );
} finally {
  rmSync(dir, { recursive: true });
}
