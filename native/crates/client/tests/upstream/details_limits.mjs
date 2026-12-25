// Writes expected/details_limits.json: the session and week rows the redesigned details card draws
// for a thread, and the limit with the least left, from its own code (`ThreadDetailsUsage.logic.ts`, the shared usage limits), for
// made-up providers. The card itself is a component, so its steps of grouping and wording are
// repeated here in its order. Needs a checkout of the card's code at $REFURNISH and a Node that
// runs TypeScript (`. scripts/upstream-env.sh`), then `node details_limits.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";

const CARD = "121103fdb09f1065995f0f7fc9e53e7369c20656";
const repository = process.env.REFURNISH ?? join(homedir(), "code/refurnish");
const read = (path) => execFileSync("git", ["-C", repository, "show", `${CARD}:${path}`], { encoding: "utf8" });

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
const model = (name, used, resets = 4000) =>
  window(`seven_day_${name.toLowerCase()}`, "weekly", `Weekly · ${name}`, used, resets, 10_080);
const monthly = (used) => window("monthly", "monthly", "Monthly", used, 20_000, 43_200);
const other = (id, label, used) => window(id, "other", label, used);

const provider = (instanceId, driver, windows, more = {}) => ({
  instanceId,
  driver,
  enabled: true,
  installed: true,
  status: "ready",
  models: [{ slug: "m", name: "M" }],
  auth: { status: "authenticated", email: `${instanceId}@example.com`, ...more.auth },
  ...(windows === null ? {} : { usageLimits: { checkedAt: at(-1), windows, ...more.limits } }),
  ...more.provider,
});
const claude = (windows, more) => provider("claudeAgent", "claudeAgent", windows, more);
const second = (windows, more) => provider("second", "claudeAgent", windows, more);
const codex = (windows, more) => provider("codex", "codex", windows, more);

const HUB = "http://hub.example:8317";
const routedTo = (more = {}) => ({ auth: { endpoint: HUB, type: "apiKey", ...more.auth }, limits: more.limits });
const hubbed = (more) => claude([], routedTo({ limits: { unavailable: { reason: "unsupported" } }, ...more }));
const member = (id, driver, windows, more = {}) => ({
  id,
  driver,
  email: `${id}@example.com`,
  usageLimits: { checkedAt: at(-2), windows },
  ...more,
});
const hub = (accounts, more = {}) => ({
  id: "hub",
  kind: "cliproxy",
  label: "Proxy",
  origin: HUB,
  checkedAt: at(-2),
  accounts,
  ...more,
});
const quota = (windows, more = {}) => ({
  id: "quotas",
  kind: "http",
  label: "Gateway",
  checkedAt: at(0),
  accounts: [],
  quotaAccounts: [{ id: "q", label: "Team", providerInstanceId: "claudeAgent", windows }],
  ...more,
});
const two = [
  member("one", "claudeAgent", [session(20, 100), week(30, 3000)]),
  member("two", "claudeAgent", [session(70, 200), week(90, 2000)]),
];

// [providers, the thread's instance, its model, sources, show used]
const CASES = {
  plain: [[claude([session(12), week(40)])]],
  one_window: [[claude([session(12)])]],
  eighty: [[claude([session(80), week(79)])]],
  ninety: [[claude([session(90), week(89)])]],
  none_left: [[claude([session(100, 40), week(97)])]],
  ahead: [[claude([session(75, 240), week(5)])]],
  on_pace: [[claude([session(40), week(60)])]],
  no_clock: [[codex([window("primary", "session", "Session", 85), window("secondary", "weekly", "Weekly", 10)])], "codex"],
  three: [[claude([session(3), week(9), model("Fable", 55)])], "claudeAgent", "claude-fable-5-2"],
  four: [[claude([session(3), week(9), model("Fable", 55), model("Opus", 96)])]],
  model_week_only: [[claude([session(3), model("Fable", 55), model("Opus", 8)])]],
  no_week_three: [[codex([session(10), monthly(85), other("extra", "Extra", 100)])], "codex"],
  no_week_four: [[codex([session(10), monthly(20), other("a", "Auto", 30), other("b", "API", 40)])], "codex"],
  never_reported: [[claude(null)]],
  unknown_instance: [[claude([session(12)])], "gone"],
  custom_endpoint: [[claude(null, { auth: { type: "customEndpoint", email: undefined } })]],
  unsupported: [[claude([], { limits: { unavailable: { reason: "unsupported" } } })]],
  failed: [[claude([], { limits: { unavailable: { reason: "probeFailed", message: "The read timed out." } } })]],
  nothing_reported: [[claude([])]],
  needs_access: [[claude([], { limits: { needsUsageAccess: true } })]],
  needs_access_with_quota: [[claude([], { limits: { needsUsageAccess: true } })], "claudeAgent", null, [quota([week(65)])]],
  failed_with_quota: [[claude([], { limits: { unavailable: { reason: "probeFailed" } } })], "claudeAgent", null, [quota([week(65)])]],
  quota: [[claude([session(20)])], "claudeAgent", null, [quota([week(65), session(1)])]],
  quota_alone: [[claude(null)], "claudeAgent", null, [quota([week(65)])]],
  named: [[claude([session(20)], { provider: { displayName: "Work" } })]],
  // Two accounts of one provider: only the thread's own numbers.
  second_of_two: [[claude([session(90), week(20)]), second([session(5), week(1)])], "second"],
  second_never_reported: [[claude([session(90), week(20)]), second(null)], "second"],
  second_unsupported: [[claude([session(90), week(20)]), second([], { limits: { unavailable: { reason: "unsupported" } } })], "second"],
  antigravity: [
    [
      provider("antigravity", "antigravity", [
        window("3p-weekly", "weekly", "Claude and GPT Weekly", 10, 4000, 10_080),
        window("gemini-weekly", "weekly", "Weekly", 20, 4000, 10_080),
        window("3p-session", "session", "Claude and GPT Session", 30, 200, 300),
        window("gemini-session", "session", "Session", 40, 200, 300),
      ]),
    ],
    "antigravity",
  ],
  cursor_as_sent: [
    [provider("cursor", "cursor", [other("apiPercentUsed", "API", 10), other("totalPercentUsed", "Total", 20)])],
    "cursor",
  ],
  used: [[claude([session(80), week(30)])], "claudeAgent", null, [], true],
  hub_pool: [[hubbed()], "claudeAgent", "claude-fable-5-2", [hub(two)]],
  hub_one: [[hubbed()], "claudeAgent", null, [hub([two[0]])]],
  hub_used: [[hubbed()], "claudeAgent", null, [hub(two)], true],
  hub_three_plans: [
    [hubbed()],
    "claudeAgent",
    null,
    [
      hub([
        member("one", "claudeAgent", [session(100, 40), week(100, 500)], { plan: "Max" }),
        member("two", "claudeAgent", [session(10, 250), week(10, 8000)], { plan: "Pro" }),
        member("three", "claudeAgent", [session(95, 20)], { plan: "Ultra" }),
      ]),
    ],
  ],
  hub_and_login: [
    [
      hubbed(),
      second([session(5, 90), week(5, 2500)], {
        auth: { email: "one@example.com" },
        provider: { displayName: "Mine" },
      }),
    ],
    "claudeAgent",
    null,
    [hub(two)],
  ],
  hub_named_login: [
    [hubbed(), second([session(5, 90), week(5, 2500)], { auth: { email: "one@example.com" }, provider: { displayName: "one@example.com" } })],
    "claudeAgent",
    null,
    [hub(two)],
  ],
  hub_long_context: [
    [hubbed()],
    "claudeAgent",
    "claude-fable-5-2[1m]",
    [hub([{ ...two[0], models: ["claude-fable-5-2"] }, { ...two[1], models: ["other"] }])],
  ],
  hub_thinking: [
    [hubbed()],
    "claudeAgent",
    "gpt-6(high)",
    [hub([{ ...member("three", "codex", [session(10), week(50)]), models: ["gpt-6"] }, two[0]])],
  ],
  hub_two_providers: [
    [hubbed()],
    "claudeAgent",
    "gpt-6",
    [hub([{ ...member("three", "codex", [session(10), week(50)]), models: ["gpt-6"] }, two[0], two[1]])],
  ],
  hub_nothing_readable: [[hubbed()], "claudeAgent", null, [hub([member("one", "claudeAgent", [])])]],
  hub_of_another: [[hubbed()], "claudeAgent", null, [hub(two, { origin: "http://elsewhere.example" })]],
  hub_beside_another: [
    [hubbed()],
    "claudeAgent",
    null,
    [
      hub(two),
      hub([member("four", "claudeAgent", [session(90, 150), week(10, 2500)])], {
        id: "far",
        origin: "http://elsewhere.example",
      }),
    ],
  ],
  own_wins_over_hub: [[claude([session(30)], routedTo())], "claudeAgent", null, [hub(two)]],
};

const dir = mkdtempSync(join(tmpdir(), "details-limits-"));
try {
  const put = (name, text) => writeFileSync(join(dir, name), text);
  const local = (text) =>
    text
      .replaceAll('"@t3tools/contracts"', '"./contracts.ts"')
      .replaceAll('"@t3tools/shared/usageLimits"', '"./usageLimits.ts"')
      .replaceAll('"@t3tools/shared/usageLimitsCopy"', '"./usageLimitsCopy.ts"')
      .replaceAll('"gt-i18n"', '"./gt.ts"')
      .replaceAll('"effect/DateTime"', '"./date-time.ts"');
  for (const name of ["usageLimits", "usageLimitsCopy", "hostClassification"]) {
    put(`${name}.ts`, local(read(`packages/shared/src/${name}.ts`)));
  }
  put("logic.ts", local(read("apps/web/src/components/chat/ThreadDetailsUsage.logic.ts")));
  const names = read("packages/contracts/src/model.ts").match(
    /^export const PROVIDER_DISPLAY_NAMES[\s\S]*?\n};\n/m,
  )[0];
  const drivers = Object.fromEntries(
    [...names.matchAll(/\[(?:ProviderDriverKind\.make\("(\w+)"\)|(\w+)_DRIVER_KIND)\]: "([^"]+)"/g)].map(
      ([, made, constant, name]) => [made ?? constant, name],
    ),
  );
  const display = {
    antigravity: drivers.antigravity,
    codex: drivers.CODEX,
    claudeAgent: drivers.CLAUDE,
    cursor: drivers.CURSOR,
  };
  put(
    "contracts.ts",
    `export const PROVIDER_DISPLAY_NAMES = ${JSON.stringify(display)};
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

  const shared = await import(join(dir, "usageLimits.ts"));
  const copy = await import(join(dir, "usageLimitsCopy.ts"));
  const logic = await import(join(dir, "logic.ts"));

  // What the component calls a provider's group: only these have a name of their own there; we give
  // every driver its display name.
  const named = (driver) => display[driver] ?? driver;
  const initials = (email) => {
    const [first = "", domain = ""] = email.split("@");
    return `${first[0] ?? ""}${domain[0] ?? ""}`.toUpperCase() || "?";
  };
  const PACE = { ahead: "Ahead of pace", on: "On pace", under: "Under pace" };

  // `LimitRow`.
  const row = (reading, member, accountLabel, showUsed) => {
    const { window, pool, left, displayed, pace, timeLeft, next, ahead } = reading;
    const accounts = pool?.members.length ?? 1;
    const from = member ? logic.poolSources({ members: [member] }) : pool && logic.poolSources(pool);
    const name = member?.account.displayName ?? member?.account.email;
    const chip = name?.includes("@") ? name : null;
    const identity = chip ? `Account ${initials(chip)}` : name;
    const sources = from ? [...from.hubs, ...(from.signedIn ? ["Signed-in accounts"] : [])] : [];
    const resetsAt = "members" in window ? next?.member.window.resetsAt : window.resetsAt;
    const resetAt = resetsAt ? Date.parse(resetsAt) : Number.NaN;
    const word = showUsed ? "used" : "left";
    const title =
      accounts > 1
        ? `${window.label}: ${displayed}% ${word} across ${accounts} accounts`
        : `${window.label}: ${displayed}% ${word}`;
    return {
      label: window.label,
      weekly: window.kind === "weekly",
      who: (chip ? initials(chip) : name) ?? null,
      left,
      tone: logic.limitTone(left, false),
      ahead,
      title,
      account: identity || accountLabel || null,
      pace: pace && timeLeft !== null ? `${PACE[pace]} · ${timeLeft}% of the window left` : null,
      reset:
        resetsAt && resetAt > NOW
          ? [
              accounts > 1 && next
                ? `+${next.restoresPercent}% in ${copy.formatDuration(resetAt - NOW)}`
                : `Resets in ${copy.formatDuration(resetAt - NOW)}`,
              resetAt,
            ]
          : null,
      from: sources.length > 0 ? `From ${sources.join(", ")}` : null,
    };
  };

  // `ThreadDetailsUsage`.
  const card = (providers, sources, instanceId, chosen, showUsed) => {
    const resolved = logic.resolveThreadDetailsLimits(instanceId, chosen, providers, sources, NOW);
    const quotas = logic.resolveThreadHttpQuotas(instanceId, sources);
    const provider = providers.find((entry) => entry.instanceId === instanceId);
    const limits = resolved?.kind === "instance" ? resolved.limits : undefined;
    const notice = limits ? copy.limitsNotice(limits) : null;
    if (!resolved && quotas.length === 0) return null;
    const windows = resolved?.kind === "pool" ? resolved.windows : notice ? [] : (limits?.windows ?? []);
    const rows = [
      ...windows.map((window) => ({
        window,
        accountLabel: undefined,
        driver: "members" in window ? window.members[0]?.account.driver : provider?.driver,
      })),
      ...quotas.map((quota) => ({ ...quota, driver: provider?.driver })),
    ];
    const byKey = new Map();
    for (const entry of rows) {
      const key = JSON.stringify([entry.driver, entry.accountLabel]);
      byKey.set(key, [...(byKey.get(key) ?? []), entry]);
    }
    const groups = [...byKey].map(([key, group]) => {
      const limits = group.map(({ window }) => logic.limitReading(window, NOW, showUsed));
      const { driver, accountLabel } = group[0];
      const weeklyLimits = limits.filter(
        (reading) =>
          reading.window.kind === "weekly" &&
          (accountLabel !== undefined || driver !== "claudeAgent" || reading.window.id === "seven_day"),
      );
      return { key, group, limits, weeklyLimits };
    });
    return {
      access: Boolean(limits?.needsUsageAccess),
      unavailable: !limits?.needsUsageAccess && notice && quotas.length === 0 ? notice : null,
      oneProvider: new Set(groups.map(({ group }) => group[0].driver)).size === 1,
      groups: groups.map(({ key, group, limits, weeklyLimits }) => {
        const { driver, accountLabel, window: first } = group[0];
        const pool = "members" in first ? first : null;
        const label =
          (driver === provider?.driver && !pool && provider?.displayName?.trim()) ||
          (driver ? named(driver) : "Usage limits");
        const count = pool?.columns.length ?? 1;
        const [weekly] = weeklyLimits;
        const summary = weekly ? [weekly] : limits.length > 3 ? limits.slice(0, 2) : limits;
        const singleSource =
          groups.length === 1 && !accountLabel && count === 1 && (!pool || driver === provider?.driver);
        return {
          key,
          label,
          account: accountLabel ?? null,
          accounts: count,
          plain: singleSource && limits.length <= 2,
          shut: {
            weekly: weekly?.window.label ?? null,
            shares: summary.map(({ window, left, tone }) => [window.label, left, tone]),
            more: (weekly ? weeklyLimits : limits).length - summary.length,
          },
          rows: limits.flatMap((reading) =>
            reading.weeklyMembers
              ? reading.weeklyMembers.map((member) =>
                  row(logic.limitReading(member.window, NOW, showUsed), member, accountLabel, showUsed),
                )
              : [row(reading, undefined, accountLabel, showUsed)],
          ),
        };
      }),
    };
  };

  // What the row at the foot of the sidebar goes by (`SidebarUsageLimitWarning.tsx`).
  const tightest = (providers, sources, instanceId, showUsed) => {
    const reading = logic.tightestLimit(instanceId, null, providers, sources, NOW, showUsed);
    if (reading === null) return null;
    const resetsAt = logic.limitResetsAt(reading);
    return {
      label: reading.window.label,
      kind: reading.window.kind,
      left: reading.left,
      resetsAt: resetsAt ? Date.parse(resetsAt) : null,
    };
  };

  const answers = Object.entries(CASES).map(
    ([name, [providers, instance = "claudeAgent", chosen = null, sources = [], showUsed = false]]) => ({
      name,
      config: { providers, usageLimitSources: sources },
      instance,
      model: chosen,
      showUsed,
      card: card(providers, sources, instance, chosen, showUsed),
      tightest: tightest(providers, sources, instance, showUsed),
    }),
  );
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(
    new URL("expected/details_limits.json", import.meta.url),
    `${JSON.stringify({ now: NOW, answers }, null, 1)}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}
