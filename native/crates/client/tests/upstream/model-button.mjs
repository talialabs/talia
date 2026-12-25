// Writes expected/model-button.json: what the redesigned web app's model button says when its
// provider is off or has no list, whether it marks the model as unavailable, and when the thread's model is in no list, from its own code.
// Needs `. scripts/upstream-env.sh`, then `node model-button.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });
const pick = (source, pattern) => {
  const found = source.match(new RegExp(pattern, "m"));
  if (!found) throw new Error(`not in upstream: ${pattern}`);
  return found[0];
};
const func = (source, name) => pick(source, `^(export )?function ${name}\\([\\s\\S]*?\\n}\\n`).replace(/^export /, "");

const shared = read("packages/shared/src/model.ts");
const utils = read("apps/web/src/components/chat/providerIconUtils.ts");
const web = read("apps/web/src/providerModels.ts");
const settings = read("apps/web/src/modelSelection.ts");
const picker = read("apps/web/src/components/chat/ProviderModelPicker.tsx");
// The button's own lines: which model it shows, and the words for it.
const button = pick(picker, "^  const selectedModel =\\n[\\s\\S]*?(?=^  const withUnavailable)");

const code = [
  read("packages/provider-core/src/modelShortName.ts").replace(/^export /gm, ""),
  // The families a driver's own names begin with (`providerClients.ts`).
  `const FAMILIES = { codex: ["GPT-", "GPT "], claudeAgent: ["Claude "], antigravity: ["Gemini "], cursor: ["Grok "], muse: ["Muse "] };`,
  `const resolveModelShortName = (model, driver) => model.shortName || modelShortName(model.name, FAMILIES[driver] ?? []);`,
  ...["escapeRegExp", "stripLeadingQualifier", "getDisplayModelName", "getTriggerDisplayModelName"].map((name) => func(utils, name)),
  func(shared, "formatModelSlugName"),
  // The table of older slugs is not used by these cases.
  `const normalizeModelSlug = (model) => model.trim() || null;`,
  `const normalizeCustomModelSlug = (model) => (typeof model === "string" ? model.trim() || null : null);`,
  func(shared, "resolveSelectableModel"),
  `const ANTIGRAVITY_DEFAULT_MODEL = "antigravity-default";`,
  `const DEFAULT_MODEL_BY_PROVIDER = { antigravity: ANTIGRAVITY_DEFAULT_MODEL, acpRegistry: "default" };`,
  pick(web, "^const RUNTIME_MODEL_CATALOG_DRIVERS[\\s\\S]*?\\]\\);\\n"),
  ...["hasRuntimeModelCatalog", "isRuntimeModelDefaultAlias"].map((name) => func(web, name)),
  func(settings, "appendUnavailableDynamicModelSelection"),
  func(read("apps/web/src/components/chat/ModelPickerContent.tsx"), "resolveModelPickerSelectedModel"),
  func(read("apps/web/src/components/chat/ProviderModelPicker.logic.ts"), "retainedModelWhileProviderLocked"),
  `function words(activeEntry, selectedInstanceOptions, props) {
     const gt = (text) => text[0];
   ${button}
     return { words: triggerTitle, unavailable: selectedModel?.isUnavailable === true };
   }`,
  `export { words, formatModelSlugName, resolveSelectableModel, appendUnavailableDynamicModelSelection, hasRuntimeModelCatalog, isRuntimeModelDefaultAlias };`,
].join("\n");

const opus = { slug: "claude-opus-5-5", name: "Claude Opus 5.5", aliases: ["opus"], isDefault: true };
const haiku = { slug: "claude-haiku-5-5", name: "Claude Haiku 5.5" };
const gpt = { slug: "gpt-6-sol", name: "GPT-6 Sol", isDefault: true };
const claude = [haiku, opus];
const off = { enabled: false };
const gone = { availability: "unavailable" };
const CASES = [
  ["claudeAgent", "claude-opus-5-5", claude, {}],
  ["claudeAgent", "claude-opus-5-5", claude, off],
  ["claudeAgent", "claude-opus-5-5", claude, gone],
  ["claudeAgent", "Claude Opus 5.5", claude, off],
  ["claudeAgent", "opus", claude, {}],
  ["claudeAgent", "claude-opus-5-5", [], {}],
  ["claudeAgent", "claude-opus-5-5", [], off],
  ["claudeAgent", "claude-opus-5-5", [], gone],
  ["claudeAgent", "claude-sonnet-4-5-20250929", [], {}],
  ["claudeAgent", "claude-opus-3", claude, {}],
  ["claudeAgent", "claude-opus-3", claude, off],
  ["codex", "gpt-6-sol", [gpt], off],
  ["codex", "gpt-5-codex", [gpt], {}],
  ["codex", "gpt-5-codex", [], {}],
  ["codex", "my-model", [gpt], {}],
  ["cursor", "grok-4", [], gone],
  ["opencode", "vendor/some-model", [], off],
  ["opencode", "vendor/some-model", [{ slug: "a/b", name: "B" }], {}],
  ["pi", "openai/gpt-6", [], {}],
  ["antigravity", "antigravity-default", [], {}],
  ["antigravity", "antigravity-default", [{ slug: "g", name: "Gemini 4 Pro", aliases: ["antigravity-default"] }], {}],
  ["acpRegistry", "default", [{ slug: "m1", name: "Model One" }], {}],
  ["acpRegistry", "default", [], {}],
  ["claudeAgent", "", [], {}],
];
const SLUGS = [
  "claude-opus-5-5",
  "claude-sonnet-5",
  "claude-haiku-4-5-20251001",
  "claude-opus-4-1[1m]",
  "claude-fable-5-2",
  "claude-3-5-sonnet",
  "claude-instant-1",
  "us.anthropic/claude-opus-5-5",
  "gpt-6",
  "gpt-5.1-codex-max",
  "GPT-6-mini",
  "gemini-4-pro",
  "grok-4-fast",
  "composer-2",
  "openrouter/gpt-6-sol",
  "o4-mini",
  "my-model",
  "claude-opus",
];

const dir = mkdtempSync(join(tmpdir(), "model-button-"));
try {
  writeFileSync(join(dir, "button.ts"), code);
  const upstream = await import(join(dir, "button.ts"));
  const cases = CASES.map(([driver, slug, models, state]) => {
    const entry = { driverKind: driver, models, enabled: true, availability: "available", ...state };
    entry.isAvailable = entry.availability !== "unavailable";
    const options = upstream.appendUnavailableDynamicModelSelection([...models], models, driver, slug, []);
    const listed = upstream.resolveSelectableModel(driver, slug, options);
    // The composer replaces a model that a fixed list no longer has with the list's default.
    const replaced =
      listed === null && !upstream.hasRuntimeModelCatalog(driver) && models.length > 0
        ? (options.find((option) => option.isDefault)?.slug ?? options[0].slug)
        : null;
    const { words, unavailable } = upstream.words(entry, options, { model: replaced ?? listed ?? slug });
    return {
      driver,
      slug,
      models,
      enabled: entry.enabled,
      availability: entry.availability,
      words: words || "Choose model",
      unavailable,
      replaced: replaced !== null,
      // The model whose options the composer offers.
      model: upstream.resolveSelectableModel(driver, replaced ?? slug, models),
    };
  });
  const names = SLUGS.map((slug) => ({ slug, name: upstream.formatModelSlugName(slug) }));
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/model-button.json", import.meta.url), `${JSON.stringify({ cases, names }, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
