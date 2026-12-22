// Writes tests/fixtures/catalog.json: what upstream makes of the lists an
// OpenCode server answers with.
import * as fs from "node:fs";
import { crate, load } from "./upstream.mjs";

const status = await load("packages/provider-opencode/src/server/status.ts");

const model = (id, name, extra = {}) => ({ id, name, release_date: "2026-01-01", ...extra });
const providers = {
  connected: ["anthropic", "openai", "google-vertex", "local", "ghost"],
  default: {},
  all: [
    {
      id: "anthropic",
      name: "Anthropic",
      models: {
        "claude-x-5": model("claude-x-5", "Claude X 5", {
          family: "claude-x",
          variants: { low: {}, high: {}, xhigh: {}, "extra-high_up/er": {} },
          cost: { input: 1, output: 2 },
        }),
        "claude-x-4": model("claude-x-4", "claude x 4", {
          family: "claude-x",
          release_date: "2025-01-01",
          variants: {},
        }),
        "claude-y": model("claude-y", "  ", {}),
      },
    },
    {
      id: "openai",
      name: " ",
      models: {
        "gpt-9": model("gpt-9", "GPT 9", { variants: { high: {}, max: {} } }),
        "gpt-old": model("gpt-old", "GPT Old", { status: "deprecated", variants: { only: {} } }),
      },
    },
    {
      id: "google-vertex",
      name: "Vertex",
      models: {
        "gem-70b-1": model("gem-70b-1", "Ärger 70b", {
          family: "gem",
          release_date: "2025-03-01",
          cost: { input: 3, output: 4 },
          variants: { high: {}, low: {} },
        }),
        "gem-8b-2": model("gem-8b-2", "Zebra 8b", {
          family: "gem",
          release_date: "2026-03-01",
          cost: { input: 0.5, output: 1 },
        }),
        "other-2": model("other-2", "apple", {
          family: "gem",
          release_date: "2026-04-01",
          cost: { input: 3, output: 4 },
        }),
      },
    },
    { id: "local", name: "Local", models: { m: model("m", "M", { release_date: "soon" }) } },
    { id: "unused", name: "Unused", models: { u: model("u", "U") } },
  ],
};
const agents = [
  { name: "plan", mode: "primary" },
  { name: "build", mode: "all" },
  { name: "secret", mode: "primary", hidden: true },
  { name: "helper", mode: "subagent" },
];
const custom = [
  "local/mine",
  { slug: "openai/gpt-9", name: "My GPT" },
  { slug: "x/own", name: "Own", capabilities: { optionDescriptors: [] } },
  "local/mine",
  "  ",
];
const skills = [
  { name: "zeta", location: "/z", description: " last " },
  { name: " alpha ", location: " /a " },
  { name: "nowhere", location: " " },
];
const commands = [
  { name: "init", description: "set up", hints: ["$ARGUMENTS"] },
  { name: "compact", hints: [] },
  { name: "review", source: "command", hints: ["$1", "$2"] },
  { name: "a-skill", source: "skill", hints: [] },
  { name: "init", hints: [] },
  { name: "  ", hints: [] },
];

const catalog = { providerList: providers, agents };
const cases = [
  { agents, custom: [] },
  { agents, custom },
  { agents: [{ name: "solo", mode: "primary" }], custom: [] },
  { agents: [], custom: [] },
];
fs.writeFileSync(
  `${crate}tests/fixtures/catalog.json`,
  `${JSON.stringify(
    {
      providers,
      models: cases.map(({ agents, custom }) => ({
        agents,
        custom,
        expected: status.openCodeProviderModels(
          { customModels: custom },
          { ...catalog, agents },
        ),
      })),
      skills: { input: skills, expected: status.openCodeSkillsToServerProviderSkills(skills) },
      commands: {
        input: commands,
        expected: status.openCodeCommandsToServerProviderSlashCommands(commands),
      },
    },
    null,
    1,
  )}\n`,
);
