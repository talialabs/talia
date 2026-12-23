// Writes expected/provider_models.json: the list of models the web app's provider settings show for
// an instance (`ProviderModelsSection` over `deriveProviderModelsForDisplay`), the patches its
// presses send, what `applyServerSettingsPatch` makes of them, and the entry it writes when an own
// model is added or removed. Run from the web app's own code. Needs `. scripts/upstream-env.sh`,
// then `node provider_models.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source, withPackages } from "./web.mjs";

const SECTION = source("apps/web/src/components/settings/ProviderModelsSection.tsx");
const CARD = source("apps/web/src/components/settings/ProviderInstanceCard.tsx");
const PANEL = source("apps/web/src/components/settings/ProviderSettingsPanel.tsx");

/** The source from `from` up to `to`, which must both be there. */
function between(text, from, to) {
  const start = text.indexOf(from);
  const end = text.indexOf(to, start + from.length);
  if (start < 0 || end < 0) throw new Error(`not in the web app: ${from} … ${to}`);
  return text.slice(start, end);
}

/** What stands in the braces of `name={…}`. */
function prop(text, name) {
  const start = text.indexOf(`${name}={`) + name.length + 2;
  if (start < name.length + 2) throw new Error(`no prop ${name}`);
  let depth = 1;
  let at = start;
  for (; depth > 0; at += 1) depth += text[at] === "{" ? 1 : text[at] === "}" ? -1 : 0;
  return text.slice(start, at - 1);
}

const panel = between(PANEL, "      hiddenModels={hiddenModels}\n      favoriteModels={favoriteModels}", "onInstallRecommended=");

const PROGRAM = `
import { isReasoningControl } from "@t3tools/client-runtime/model-traits";
import { normalizeCustomModelSlug, readCustomModelEntries, toCustomModelSetting } from "@t3tools/shared/model";
import { applyServerSettingsPatch } from "@t3tools/shared/serverSettings";
import { DEFAULT_SERVER_SETTINGS } from "@t3tools/contracts/settings";
import * as Arr from "effect/Array";
import * as Result from "effect/Result";
import { sortModelsForProviderInstance } from "./web_ordering.ts";

const msg = (text) => text;
const gt = (first, ...values) =>
  Array.isArray(first)
    ? first.reduce((all, part, at) => all + part + (at < values.length ? Object.values(values[at])[0] : ""), "")
    : gt;
const useStableCallback = (callback) => callback;
const MAX_CUSTOM_MODEL_LENGTH = ${/MAX_CUSTOM_MODEL_LENGTH = (\d+)/.exec(source("apps/web/src/modelSelection.ts"))[1]};
const FILTER_THRESHOLD = ${/const FILTER_THRESHOLD = (\d+)/.exec(SECTION)[1]};

${between(SECTION, "const PROVIDER_ALIAS_SLUGS", "interface ProviderModelsSectionProps")}
${between(CARD, "function nextConfigBlobWithValue", "function ProviderAuthEmail")}
${between(PANEL, "function modelListChanges", "function providerConfigString")}

export async function run(one) {
  const settings = { ...DEFAULT_SERVER_SETTINGS, ...one.settings };
  const instanceId = "one";
  const instance = settings.providerInstances?.[instanceId] ?? { driver: "codex" };
  const driverKind = instance.driver;
  const stored = instance.config !== null && typeof instance.config === "object" ? instance.config.customModels : undefined;
  const customModels = driverKind === "antigravity" ? [] : readCustomModelEntries(stored);
  const models = deriveProviderModelsForDisplay({ liveModels: one.reported, customModels });
  const preferences = settings.providerModelPreferences?.[instanceId];
  const hiddenModels = preferences?.hiddenModels ?? [];
  const modelOrder = preferences?.modelOrder ?? [];
  const favorites = settings.favorites ?? [];
  const favoriteModels = favorites.filter((f) => f.provider === instanceId).map((f) => f.model);
  const heldPlacements = new Map(one.held ?? []);

  const patches = [];
  const actions = {
    updateModelPreferences: (patch) => {
      if (Object.values(patch).some((v) => !Array.isArray(v) || v.length > 0)) patches.push(patch);
    },
    // \`useToggleEnvironmentModelFavorite\`: the desired state, the opposite of what is there.
    toggleModelFavorite: (provider, model) =>
      patches.push({ setModelFavorites: [{ provider, model, favorite: !favorites.some((f) => f.provider === provider && f.model === model) }] }),
  };
  const onHiddenModelsChange = ${prop(panel, "onHiddenModelsChange")};
  const onToggleFavorite = ${prop(panel, "onToggleFavorite")};
  const onFavoriteModelsChange = ${prop(panel, "onFavoriteModelsChange")};
  const onModelOrderChange = ${prop(panel, "onModelOrderChange")};

  let written;
  const onChange = async (next) => {
    const config = nextConfigBlobWithValue(instance.config, "customModels", next.map(toCustomModelSetting));
    const { config: _omit, ...rest } = instance;
    written = { ...rest, config };
    return true;
  };
  const canManageCustomModels = true;
  const canWritePreferences = true;
  const isSaving = false;
  const editingSlug = null;
  const input = one.type ?? "";
  const filter = "";
  const addAttemptRef = { current: 0 };
  const editAttemptRef = { current: 0 };
  const scrollToSlugRef = { current: null };
  let error = null;
  const setError = (next) => { error = next; };
  const setInput = () => {}, setIsSaving = () => {}, setIsAdding = () => {}, setFilter = () => {};
  const setEditingSlug = () => {}, setHeldPlacements = () => {};

${between(SECTION, "  const hiddenModelSet = new Set(hiddenModels);", "  // A model added or moved lands")}
${between(SECTION, "  const builtInModels = models.filter", "  const handleAdd = async")}
${between(SECTION, "  const handleAdd = async", "  const renderRow")}

  const rows = displayModels.map((model, index) => {
    const group = groupOf(model);
    const previousModel = displayModels[index - 1];
    const nextModel = displayModels[index + 1];
    const capLabels = describeModelCapabilities(model, flagMissingReasoning, (text) => text);
    return {
      slug: model.slug,
      name: model.name,
      custom: model.isCustom,
      group,
      hidden: ${prop(SECTION, "isHidden")},
      details: [model.name !== model.slug ? model.slug : null, model.isCustom ? "custom" : null, ...capLabels].filter((p) => p !== null),
      up: ${prop(SECTION, "canMoveUp")},
      down: ${prop(SECTION, "canMoveDown")},
    };
  });

  const bulk = () => {
${between(SECTION, "                setHeldPlacements(new Map());", "              }}\n            >")}
  };
  let bulkShown = null;
  if (builtInModels.length > 0) {
    bulk();
    bulkShown = { label: allBuiltInModelsHidden ? "Enable all" : "Disable all", patch: patches.pop() };
  }

  const filters = (one.filters ?? []).map((typed) => {
    const normalizedFilter = typed.trim().normalize("NFC").toLowerCase();
    const isFiltering = showFilter && normalizedFilter.length > 0;
    const left = isFiltering
      ? displayModels.filter((model) =>
          model.name.normalize("NFC").toLowerCase().includes(normalizedFilter) ||
          model.slug.normalize("NFC").toLowerCase().includes(normalizedFilter))
      : displayModels;
    return { typed, left: left.map((model) => model.slug) };
  });

  const press = one.press;
  if (press?.kind === "show") setHidden(press.slug, !press.shown);
  if (press?.kind === "star") handleToggleFavorite(press.slug);
  if (press?.kind === "move") handleMove(press.slug, press.down ? 1 : -1);
  if (press?.kind === "bulk") bulk();
  if (press?.kind === "remove") handleRemove(press.slug);
  if (one.type !== undefined) await handleAdd();
  if (one.remove !== undefined) handleRemove(one.remove);

  let after = settings;
  for (const patch of patches) after = applyServerSettingsPatch(after, patch);
  return {
    rows,
    canFilter: showFilter,
    filters,
    bulk: bulkShown,
    patches,
    after: { providerModelPreferences: after.providerModelPreferences ?? {}, favorites: after.favorites ?? [] },
    error,
    entry: written,
  };
}
`;

const select = (id, options, rest = {}) => ({
  id,
  label: id,
  type: "select",
  options: options.map((option) => (typeof option === "string" ? { id: option, label: option } : option)),
  ...rest,
});
const flag = (id) => ({ id, label: id, type: "boolean" });
const model = (slug, name, descriptors, rest = {}) => ({
  slug,
  name,
  isCustom: false,
  capabilities: descriptors === null ? null : { optionDescriptors: descriptors },
  ...rest,
});

const MIXED = [
  model("astra", "Astra", [select("reasoningEffort", ["low", "high"]), select("serviceTier", [{ id: "fast", label: "Quick" }])]),
  model("sol", "Sol", [select("thought_level", ["on"]), flag("fastMode")]),
  model("luna", "Luna", []),
  model("mini", "mini", null),
  model("default", "Default", []),
  model("auto", "Auto", []),
  model("own-role", "Own role", [select("depth", ["a"], { role: "reasoning" })]),
  model("tiered", "Tiered", [select("serviceTier", [{ id: "x", label: "Fast" }])]),
  model("slow", "Slow", [select("serviceTier", ["flex"]), flag("thinking")]),
  model("reported-own", "reported-own", [flag("fastMode")], { isCustom: true }),
  model("old", "Old", [], { isLegacy: true }),
];
const OWN = [
  "  typed-own  ",
  { slug: "named-own", name: "  My model " },
  { slug: "optioned", capabilities: { optionDescriptors: [select("effort", ["low"])] } },
  { slug: "typed-own", name: "Second time" },
  "astra",
  "reported-own",
  "   ",
  7,
  { name: "no slug" },
  { slug: "plain", name: "plain", capabilities: { optionDescriptors: [] } },
];

const settings = ({ driver = "codex", own, hidden, order, favourites, config } = {}) => ({
  providerInstances: {
    one: {
      driver,
      displayName: "One",
      ...(config !== undefined ? { config } : own !== undefined ? { config: { binaryPath: "bin", customModels: own } } : {}),
    },
  },
  ...(hidden || order ? { providerModelPreferences: { one: { hiddenModels: hidden ?? [], modelOrder: order ?? [] } } } : {}),
  ...(favourites ? { favorites: [...favourites.map((m) => ({ provider: "one", model: m })), { provider: "other", model: "astra" }] } : {}),
});

const CHOSEN = settings({
  own: OWN,
  hidden: ["luna", "old", "typed-own", "gone-hidden"],
  order: ["sol", "named-own", "luna", "astra", "sol"],
  favourites: ["tiered", "gone", "optioned"],
});
const MANY = Array.from({ length: 10 }, (_, at) => model(`model-${at}`, `Model ${at}`, []));
const ACCENTS = [...MANY, model("cafe", "Café ΟΔΟΣ", []), model("turk", "İstanbul", [])];

const LISTS = [
  { name: "as reported", reported: MIXED, settings: settings() },
  { name: "chosen", reported: MIXED, settings: CHOSEN },
  { name: "switched since opened", reported: MIXED, settings: CHOSEN, held: [["astra", true], ["luna", false], ["tiered", true], ["typed-own", true]] },
  { name: "nobody reasons", reported: [model("a", "a", []), model("b", "b", [])], settings: settings() },
  { name: "eight", reported: MANY.slice(0, 8), settings: settings(), filters: ["model-1"] },
  {
    name: "more than eight",
    reported: ACCENTS,
    settings: settings({ own: ["extra"], favourites: ["gone"] }),
    filters: ["", "  ", " MODEL 1 ", "model-", "Café", "café", "οδος", "οδοσ", "İ", "i̇s", "gone", "nothing"],
  },
  { name: "only a favourite", reported: [], settings: settings({ favourites: ["gone"] }) },
  { name: "nothing", reported: [], settings: settings() },
  { name: "all hidden", reported: MANY.slice(0, 3), settings: settings({ hidden: ["model-0", "model-1", "model-2"], own: ["mine"] }) },
  { name: "only own", reported: [], settings: settings({ own: ["mine"] }) },
  { name: "antigravity", reported: MIXED, settings: settings({ driver: "antigravity", own: ["left-over"] }) },
];

const press = (name, kind, rest = {}) => ({ name, reported: MIXED, settings: CHOSEN, press: { kind, ...rest } });
const PRESSES = [
  press("hide", "show", { slug: "astra", shown: false }),
  press("show", "show", { slug: "luna", shown: true }),
  press("already shown", "show", { slug: "astra", shown: true }),
  press("star", "star", { slug: "astra" }),
  press("unstar", "star", { slug: "tiered" }),
  press("down", "move", { slug: "sol", down: true }),
  press("up", "move", { slug: "astra", down: false }),
  press("up among favourites", "move", { slug: "optioned", down: false }),
  press("over the end of the favourites", "move", { slug: "named-own", down: false }),
  press("disable all", "bulk"),
  { name: "enable all", reported: MANY.slice(0, 3), settings: settings({ hidden: ["model-0", "model-1", "model-2", "kept"] }), press: { kind: "bulk" } },
  press("remove an ordered one", "remove", { slug: "named-own" }),
  press("remove a favourite", "remove", { slug: "optioned" }),
  { name: "remove with nothing chosen", reported: [], settings: settings({ own: ["mine"] }), press: { kind: "remove", slug: "mine" } },
];

const add = (name, type, rest = {}) => ({ name, reported: MIXED, settings: settings(rest), type });
const remove = (name, slug, rest = {}) => ({ name, reported: MIXED, settings: settings(rest), remove: slug });
const OWN_CASES = [
  add("the first", "  claude-next \t"),
  add("beside the others", "new-one", { own: OWN }),
  add("over a config that is none", "new-one", { config: "nonsense" }),
  add("nothing typed", "   "),
  add("built in", " astra ", { own: OWN }),
  add("one the server calls own", "reported-own"),
  add("saved", "named-own", { own: OWN }),
  add("256 units", "x".repeat(254) + "🎈"),
  add("257 units", "x".repeat(255) + "🎈"),
  add("case is kept", "Astra"),
  remove("one of several", "named-own", { own: OWN }),
  remove("the last", "mine", { own: ["mine"] }),
];

await withPackages(async (dir) => {
  const at = join(dir, "packages/shared");
  writeFileSync(join(at, "web_ordering.ts"), source("apps/web/src/modelOrdering.ts"));
  writeFileSync(join(at, "web_provider_models.ts"), PROGRAM);
  const { run } = await import(pathToFileURL(join(at, "web_provider_models.ts")).href);
  const lists = [];
  for (const one of LISTS) {
    const { rows, canFilter, filters, bulk } = await run(one);
    lists.push({ ...one, held: one.held ?? [], rows, canFilter, filters, bulk });
  }
  const presses = [];
  for (const one of PRESSES) {
    const { patches, after } = await run(one);
    presses.push({ ...one, patches, after });
  }
  const own = [];
  for (const one of OWN_CASES) {
    const { error, entry } = await run(one);
    own.push({ ...one, error, ...(error === null ? { entry } : {}) });
  }
  writeFileSync(new URL("expected/provider_models.json", import.meta.url), `${JSON.stringify({ lists, presses, own }, null, 1)}\n`);
});
