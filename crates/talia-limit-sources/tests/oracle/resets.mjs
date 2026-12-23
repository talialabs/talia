// Writes ../fixtures/resets.json: when upstream's `hubPoolResetAt` says that a
// hub's accounts can work again, for made-up sources. The unit test of
// src/reset.rs asks talia the same.
//
//   crates/talia-limit-sources/tests/oracle/regenerate.sh
import * as fs from "node:fs";
import { registerHooks } from "node:module";
import * as path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) {
  console.error("TALIA_UPSTREAM is not set; see scripts/upstream-env.sh");
  process.exit(2);
}
// Upstream's module, its bare imports resolved as if made from its server.
const here = new URL("./", import.meta.url);
const anchor = pathToFileURL(path.join(upstream, "apps/server/src/anchor.ts")).href;
registerHooks({
  resolve(specifier, context, nextResolve) {
    const bare = !/^(\.|\/|node:|file:|data:)/.test(specifier);
    if (bare && context.parentURL?.startsWith(here.href)) {
      return nextResolve(specifier, { ...context, parentURL: anchor });
    }
    return nextResolve(specifier, context);
  },
});
const { hubPoolResetAt } = await import(
  pathToFileURL(path.join(upstream, "apps/server/src/usage/UsageLimitSources.ts")).href
);

const now = Date.parse("2026-12-22T00:00:00.000Z");
const at = (hours) => new Date(now + hours * 3_600_000).toISOString();
const spent = (id, hours) => ({ id, usedPercent: 100, resetsAt: at(hours) });
const room = (id, hours) => ({ id, usedPercent: 99.5, resetsAt: at(hours) });
const hub = (...accounts) => [
  {
    accounts: accounts.map(({ driver = "claudeAgent", models, windows = [], unavailable }, index) => ({
      id: `account-${index}`,
      driver,
      ...(models === undefined ? {} : { models }),
      usageLimits: { windows, ...(unavailable ? { unavailable: { reason: "probeFailed" } } : {}) },
    })),
  },
];

const cases = [
  ["no hub", [], "claude-haiku-5-5"],
  ["a hub with no accounts", hub(), "claude-haiku-5-5"],
  ["one account, spent", hub({ windows: [spent("five_hour", 2)] }), "claude-haiku-5-5"],
  ["all of an account's spent windows have to open", hub({ windows: [spent("five_hour", 2), spent("seven_day", 30)] }), null],
  ["the first of two accounts", hub({ windows: [spent("five_hour", 3)] }, { windows: [spent("five_hour", 1)] }), null],
  ["one of two has room", hub({ windows: [spent("five_hour", 3)] }, { windows: [room("five_hour", 1)] }), null],
  ["one of two could not be read", hub({ windows: [spent("five_hour", 3)] }, { unavailable: true }), null],
  ["a reset that has passed", hub({ windows: [spent("five_hour", -1)] }), null],
  ["a reset of this very moment", hub({ windows: [spent("five_hour", 0)] }), null],
  ["a spent window without a reset", hub({ windows: [{ id: "five_hour", usedPercent: 100 }] }), null],
  ["a reset that is no time", hub({ windows: [{ id: "five_hour", usedPercent: 100, resetsAt: "soon" }] }), null],
  ["more than all of it", hub({ windows: [{ id: "five_hour", usedPercent: 120, resetsAt: at(4) }] }), null],
  ["another model's weekly window", hub({ windows: [spent("seven_day_fable", 5)] }), "claude-haiku-5-5"],
  ["the model's weekly window", hub({ windows: [spent("seven_day_fable", 5)] }), "claude-fable-5-2"],
  ["a model's window and no model", hub({ windows: [spent("seven_day_fable", 5)] }), null],
  ["another driver's accounts only", hub({ driver: "codex", windows: [spent("five_hour", 3)] }), "claude-haiku-5-5"],
  [
    "another driver's account the hub gives the model to",
    hub(
      { driver: "codex", models: ["gpt-5.6-sol"], windows: [spent("five_hour", 3)] },
      { models: ["claude-sonnet-4-6"] },
    ),
    "gpt-5.6-sol",
  ],
  ["an account that lists no model at all", hub({ models: [], windows: [spent("five_hour", 3)] }), "opus"],
  [
    "an alias no account lists",
    hub({ models: ["claude-opus-5-5"], windows: [spent("five_hour", 3)] }, { driver: "codex", models: ["gpt-5"] }),
    "opus",
  ],
  [
    "an account whose models are unknown serves too",
    hub({ models: ["claude-opus-5-5"], windows: [spent("five_hour", 3)] }, { windows: [spent("five_hour", 1)] }),
    "claude-opus-5-5",
  ],
  [
    "the long-context suffix",
    hub({ models: ["claude-opus-5-5"], windows: [spent("five_hour", 3)] }, { models: ["other"] }),
    "claude-opus-5-5[1M]",
  ],
  [
    "a thinking suffix the hub routes by its base",
    hub({ driver: "codex", models: ["gpt-5.2"], windows: [spent("primary", 3)] }, { models: ["other"] }),
    "gpt-5.2(high)",
  ],
  [
    "a suffix that is part of the listed name",
    hub({ driver: "codex", models: ["gpt-5.2(high)"], windows: [spent("primary", 3)] }, { models: ["other"] }),
    "gpt-5.2(high)",
  ],
];

const out = cases.map(([name, sources, model]) => ({
  name,
  sources,
  driver: "claudeAgent",
  model,
  expected: hubPoolResetAt(sources, "claudeAgent", model, now),
}));
const file = fileURLToPath(new URL("../fixtures/resets.json", import.meta.url));
fs.writeFileSync(file, `${JSON.stringify({ now, cases: out }, null, 1)}\n`);
console.log(`${out.length} cases, ${out.filter((it) => it.expected !== null).length} with a reset`);
