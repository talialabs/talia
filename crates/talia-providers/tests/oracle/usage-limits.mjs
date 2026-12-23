// Runs upstream's own limit code over sequences of checks and turn reports,
// all invented, and records what an instance shows after each step:
//   . scripts/upstream-env.sh
//   node crates/talia-providers/tests/oracle/usage-limits.mjs
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const server = path.join(process.env.TALIA_UPSTREAM, "apps/server");
const load = (file) => import(pathToFileURL(path.join(server, file)).href);
const claude = await load("src/provider/claudeUsageLimits.ts");
const core = await load("node_modules/@t3tools/provider-core/src/server/usageLimits.ts");

const at = (minute) => `2026-12-22T10:${String(minute).padStart(2, "0")}:00.000Z`;
const reset = Date.parse("2026-12-22T15:00:00Z") / 1000;
const window = (utilization, resets_at = "2026-12-22T15:00:00+00:00") => ({ utilization, resets_at });
const answer = (rate_limits, available = true) => ({ rate_limits_available: available, rate_limits });
const event = (rateLimitType, utilization, resetsAt = reset) => ({
  status: "allowed",
  rateLimitType,
  utilization,
  resetsAt,
});
const scoped = [{ display_name: "Fable", utilization: 3, resets_at: "2026-12-29T00:00:00Z" }];
const full = answer({ five_hour: window(10), seven_day: window(20), model_scoped: scoped });
const spend = answer({
  five_hour: window(10),
  extra_usage: { is_enabled: true, monthly_limit: 0, used_credits: 0, utilization: null },
});

const probe = (response, minute) => ({ probe: response, at: at(minute) });
const failed = (minute) => ({ failed: true, at: at(minute) });
const turn = (info, minute) => ({ event: info, at: at(minute) });

const codex = (used, minute) => ({
  windows: Object.entries(used).map(([id, usedPercent]) => ({
    id,
    kind: "other",
    label: id,
    usedPercent,
  })),
  at: at(minute),
});

const cases = {
  "windows of Codex, some reported together": [
    codex({ primary: 1, individual: 2 }, 1),
    codex({ secondary: 3, individual: 4 }, 2),
    probe(full, 0),
    codex({ primary: 5, individual: 6 }, 3),
    codex({ secondary: 5 }, 3),
  ],
  "credits alone": [codex({ individual: 100 }, 1), codex({ individual: 100 }, 2)],
  "a turn moves what a check found": [
    probe(full, 0),
    turn(event("five_hour", 0.07), 1),
    turn(event("five_hour", 0.07), 2),
    turn(event("seven_day_overage_included", 0.5, 0), 3),
    turn(event("seven_day", 1.2, undefined), 4),
    turn(event("overage", 0.5), 5),
    turn({ status: "rejected", rateLimitType: "five_hour", resetsAt: reset }, 6),
  ],
  "reports before the first check": [
    turn(event("seven_day", 0.3), 1),
    turn(event("seven_day_overage_included", 0.4), 2),
    probe(full, 0),
  ],
  "reports before a check that was asked later": [
    turn(event("seven_day", 0.3), 1),
    probe(full, 2),
  ],
  "a check keeps what was reported after it was asked": [
    probe(full, 0),
    turn(event("five_hour", 0.5), 3),
    turn(event("seven_day", 0.6), 5),
    probe(full, 4),
    probe(full, 2),
    probe(full, 9),
  ],
  "a check older than the one reported over": [
    probe(full, 5),
    turn(event("five_hour", 0.5), 6),
    probe(full, 4),
  ],
  "a failed check keeps the last reading": [
    probe(full, 0),
    failed(1),
    turn(event("five_hour", 0.9), 2),
    failed(3),
    probe(spend, 4),
    failed(5),
  ],
  "an account without limits takes no reports": [
    probe(answer(null, false), 0),
    turn(event("five_hour", 0.5), 1),
    failed(2),
    probe(full, 3),
  ],
  "nothing to read and then something": [
    failed(0),
    turn(event("five_hour", 0.5), 1),
    probe(full, 2),
  ],
  "a check after a failed one": [failed(0), probe(full, 1), probe(answer(null), 2), probe(spend, 3)],
};

const recorded = Object.entries(cases).map(([name, steps]) => {
  let published;
  let names = { overageIncluded: undefined };
  return {
    name,
    steps: steps.map((step) => {
      if (step.windows) {
        published = core.applyUsageLimitsUpdate({
          previous: published,
          update: { windows: step.windows },
          checkedAt: step.at,
        });
      } else if (step.event) {
        const update = claude.claudeRateLimitEventToUpdate(step.event, names);
        if (update)
          published = core.applyUsageLimitsUpdate({ previous: published, update, checkedAt: step.at });
      } else {
        let probed;
        if (step.failed) {
          probed = core.makeUnavailableUsageLimits({ checkedAt: step.at, reason: "probeFailed" });
        } else {
          const read = claude.claudeUsageResponseToLimits({ response: step.probe, checkedAt: step.at });
          probed = read.limits;
          if (read.limits.unavailable?.reason !== "probeFailed") names = read.names;
        }
        published = core.resolveUsageLimitsAfterProbe({ published, probed });
      }
      // Both drivers, as only Codex leaves windows out.
      const reports = (driver) =>
        core
          .usageReports({ driver, usageLimits: published })
          .filter(({ usageLimits }) => usageLimits)
          .map(({ usageLimits, partial }) => ({ limits: usageLimits, partial: partial === true }));
      return {
        ...step,
        shown: published ?? null,
        readings: reports("claudeAgent"),
        codexReadings: reports("codex"),
      };
    }),
  };
});

const file = path.join(here, "../fixtures/usage-limits.json");
fs.writeFileSync(file, `${JSON.stringify(recorded, null, 1)}\n`);
