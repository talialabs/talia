// Which used-up allowance keeps a model from answering.
import { chance, decode, many, pick } from "../harness.mjs";
import { usageLimits } from "../modules.mjs";

const NOW = Date.parse("2026-01-01T12:00:00Z");
const DRIVERS = {
  codex: { ids: ["primary", "secondary", "individual"], models: ["gpt-6-luna"] },
  claudeAgent: {
    ids: ["five_hour", "seven_day", "seven_day_opus", "seven_day_fable_5_2", "monthly_spend"],
    models: ["claude-opus-5-5", "claude-Fable-5.2", "claude-haiku-5-5"],
  },
  cursor: {
    ids: ["apiPercentUsed", "autoPercentUsed", "totalPercentUsed"],
    models: ["auto", "composer-2.5", "gpt-6", "grok-5"],
  },
  antigravity: {
    ids: ["gemini-5h", "3p-5h", "other"],
    models: ["antigravity-default", "gemini-4-pro", "claude-opus", "gpt-oss", "mystery"],
  },
  opencode: { ids: ["go_weekly", "monthly"], models: ["opencode-go/glm", "openai/gpt-5"] },
  muse: { ids: ["session"], models: ["default"] },
};

export default function (group) {
  for (const [driver, { ids, models }] of Object.entries(DRIVERS)) {
    for (let round = 0; round < 60; round++) {
      const model = pick(models);
      const windows = ids
        .filter(() => chance(0.75))
        .map((id) => ({
          id,
          kind: "other",
          label: id,
          usedPercent: pick([99.9, 100, 100, 100]),
          ...(chance(0.6)
            ? { resetsAt: pick(["2026-01-01T12:00:00Z", "2026-01-02T00:00:00Z", "soon", ""]) }
            : {}),
          ...(chance(0.15) ? { modelIds: many(0, 2, () => pick(models)) } : {}),
          ...(chance(0.15) ? { providerIds: [pick(["openai", "opencode-go", model])] } : {}),
        }));
      const provider = {
        instanceId: driver,
        driver,
        enabled: true,
        installed: true,
        version: null,
        status: "ready",
        auth: { status: "authenticated" },
        checkedAt: "2026-01-01T00:00:00.000Z",
        models:
          driver === "antigravity"
            ? [
                {
                  slug: pick(["gemini-4-pro", "claude-opus"]),
                  name: "Default",
                  aliases: ["antigravity-default"],
                  isCustom: false,
                  capabilities: null,
                },
              ]
            : [],
        slashCommands: [],
        skills: [],
        ...(chance(0.95) ? { usageLimits: { checkedAt: "2026-01-01T00:00:00.000Z", windows } } : {}),
      };
      const found = usageLimits.exhaustedUsageWindow(decode("ServerProvider", provider), NOW, model);
      group.add("exhausted_usage_window", null, { provider, now: NOW, model }, found?.id ?? null);
    }
  }
}
