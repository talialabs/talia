// Writes expected/writers.json: which models the web app's settings offer for writing a text, and
// what they show for the chosen one, from its own code: `useTextGenerationTargets`,
// `getTextGenerationModelOptionsByInstance` and `resolveAppModelSelectionState`.
// Needs `. scripts/upstream-env.sh`, then `node writers.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source, withPackages } from "./web.mjs";

/** The text of `name`, a function of `text` that ends at the start of a line. */
function func(text, name) {
  const found = text.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"));
  if (!found) throw new Error(`not in the web app: ${name}`);
  return `export ${found[0].replace(/^export /, "")}`;
}

/** `text` with each of `changes` made, which all have to be there. */
function changed(text, changes) {
  for (const [from, to] of changes) {
    if (!text.includes(from)) throw new Error(`not in the web app: ${from}`);
    text = text.replace(from, to);
  }
  return text;
}

const STATE = source("apps/web/src/components/chat/composerProviderState.tsx");
const MODELS = source("apps/web/src/providerModels.ts");
const GENERATORS = source("apps/web/src/textGenerators.ts");
const FILES = {
  "providerModels.ts": MODELS,
  "providerInstances.ts": source("apps/web/src/providerInstances.ts"),
  "modelOrdering.ts": source("apps/web/src/modelOrdering.ts"),
  "composerProviderState.ts": `
import {
  buildExplicitProviderOptionSelectionsFromDescriptors, getProviderOptionCurrentValue,
  getProviderOptionDescriptors, resolveSelectableModel, withImplicitFastModeDefault,
} from "@t3tools/shared/model";
import { getProviderModelCapabilities, keepsUnavailableModelOptions } from "./providerModels.ts";
${func(STATE, "resolveComposerOptionSelections")}
${func(STATE, "getComposerProviderState")}`,
  "modelSelection.ts": changed(source("apps/web/src/modelSelection.ts"), [
    ['"./components/chat/composerProviderState"', '"./composerProviderState.ts"'],
    ["type ClientSettings, UnifiedSettings }", "type ClientSettings, type UnifiedSettings }"],
    ["import { ModelEsque }", "import type { ModelEsque }"],
    ['from "./providerModels"', 'from "./providerModels.ts"'],
    ['from "./providerInstances"', 'from "./providerInstances.ts"'],
    ['from "./modelOrdering"', 'from "./modelOrdering.ts"'],
  ]),
  // The hook reads the lists that `lists` has instead of asking a server for them.
  "targets.ts": `
import { ProviderDriverKind, ProviderInstanceId } from "@t3tools/contracts";
import { deriveProviderInstanceEntries, providerInstanceEntriesFor } from "./providerInstances.ts";
let lists = {};
export const answer = (next) => { lists = next; };
const msg = (text) => (Array.isArray(text) ? text[0] : typeof text === "string" ? text : msg);
const useMessages = () => (text) => text;
const useAtomValue = (value) => value;
const textGeneratorCatalogAtom = (keys) => JSON.parse(keys).map((key) => {
  const list = lists[JSON.parse(key)[1]];
  if (!list) return { _tag: "Initial" };
  return list.failed ? { _tag: "Failure", cause: list.failed } : { _tag: "Success", value: list.models };
});
const AsyncResult = { initial: () => ({ _tag: "Initial" }), isSuccess: (one) => one._tag === "Success" };
const formatEnvironmentQueryError = (cause) => cause;
${GENERATORS.slice(GENERATORS.indexOf("export const TEXT_GENERATOR_PRESETS"), GENERATORS.indexOf("type ModelsKey")).replaceAll("mSource", "msg")}
${["toProviderModel", "textGeneratorSnapshot", "useTextGenerationTargets"].map((name) => func(GENERATORS, name)).join("\n")}`,
};

const level = (id, isDefault) => ({ id, label: id, ...(isDefault ? { isDefault } : {}) });
const effort = {
  optionDescriptors: [
    { id: "reasoningEffort", type: "select", label: "Effort", options: [level("low"), level("medium", true), level("high")] },
  ],
};
const model = (slug, name, rest = {}) => ({ slug, name, isCustom: false, capabilities: null, ...rest });
const mute = { supportsTextGeneration: false };
const provider = (instanceId, driver, displayName, models, rest = {}) => ({
  instanceId, driver, displayName, models, enabled: true, installed: true, status: "ready",
  auth: { status: "authenticated" }, slashCommands: [], skills: [], ...rest,
});
const codex = provider("codex", "codex", "Codex", [
  model("gpt-6-sol", "GPT-6 Sol", { isDefault: true, capabilities: effort }),
  model("gpt-6-luna", "GPT-6 Luna", { capabilities: effort }),
]);
const pi = (models, rest) => provider("pi", "pi", "Pi", models, rest);
const tide = model("sea/tide", "Tide", { ...mute, capabilities: effort });
const buoy = model("sea/buoy", "Buoy", { capabilities: effort });
const fog = model("sea/fog", "Fog", { isDefault: true });
const api = (rest = {}) => ({ kind: "openaiCompatible", baseUrl: "https://api.openai.com/v1", apiKey: "", enabled: true, ...rest });
const listed = { models: [{ id: "gpt-6-luna", name: "GPT 6 Luna" }, { id: "wave-1", name: "Wave" }] };
const on = (instanceId, model, options) => ({ instanceId, model, ...(options ? { options } : {}) });
const high = [{ id: "reasoningEffort", value: "high" }];
const sol = on("codex", "gpt-6-sol", high);

const CASES = [
  { name: "accounts alone", providers: [codex, pi([fog, buoy])], chosen: sol },
  { name: "a generator", providers: [codex], settings: { textGenerators: { openai: api() } }, lists: { openai: listed }, chosen: on("openai", "wave-1") },
  { name: "a generator that is off", providers: [codex], settings: { textGenerators: { openai: api({ enabled: false }) } }, chosen: sol },
  { name: "a list on its way", providers: [codex], settings: { textGenerators: { openai: api() } }, chosen: on("openai", "wave-1") },
  { name: "a list that failed", providers: [codex], settings: { textGenerators: { openai: api() } }, lists: { openai: { failed: "No answer." } }, chosen: on("openai", "wave-1") },
  { name: "a list without the chosen model", providers: [codex], settings: { textGenerators: { openai: api() } }, lists: { openai: listed }, chosen: on("openai", "old") },
  { name: "the model in use elsewhere", providers: [codex], settings: { textGenerators: { openai: api() } }, held: [on("openai", "wave-9")], chosen: sol },
  { name: "a generator with the id of an account", providers: [codex, pi([fog])], settings: { textGenerators: { pi: api({ label: "Mine" }) } }, lists: { pi: listed }, chosen: on("pi", "wave-1") },
  { name: "one that is off with the id of an account", providers: [codex, pi([fog])], settings: { textGenerators: { pi: api({ enabled: false }) } }, chosen: sol },
  { name: "two generators", providers: [codex], settings: { textGenerators: { openai: api(), mine: api({ baseUrl: "http://localhost:11434/v1", label: "Local" }) } }, lists: { openai: listed, mine: { models: [] } }, chosen: sol },
  { name: "an account that writes none", providers: [codex, pi([fog, buoy], mute)], chosen: sol },
  { name: "single models that write none", providers: [codex, pi([tide, buoy, fog])], chosen: sol },
  { name: "the chosen one writes none", providers: [codex, pi([tide, buoy, fog])], chosen: on("pi", "sea/tide", high) },
  { name: "its options go along", providers: [codex, pi([tide, buoy])], chosen: on("pi", "sea/tide", high) },
  { name: "an option the other lacks", providers: [codex, pi([tide, buoy])], chosen: on("pi", "sea/tide", [{ id: "reasoningEffort", value: "huge" }, { id: "other", value: true }]) },
  { name: "the default writes none", providers: [codex, pi([buoy, { ...fog, ...mute }])], chosen: on("pi", "sea/fog") },
  { name: "the person's order", providers: [pi([tide, buoy, model("sea/reef", "Reef")])], settings: { providerModelPreferences: { pi: { hiddenModels: [], modelOrder: ["sea/reef"] } } }, chosen: on("pi", "sea/tide") },
  { name: "the others are hidden", providers: [pi([tide, buoy, fog])], settings: { providerModelPreferences: { pi: { hiddenModels: ["sea/buoy", "sea/fog"], modelOrder: [] } } }, chosen: on("pi", "sea/tide") },
  { name: "none writes", providers: [codex, pi([tide])], chosen: on("pi", "sea/tide", high) },
  { name: "the program's own for texts", providers: [{ ...codex, models: [{ ...codex.models[0], ...mute }, model("gpt-6-terra", "GPT-6 Terra"), codex.models[1]] }], chosen: sol },
  { name: "that one is hidden", providers: [{ ...codex, models: [{ ...codex.models[0], ...mute }, model("gpt-6-terra", "GPT-6 Terra"), codex.models[1]] }], settings: { providerModelPreferences: { codex: { hiddenModels: ["gpt-6-luna"], modelOrder: [] } } }, chosen: sol },
  { name: "the chosen one is gone", providers: [codex, pi([buoy])], chosen: on("pi", "sea/gone", high) },
];

await withPackages(async (dir) => {
  const at = join(dir, "packages/client-runtime");
  for (const [name, text] of Object.entries(FILES)) writeFileSync(join(at, name), text);
  const load = (name) => import(pathToFileURL(join(at, name)).href);
  const [web, targets] = [await load("modelSelection.ts"), await load("targets.ts")];
  const out = CASES.map((one) => {
    // Pi is off until a person turns it on.
    const settings = { providerInstances: { pi: { driver: "pi", enabled: true } }, projectSettingsOverrides: {}, textGenerators: {}, favorites: [], providerModelPreferences: {}, ...one.settings };
    const held = [one.chosen, ...(one.held ?? [])];
    targets.answer(one.lists ?? {});
    const { providers, entries } = targets.useTextGenerationTargets({
      environmentId: "here",
      settings,
      providers: one.providers.filter((provider) => provider.supportsTextGeneration !== false),
      projectId: null,
      selections: held,
    });
    const options = web.getTextGenerationModelOptionsByInstance(settings, providers);
    const shown = web.resolveAppModelSelectionState({ ...settings, textGenerationModelSelection: one.chosen }, providers, entries);
    return {
      ...one,
      settings: one.settings ?? {},
      lists: one.lists ?? {},
      held,
      offered: entries.filter((entry) => entry.enabled).map((entry) => ({
        instance: entry.instanceId,
        driver: entry.driverKind,
        name: entry.displayName,
        models: options.get(entry.instanceId).map((option) => option.slug),
      })),
      shown,
    };
  });
  writeFileSync(new URL("expected/writers.json", import.meta.url), `${JSON.stringify(out, null, 1)}\n`);
});
