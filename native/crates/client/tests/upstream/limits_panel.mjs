// Writes expected/limits_panel.json: what `/usage-limits` shows of made-up providers and usage limit
// sources, from the web app's own code (`collectProviderUsageLimits`, `hasProviderUsageLimits`, and
// the summary of `ComposerUsageLimits.tsx`). What an account that is signed in here is called is the
// redesign's (`accountLabel` of refurnish's `ComposerUsageLimits.tsx`, repeated here): the provider and
// the account's own name, so that several are told apart while their addresses are hidden. Needs `. scripts/upstream-env.sh`, then
// `node limits_panel.mjs`.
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
  resetsAt: at(resets),
  windowDurationMins: minutes,
});
const session = (used) => window("five_hour", "session", "Session", used, 180, 300);
const week = (used) => window("seven_day", "weekly", "Weekly", used, 4000, 10_080);
const primary = (used) => window("primary", "session", "Session", used, 120, 300);
const provider = (instanceId, driver, windows, more = {}) => ({
  instanceId,
  driver,
  enabled: true,
  installed: true,
  status: "ready",
  models: [],
  auth: { status: "authenticated", email: `${instanceId.toLowerCase()}@example.com`, ...more.auth },
  ...(windows === null ? {} : { usageLimits: { checkedAt: at(-1), windows, ...more.limits } }),
  ...more.provider,
});
const claude = (windows, more) => provider("claudeAgent", "claudeAgent", windows, more);
const codex = (windows, more) => provider("codex", "codex", windows, more);
const HUB = "https://hub.example.com";
const hub = (more) => ({ id: "hub", kind: "cliproxy", label: "Hub", origin: HUB, checkedAt: at(-1), accounts: [], ...more });
const account = (id, driver, windows, more = {}) => ({
  id,
  driver,
  ...more.account,
  usageLimits: { checkedAt: at(-1), windows, ...more.limits },
});
const credit = (more) => ({ resetCredits: { availableCount: 1, nextCreditId: "c", nextExpiresAt: at(9000), ...more } });

// Each: the providers, the sources, and the models asked about.
const CASES = {
  plain: [[claude([session(12), week(40)]), codex([primary(64)])]],
  names: [
    [
      codex([primary(5)], { auth: { email: undefined } }),
      provider("codex-work", "codex", [primary(80)], { auth: { email: undefined, label: "Plus" }, provider: { accentColor: "#112233" } }),
      provider("third", "codex", [primary(20)], { auth: { email: undefined }, provider: { displayName: " Third " } }),
      provider("fourth", "codex", [primary(20)], { auth: { email: undefined }, provider: { displayName: "CODEX" } }),
    ],
  ],
  one_login_twice: [
    [
      claude([session(10)], { auth: { email: "one@example.com" }, limits: { checkedAt: at(-30), ...credit() } }),
      provider("second", "claudeAgent", [session(55)], { auth: { email: "One@Example.com" } }),
      provider("third", "claudeAgent", [], { auth: { email: "one@example.com" }, limits: { checkedAt: at(0) } }),
    ],
  ],
  key_and_failures: [
    [
      claude([session(90)]),
      provider("key", "claudeAgent", [], {
        auth: { email: undefined },
        limits: { unavailable: { reason: "unsupported", message: "An API key has none." }, externalUsage: { label: "Usage", url: "https://example.com/u" } },
      }),
      provider("broken", "claudeAgent", [], { limits: { unavailable: { reason: "probeFailed" } } }),
      provider("asks", "claudeAgent", [], { limits: { needsUsageAccess: true } }),
      provider("off", "claudeAgent", [session(1)], { provider: { enabled: false } }),
      provider("gone", "claudeAgent", [session(1)], { provider: { availability: "unavailable" } }),
    ],
  ],
  none: [[claude(null), codex([primary(3)])]],
  unread_hub: [[claude(null)], [hub({ error: "The hub did not answer." })]],
  http_source_says_nothing: [[claude(null)], [hub({ kind: "http", error: "No answer." })]],
  hub_accounts: [
    [claude([session(20)], { auth: { email: "one@example.com" } }), codex(null)],
    [
      hub({
        error: "Half of it could not be read.",
        accounts: [
          account("one.json", "claudeAgent", [session(80)], {
            account: { email: "one@example.com", plan: "Max" },
            limits: { checkedAt: at(0), ...credit() },
          }),
          account("Team.JSON", "claudeAgent", [session(5)], { limits: credit({ availableCount: 3 }) }),
          account("", "codex", [primary(5)]),
          account("broken.json", "codex", [], { limits: { unavailable: { reason: "probeFailed", message: "No." } } }),
        ],
      }),
    ],
  ],
  credits: [
    [
      codex([primary(5)], { limits: credit({ availableCount: 2 }) }),
      claude([session(5)], {
        limits: {
          resetCredits: {
            availableCount: 3,
            options: [
              { creditId: "a", label: "Session", description: "Clears the session.", availableCount: 2, expiresAt: at(600) },
              { creditId: "b", label: "Week", description: "Clears the week.", availableCount: 1 },
            ],
          },
        },
      }),
    ],
  ],
  through_a_hub: [
    [
      claude([session(7)], { auth: { email: "own@example.com", endpoint: HUB } }),
      provider("same", "claudeAgent", [session(9)], { auth: { email: "routed@example.com" } }),
    ],
    [
      hub({
        accounts: [
          account("a.json", "claudeAgent", [session(30)], { account: { email: "routed@example.com", models: ["claude-opus-5-5"] } }),
          account("b.json", "claudeAgent", [session(40)], { account: { models: ["claude-haiku-5-5"] } }),
          account("c.json", "codex", [primary(50)], { account: { models: ["claude-opus-5-5"] } }),
          account("d.json", "claudeAgent", [session(60)]),
        ],
      }),
      hub({ id: "other", label: "Other hub", origin: "https://other.example.com", accounts: [account("e.json", "claudeAgent", [session(1)])] }),
    ],
    [null, "claude-opus-5-5[1m]", "claude-haiku-5-5(high)", "opus"],
  ],
  custom_endpoint: [
    [codex([], { auth: { type: "customEndpoint", email: undefined }, limits: { unavailable: { reason: "unsupported" } } })],
    [hub({ kind: "http", label: "Quota", error: "No answer." })],
  ],
  custom_endpoint_alone: [
    [
      codex([], {
        auth: { type: "customEndpoint", email: undefined },
        provider: { displayName: "Gateway" },
        limits: { unavailable: { reason: "unsupported" } },
      }),
    ],
  ],
  antigravity: [
    [
      provider("antigravity", "antigravity", [
        window("3p-weekly", "weekly", "Claude and GPT weekly", 5, 9000, 10_080),
        window("gemini-weekly", "weekly", "Weekly", 15, 9000, 10_080),
        window("3p-session", "session", "Claude and GPT session", 95, 200, 300),
        window("gemini-session", "session", "Session", 35, 200, 300),
      ]),
    ],
  ],
};

const dir = mkdtempSync(join(tmpdir(), "limits-panel-"));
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
  const NAMES = { antigravity: "Antigravity", codex: "Codex", claudeAgent: "Claude", cursor: "Grok Build" };
  put(
    "contracts.ts",
    `export const PROVIDER_DISPLAY_NAMES = ${JSON.stringify(NAMES)};
export const isProviderAvailable = (snapshot) => snapshot.availability !== "unavailable";
export const resolveProjectProviderInstanceEnabled = () => true;
export const EnvironmentId = { make: (id) => id };
`,
  );
  put("date-time.ts", "export const makeUnsafe = (at) => at;\nexport const formatIso = (at) => new Date(at).toISOString();\n");
  // The words of plurals are built from the value and its word, as gt does it.
  put(
    "gt.ts",
    `const value = (one) => (one !== null && typeof one === "object" ? Object.values(one)[0] : one);
const say = (strings, ...values) =>
  typeof strings === "string"
    ? strings
    : strings.reduce((text, part, index) => text + part + (index < values.length ? value(values[index]) : ""), "");
export const msg = (first, ...rest) =>
  typeof first === "object" && !Array.isArray(first) ? say : say(first, ...rest);
export const mSource = (message) => message;
export const plural = (count, words) => (value(count) === 1 ? words.one : words.other);
export const part = say;
`,
  );
  const composer = read("apps/web/src/components/chat/ComposerUsageLimits.tsx");
  const taken = (name) => composer.match(new RegExp(`^function ${name}\\([\\s\\S]*?\\n}\\n`, "m"))[0];
  put(
    "composer.ts",
    `import { remainingPercent } from "./usageLimits.ts";
import { limitsNotice } from "./usageLimitsCopy.ts";
import { msg } from "./gt.ts";
const providerClients = new Map(Object.entries(${JSON.stringify(NAMES)}).map(([id, label]) => [id, { label }]));
${["accountLabel", "providerName", "formatLimitSummary", "tightestReportWindow"].map(taken).join("\n")}
export { accountLabel, formatLimitSummary, tightestReportWindow };
`,
  );

  const shared = await import(join(dir, "usageLimits.ts"));
  const copy = await import(join(dir, "usageLimitsCopy.ts"));
  const composed = await import(join(dir, "composer.ts"));

  // What `UsageLimitsAccounts` and `AccountSummary` draw, their steps in their order.
  const say = (report) => {
    if (report === null) return null;
    const tightest = composed.tightestReportWindow(report);
    const labelOf = (one) => {
      if (!one.instanceId) return composed.accountLabel(one);
      const driver = NAMES[one.driver] ?? one.driver;
      const instance = one.displayName?.trim() || (one.instanceId !== one.driver ? one.instanceId : "");
      return instance && instance.toLowerCase() !== driver.toLowerCase() ? `${driver} · ${instance}` : driver;
    };
    return {
      accounts: report.accounts.map((one) => {
        const label = labelOf(one);
        const unsupported = one.limits.unavailable?.reason === "unsupported";
        const input = one.resetCreditInput ?? (one.instanceId ? { instanceId: one.instanceId } : undefined);
        const choices =
          input && one.limits.resetCredits ? copy.resetCreditChoices(one.limits.resetCredits, input, NOW) : [];
        return {
          id: one.id,
          driver: one.driver,
          label,
          private: (!one.instanceId && Boolean(one.email)) || label.includes("@"),
                    plan: one.plan ?? null,
          accent: one.accentColor ?? null,
          source: one.sourceLabel ?? null,
          unsupported,
          notice: unsupported ? "Usage unavailable for this API connection" : copy.limitsNotice(one.limits),
          windows: one.limits.windows.map((window) => window.id),
          manage: one.limits.externalUsage?.url ?? null,
          credits: choices.map((choice) => [choice.summary, choice.confirmDescription, choice.actionLabel, choice.input]),
        };
      }),
      notices: report.notices,
      summary: tightest ? composed.formatLimitSummary(tightest.driver, tightest.window, (text) => text) : null,
    };
  };

  const cases = Object.entries(CASES).map(([name, [providers, usageLimitSources = [], models = [null]]]) => ({
    name,
    config: { providers, usageLimitSources },
    asked: providers.flatMap(({ instanceId }) =>
      models.map((model) => ({
        instance: instanceId,
        model,
        said: say(shared.collectProviderUsageLimits(instanceId, providers, usageLimitSources, NOW, model)),
      })),
    ),
    offered: Object.fromEntries(
      Object.keys(NAMES).map((driver) => [driver, shared.hasProviderUsageLimits(driver, providers, usageLimitSources)]),
    ),
  }));
  writeFileSync(
    new URL("expected/limits_panel.json", import.meta.url),
    `${JSON.stringify({ now: NOW, cases }, null, 1)}\n`,
  );
} finally {
  rmSync(dir, { recursive: true });
}
