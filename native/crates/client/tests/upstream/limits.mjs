// Writes expected/limits.json: whether the redesigned web app warns of a low session and which other
// login it offers, from its own code, for made-up providers. The rows of the details card are in
// details_limits.mjs. Needs `. scripts/upstream-env.sh`, then `node limits.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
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
const model = (name, used, resets = 4000) =>
  window(`seven_day_${name.toLowerCase()}`, "weekly", `Weekly · ${name}`, used, resets, 10_080);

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
const codex = (windows, more) => provider("codex", "codex", windows, more);

const CASES = {
  plain: [[claude([session(12), week(40)])]],
  low: [[claude([session(81), week(30)]), codex([window("primary", "session", "Session", 10, 100, 300)])]],
  empty: [[claude([session(100, 40), week(97)])]],
  running_out: [[claude([session(75, 240), week(5)])]],
  folded: [[claude([session(3), week(9), model("Fable", 55), model("Opus", 8)])], "claude-opus-5-5"],
  folded_unknown_model: [[claude([session(3), week(9), model("Fable", 55), model("Opus", 8)])]],
  folded_low_row: [[claude([session(3), week(9), model("Fable", 95)])], "claude-opus-5-5"],
  no_limits: [[claude(null)]],
  unsupported: [[claude([], { limits: { unavailable: { reason: "unsupported" } } })]],
  failed: [[claude([], { limits: { unavailable: { reason: "probeFailed", message: "The read timed out." } } })]],
  nothing_reported: [[claude([])]],
  needs_access: [[claude([], { limits: { needsUsageAccess: true } })]],
  custom_endpoint: [[claude(null, { auth: { type: "customEndpoint", email: undefined } })]],
  named: [[claude([session(20)], { provider: { displayName: "Work" } })]],
  quota: [
    [claude([session(20)])],
    undefined,
    [
      {
        id: "s",
        kind: "http",
        label: "Proxy",
        checkedAt: at(0),
        accounts: [],
        quotaAccounts: [{ id: "q", label: "Team", providerInstanceId: "claudeAgent", windows: [week(65)] }],
      },
    ],
  ],
  two_logins_one_low: [[claude([session(90), week(20)]), provider("second", "claudeAgent", [session(0), week(20)])]],
  two_logins_both_low: [
    [
      claude([session(90), week(20)], { auth: { label: "Max" } }),
      provider("second", "claudeAgent", [session(70), week(20)], { auth: { label: "Pro" } }),
    ],
  ],
  two_logins_week_spent: [
    [claude([session(10, 100), week(100)]), provider("second", "claudeAgent", [session(85), week(20)])],
  ],
  two_logins_model_week: [
    [
      claude([session(10), week(10), model("Fable", 90)]),
      provider("second", "claudeAgent", [session(10), week(10), model("Fable", 96)]),
    ],
    "claude-fable-5-2",
  ],
  codex_two_plans: [
    [
      codex([window("primary", "session", "Session", 100, 60, 300)], { auth: { label: "ChatGPT Plus Subscription" } }),
      provider("codex2", "codex", [window("primary", "session", "Session", 70, 120, 300)], {
        auth: { label: "ChatGPT Pro 200 Subscription" },
      }),
    ],
  ],
};

const dir = mkdtempSync(join(tmpdir(), "limits-"));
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
  const composer = read("apps/web/src/components/chat/ComposerUsageLimits.tsx");
  const functions = ["ownSessionLimit", "resolveLowLimitSignal", "resolveLowLimitSwitchTarget"]
    .map((name) => composer.match(new RegExp(`^(?:export )?function ${name}\\([\\s\\S]*?\\n}\\n`, "m"))[0])
    .join("")
    .replaceAll(/^export /gm, "");
  put(
    "composer.ts",
    `import { collectLimitAccounts, collectLimitPools, isLowLimit, remainingPercent, tightestSessionLimit } from "./usageLimits.ts";
import { limitsNotice } from "./usageLimitsCopy.ts";
import { isProviderAvailable } from "./contracts.ts";
${functions}
export { ownSessionLimit, resolveLowLimitSignal, resolveLowLimitSwitchTarget };
`,
  );

  const shared = await import(join(dir, "usageLimits.ts"));
  const copy = await import(join(dir, "usageLimitsCopy.ts"));
  const low = await import(join(dir, "composer.ts"));

  const answers = Object.entries(CASES).map(([name, [providers, chosen = null, sources = []]]) => {
    const signal = low.resolveLowLimitSignal(providers[0], providers, sources, "e", chosen ?? undefined, NOW);
    return {
      name,
      config: { providers, usageLimitSources: sources },
      model: chosen,
      low:
        signal === null
          ? null
          : {
              window: signal.window.id,
              left: shared.remainingPercent(signal.window),
              resetsAt: signal.window.resetsAt ? Date.parse(signal.window.resetsAt) : null,
              checkedAt: Date.parse(signal.checkedAt),
            },
      switchTo: low.resolveLowLimitSwitchTarget(providers[0], providers)?.instanceId ?? null,
    };
  });
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/limits.json", import.meta.url), `${JSON.stringify({ now: NOW, answers }, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
