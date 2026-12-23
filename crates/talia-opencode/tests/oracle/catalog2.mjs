// Writes tests/fixtures/catalog2.json: what upstream makes of the lists an
// OpenCode 2 server answers with.
import * as fs from "node:fs";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const base = "packages/provider-opencode/src/server/";
const status = await load(`${base}status.ts`);
const catalog = await load(`${base}openCode2Catalog.ts`);

const model = (providerID, id, name, extra = {}) => ({
  providerID,
  id,
  name,
  status: "active",
  variants: [],
  cost: [],
  time: { released: Date.parse("2026-01-01") },
  ...extra,
});
const at = (date) => ({ time: { released: Date.parse(date) } });
const price = (input, output) => ({ cost: [{ input, output }] });
const variants = (...ids) => ({ variants: ids.map((id) => ({ id })) });

const mixed = [
  model("opencode", "big-pickle", "Big Pickle"),
  model("opencode", "space-bunny-free", "space bunny free", variants("low", "medium", "high", "xhigh")),
  model("opencode-go", "deepseek-flash", "DeepSeek Flash", variants("low", "high", "max")),
  model("openai", "gpt-9", "GPT 9", { family: "gpt", ...variants("high", "extra-high_up/er") }),
  model("anthropic", "claude-y", "Ärger", { family: "", ...variants("only") }),
  model("unnamed", "m", "apple", {}),
  model("google-vertex", "gem", "Gem", variants("high", "low")),
  // A tier's cost is not the model's price.
  model("opencode", "flash-2", "Flash 2", {
    family: "flash",
    ...at("2026-09-01"),
    cost: [{ tier: { type: "context", size: 1 }, input: 9, output: 9 }, { input: 1, output: 2 }],
  }),
  model("opencode", "flash-1", "Flash 1", { family: "flash", ...at("2025-09-01"), ...price(1, 2) }),
];

// The releases of upstream's own case in status.test.ts.
const releases = [
  ["opencode", "opus-4-5", "claude-opus", "2025-11-24", "active"],
  ["opencode", "opus-5-5", "claude-opus", "2026-09-22", "active"],
  ["opencode", "opus-preview", "claude-opus", "2026-10-01", "deprecated"],
  ["opencode", "flash", "flash", "2026-09-10", "active"],
  ["opencode", "flash-free", "flash", "2026-09-10", "active"],
  ["opencode", "big-pickle", undefined, "2025-10-17", "active"],
  ["openrouter", "opus-4-5", "claude-opus", "2025-11-24", "active"],
  ["opencode", "gemini-4-argon", "gemini", "2026-10-13", "active", [2, 10]],
  ["opencode", "gemini-4-carbon", "gemini", "2026-11-10", "active", [2, 10]],
  ["opencode", "gemini-4-hydrogen", "gemini", "2026-11-12", "active", [1.5, 7.5]],
  ["opencode", "muse-wonder-1.0", "muse", "2026-10-12", "active", [4, 20]],
  ["opencode", "muse-ember-1.0", "muse", "2026-11-09", "active", [0.1, 0.5]],
  ["opencode", "llama-3.1-8b", "llama", "2026-07-23", "active", [0.05, 0.08]],
  ["opencode", "llama-3.3-70b", "llama", "2026-12-06", "active", [0.6, 0.8]],
].map(([providerID, id, family, released, state, cost]) =>
  model(providerID, id, id, {
    ...(family ? { family } : {}),
    status: state,
    ...at(released),
    ...(cost ? price(...cost) : {}),
  }),
);

const providers = [
  { id: "opencode", name: "OpenCode Zen" },
  { id: "opencode-go", name: "OpenCode Go" },
  { id: "openai", name: " OpenAI " },
  { id: "anthropic", name: "Anthropic" },
  { id: "google-vertex", name: "" },
  { id: "openrouter", name: "openrouter" },
];
const custom = [
  "local/mine",
  { slug: "openai/gpt-9", name: "My GPT" },
  { slug: "x/own", name: "Own", capabilities: { optionDescriptors: [] } },
  "local/mine",
  "  ",
];

const cases = [
  { models: mixed, providers, default: { providerID: "openai", id: "gpt-9" }, custom: [] },
  { models: mixed, providers, default: null, custom },
  // A provider called "opencode" is not named under the model.
  { models: mixed, providers: [{ id: "openai", name: "OpenCode" }], default: null, custom: [] },
  { models: releases, providers, default: { providerID: "nobody", id: "none" }, custom: [] },
  { models: [], providers: [], default: null, custom },
];

const listed = async (input) => {
  const client = {
    model: {
      list: () => Effect.succeed({ data: input.models }),
      default: () => Effect.succeed({ data: input.default ?? undefined }),
    },
    provider: { list: () => Effect.succeed({ data: input.providers }) },
  };
  return Effect.runPromise(catalog.loadOpenCode2Catalog(client, undefined));
};

const skills = [
  { id: "zeta", name: "zeta", path: "/z/SKILL.md", description: " last " },
  { id: "alpha", name: "Alpha Skill", path: "/a/SKILL.md" },
  { id: "builtin", name: "builtin", path: "/builtin/builtin.md", description: " " },
  { id: "Beta", name: "Beta", path: "/builtin/other.md", description: "d" },
];
const commands = [
  { name: "init", description: " set up " },
  { name: "compact" },
  { name: " review " },
  { name: "init", description: "again" },
  { name: "  " },
];

const models = [];
for (const input of cases) {
  models.push({
    ...input,
    expected: status.openCode2ProviderModels({ customModels: input.custom }, await listed(input)),
  });
}
fs.writeFileSync(
  `${crate}tests/fixtures/catalog2.json`,
  `${JSON.stringify(
    {
      models,
      skills: { input: skills, expected: status.openCode2SkillsToServerProviderSkills(skills) },
      commands: {
        input: commands,
        expected: status.openCode2CommandsToServerProviderSlashCommands(commands),
      },
    },
    null,
    1,
  )}\n`,
);
