// Writes expected/agent-model.json: the model, effort, speed sign and hover text the redesigned web
// app gives a subagent (its own `formatModelSlugName`, `formatSubagentEffort`,
// `formatSelectedEffort`, `resolveSubagentMetadata`, `subagentCardPreview` and the `speed` of
// `SubagentTooltipContent`), for made-up models and texts.
// Needs `. scripts/upstream-env.sh`, then `node agent-model.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
  });

// One top-level declaration: from its line to the first closing sign in the first column.
const declaration = (text, start) => {
  const lines = text.split("\n");
  const from = lines.findIndex((line) => line.replace(/^export /, "").startsWith(start));
  if (from < 0) throw new Error(`no ${start}`);
  if (lines[from].endsWith(";")) return lines[from];
  let to = from + 1;
  while (!/^[}\]](?!.*[{[(]$)/.test(lines[to])) to += 1;
  return lines.slice(from, to + 1).join("\n");
};

const contracts = source("packages/contracts/src/model.ts");
const model = source("packages/shared/src/model.ts");
const path = source("packages/shared/src/path.ts");
const execution = source("packages/client-runtime/src/state/threadExecution.ts");
const display = source("packages/client-runtime/src/state/subagentDisplay.ts");

const traits = source("packages/client-runtime/src/modelTraits.ts");
const speeds = source("apps/web/src/components/chat/TraitsSpeed.tsx");
// The hover card picks its speed sign in the middle of its component: that statement as it stands.
const card = source("apps/web/src/components/chat/SubagentTooltipContent.tsx");
const picked = card.slice(
  card.indexOf("  const speed = provider"),
  card.indexOf("  const driver = props.provider?.driver"),
);
if (!picked.includes(".find(Boolean)")) throw new Error("no speed");

const driver = (name) => `const ${name.toUpperCase()}_DRIVER_KIND = "${name}";`;
const code = [
  ...["codex", "claude", "cursor", "opencode"].map(driver),
  'const DEFAULT_PROVIDER_DRIVER_KIND = "codex";',
  declaration(contracts, "const MODEL_SLUG_ALIASES_BY_PROVIDER").replaceAll(
    "[CLAUDE_DRIVER_KIND]",
    '["claudeAgent"]',
  ),
  ...[
    "function getRawSelectionValueById",
    "function getProviderOptionSelectionValue",
    "function getProviderOptionStringSelectionValue",
    "function getModelSelectionStringOptionValue",
    "function getReportedOptionValue",
    "function withLegacyUltracodeEffort",
    "function getProviderOptionStatedValue",
    "const DEFAULT_VARIANT_CHOICE_ID",
    "function getProviderOptionCurrentValue",
    "function getProviderOptionCurrentLabel",
    "function formatModelSlugName",
    "function normalizeCustomModelSlug",
    "function normalizeModelSlug",
    "function resolveSelectableModel",
  ].map((start) => declaration(model, start)),
  ...[path, source("packages/shared/src/String.ts")].map((text) =>
    text.replace(/^import [\s\S]*?;$/gm, ""),
  ),
  ...[
    "const REASONING_EFFORT_OPTION_IDS",
    "function formatModelSelectionEffort",
    "function formatSubagentEffort",
    "function formatSelectedEffort",
  ].map((start) => declaration(execution, start)),
  "const resolveModelShortName = (model) => model.shortName;",
  "const msg = (words) => (Array.isArray(words) ? words[0] : words); const mSource = (word) => word;",
  'const isTerminalSubagentStatus = (status) => ["completed", "failed", "cancelled", "interrupted"].includes(status);',
  ...["function resolveSubagentMetadata", "function subagentDetailPreview"].map((start) =>
    declaration(display, start),
  ),
  declaration(display, "const CHILD_TASK_ENDED"),
  declaration(display, "function markdownText"),
  declaration(display, "function subagentCardPreview"),
  declaration(traits, "function serviceTierSpeed"),
  declaration(speeds, "function getTraitsSpeedDisplay"),
  `function cardSpeed(provider, providerModel, matchingSelection) {
     const messages = mSource;
     ${picked}
     return speed?.speedIcon ?? null;
   }`,
  "export { cardSpeed, formatModelSlugName, formatSubagentEffort, formatSelectedEffort, resolveSubagentMetadata, subagentCardPreview };",
].join("\n");
// `msg` with a context is called first and tagged after.
const plain = stripTypeScriptTypes(code)
  .replace(/^export (?!\{)/gm, "")
  .replace(/msg\(\{ context: "[^"]*" \}\)`([^`]*)`/g, '"$1"');
const web = await import(`data:text/javascript,${encodeURIComponent(plain)}`);

const select = (id, choices, more = {}) => ({
  id,
  label: id,
  type: "select",
  options: choices.map(([value, label, isDefault]) => ({
    id: value,
    label,
    ...(isDefault ? { isDefault } : {}),
  })),
  ...more,
});
const effort = select("effort", [
  ["low", "Low"],
  ["medium", "Medium", true],
  ["high", "High"],
  ["xhigh", "Extra High"],
]);
const named = (slug, name, shortName, descriptors, more = {}) => ({
  slug,
  name,
  shortName,
  isCustom: false,
  capabilities: { optionDescriptors: descriptors },
  ...more,
});
const MODELS = {
  claudeAgent: [
    named("claude-opus-5-5", "Claude Opus 5.5", "Opus 5.5", [
      effort,
      { id: "ultracode", label: "Ultracode", type: "boolean" },
    ]),
    named("claude-sonnet-5-5", "Claude Sonnet 5.5", "Sonnet 5.5", [effort], {
      aliases: ["sonnet"],
      isLegacy: true,
    }),
    named("claude-haiku-5-5", "Claude Haiku 5.5", "Haiku 5.5", []),
  ],
  codex: [
    named("gpt-5.4", "GPT-5.4", "5.4", [
      select("reasoningEffort", [
        ["low", "Light"],
        ["high", "Deep"],
      ]),
    ]),
    named("gpt-5.3-codex", "GPT-5.3 Codex", "5.3 Codex", [
      select("thinking", [["on", "Thinks"]]),
      select("depth", [["2", "Twice"]], { role: "reasoning" }),
    ]),
    named("open", "Open Model", "Open Model", [
      select("variant", [
        ["t3:default", "Default"],
        ["max", "Max"],
      ]),
    ]),
    named("bare", "Bare Model", "Bare Model", [select("variant", [["max", "Max"]])]),
  ],
};
const chosen = (model, options) => ({
  instanceId: "one",
  model,
  options: Object.entries(options).map(([id, value]) => ({ id, value })),
});

const slugs = [
  "gpt-5.4",
  "gpt-5.3-codex-spark",
  "openai/gpt-6-mini",
  "claude-opus-4-6",
  "claude-opus-5[1m]",
  "claude-sonnet-4-5-20250929",
  "claude-haiku-4-5[1m]",
  "anthropic/claude-fable-5-2",
  "gemini-3-pro",
  "grok-4",
  "composer-2.5",
  "o3-mini",
  "my-own-model",
].map((slug) => ({ slug, name: web.formatModelSlugName(slug) }));

const efforts = [
  ["claudeAgent", "claude-opus-5-5", chosen("claude-opus-5-5", { effort: "high" })],
  ["claudeAgent", "claude-opus-5-5", chosen("claude-opus-5-5", {})],
  ["claudeAgent", "claude-opus-5-5", chosen("claude-opus-5-5", { effort: "ultracode" })],
  ["claudeAgent", "claude-opus-5-5", chosen("claude-opus-5-5", { effort: "gone" })],
  ["claudeAgent", "claude-opus-5-5", chosen("claude-sonnet-5-5", { effort: "high" })],
  ["claudeAgent", "claude-sonnet-5-5", chosen("sonnet", { effort: "low" })],
  ["claudeAgent", "claude-sonnet-5-5", chosen("Claude Sonnet 5.5", { effort: "low" })],
  ["claudeAgent", "claude-haiku-5-5", chosen("claude-haiku-5-5", { effort: "low" })],
  ["claudeAgent", "claude-opus-5[1m]", chosen("claude-opus-5[1m]", { effort: "high" })],
  ["claudeAgent", "claude-opus-5[1m]", chosen("claude-opus-5[1m]", {})],
  ["codex", "gpt-5.4", chosen("5.4", { reasoningEffort: "high" })],
  ["codex", "gpt-5.3-codex", chosen("gpt-5.3-codex", { thinking: "on", depth: "2" })],
  ["codex", "gpt-5.3-codex", chosen("gpt-5.3-codex", { thinking: "on" })],
  ["codex", "open", chosen("open", {})],
  ["codex", "open", chosen("open", { variant: "max" })],
  ["codex", "open", chosen("open", { variant: "gone" })],
  ["codex", "bare", chosen("bare", {})],
  ["codex", "bare", chosen("bare", { variant: true })],
].map(([driverKind, slug, selection]) => ({
  driver: driverKind,
  slug,
  selection,
  effort: web.formatSubagentEffort({
    modelSlug: slug,
    modelSelection: selection,
    provider: { driver: driverKind, models: MODELS[driverKind] },
  }),
}));

const stated = [
  [null, { effort: "high" }],
  ["claude-opus-5-5", { effort: "xhigh" }],
  ["claude-opus-5-5", { effort: "gone" }],
  ["gpt-5.3-codex", { thinking: "on", depth: "2" }],
  ["gpt-5.4", { effort: "high", reasoningEffort: "low" }],
  ["open", { variant: "t3:default" }],
  [null, { fastMode: true }],
].map(([slug, options]) => {
  const descriptors = Object.values(MODELS)
    .flat()
    .find((model) => model.slug === slug)?.capabilities.optionDescriptors;
  return {
    slug,
    selection: chosen(slug ?? "unlisted", options),
    effort: web.formatSelectedEffort(chosen(slug ?? "unlisted", options), descriptors),
  };
});

const shell = (projectId, worktreePath, branch = null) => ({ projectId, worktreePath, branch });
const project = (id, title, workspaceRoot) => ({ id, title, workspaceRoot });
const home = project("p", "Lighthouse", "/work/lighthouse");
const other = project("q", "Harbour", "/work/harbour/");
const metadata = [
  ["claudeAgent", "claude-opus-5-5", "claude-opus-5-5", shell("p", null), shell("p", null), home],
  ["claudeAgent", null, "sonnet", shell("p", null), shell("p", "/work/trees/wick", "fix/wick"), home],
  ["claudeAgent", "claude-opus-5[1m]", "claude-opus-5-5", shell("p", null), shell("p", "/w/oil"), home],
  ["claudeAgent", "  ", null, shell("p", null), shell("q", null), other],
  [null, "gpt-5.4", null, shell("p", "/w/a"), shell("q", "/w/b", "main"), other],
  ["codex", null, null, shell("p", "/w/a"), shell("p", "/w/a", "main"), home],
].map(([driverKind, model, selected, parent, child, childProject]) => {
  const input = {
    model,
    modelSelection: selected === null ? undefined : { model: selected },
    provider: driverKind === null ? null : { driver: driverKind, models: MODELS[driverKind] },
    parentThread: parent,
    childThread: child,
    parentProject: home,
    childProject,
  };
  const found = web.resolveSubagentMetadata(input);
  return {
    driver: driverKind,
    model,
    selected,
    parent,
    child,
    childProject,
    label: found.modelLabel,
    rows: found.workspace.map((row) => `${row.label}: ${row.value}`),
  };
});

const texts = [
  ["completed", "The lamp is **lit**.\n\n- turns once", "Reading the lamp"],
  ["running", "The lamp is lit.", "Reading the lamp"],
  ["running", "An older answer", "   "],
  ["failed", null, "# Trying\n\nthe `ladder`"],
  ["cancelled", "Child task ended with status cancelled.", null],
  ["completed", "", ""],
  ["completed", "word ".repeat(80), null],
  ["completed", "a".repeat(280), null],
  ["completed", "a".repeat(281), null],
  ["completed", `${"a".repeat(278)}  bc`, null],
  ["completed", `${"a".repeat(279)}é́`, null],
  ["completed", `${"a".repeat(276)}👩‍👩‍👧 end`, null],
  ["completed", `${"a".repeat(279)}👍🏽`, null],
  ["completed", `${"a ".repeat(139)}ab cd`, null],
].map(([status, result, progress]) => ({
  status,
  result,
  progress,
  preview: web.subagentCardPreview({ status, result, progress }),
}));

const fast = { id: "fastMode", label: "Fast mode", type: "boolean" };
const tier = (...choices) => select("serviceTier", choices);
const normal = ["default", "Standard", true];
const speedCases = [
  [[fast], { fastMode: true }],
  [[fast], { fastMode: false }],
  [[fast], {}],
  [[effort, fast], { effort: "high", fastMode: true }],
  [[tier(normal, ["fast", "Fast"])], { serviceTier: "fast" }],
  [[tier(normal, ["priority", "Priority"])], { serviceTier: "priority" }],
  [[tier(normal, ["ultrafast", "Turbo"])], { serviceTier: "ultrafast" }],
  [[tier(normal, ["own-1", "Fast"], ["own-2", "Ultrafast"])], { serviceTier: "own-1" }],
  [[tier(normal, ["own-1", "Fast"], ["own-2", "Ultrafast"])], { serviceTier: "own-2" }],
  [[tier(normal, ["flex", "Flex"])], { serviceTier: "flex" }],
  [[tier(normal, ["fast", "Fast"])], { serviceTier: "default" }],
  [[tier(normal, ["fast", "Fast"])], { serviceTier: "gone" }],
  [[tier(normal, ["fast", "Fast"])], {}],
  [[fast, tier(normal, ["fast", "Fast"])], { fastMode: false, serviceTier: "fast" }],
  [[fast, tier(normal, ["fast", "Fast"])], { serviceTier: "fast" }],
  [[tier(normal, ["fast", "Fast"]), fast], { serviceTier: "default", fastMode: true }],
  [[tier(normal, ["flex", "Flex"]), fast], { serviceTier: "flex", fastMode: true }],
  [[effort], { fastMode: true }],
].map(([descriptors, options]) => ({
  descriptors,
  options,
  speed: web.cardSpeed(
    {},
    { capabilities: { optionDescriptors: descriptors } },
    chosen("any", options),
  ),
}));

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/agent-model.json", import.meta.url),
  `${JSON.stringify({ models: MODELS, slugs, efforts, stated, metadata, texts, speeds: speedCases }, null, 1)}\n`,
);
