// What `writers.mjs` and `project_accounts.mjs` share: the web app's own code for the models that
// settings offer, and made-up providers.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source } from "./web.mjs";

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
  "presentation.ts": changed(source("apps/web/src/components/settings/ProjectDefaultsSettings.logic.ts"), [
    ['import { mSource, msg } from "gt-react";', `const msg = (text, ...values) => (Array.isArray(text) ? String.raw({ raw: text }, ...values.map((one) => Object.values(one)[0])) : text);
const mSource = (text) => text;`],
    ['"../../modelSelection"', '"./modelSelection.ts"'],
    ['"../../providerInstances"', '"./providerInstances.ts"'],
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
export const effort = {
  optionDescriptors: [
    { id: "reasoningEffort", type: "select", label: "Effort", options: [level("low"), level("medium", true), level("high")] },
  ],
};
export const model = (slug, name, rest = {}) => ({ slug, name, isCustom: false, capabilities: null, ...rest });
export const mute = { supportsTextGeneration: false };
export const provider = (instanceId, driver, displayName, models, rest = {}) => ({
  instanceId, driver, displayName, models, enabled: true, installed: true, status: "ready",
  auth: { status: "authenticated" }, slashCommands: [], skills: [], ...rest,
});
export const codex = provider("codex", "codex", "Codex", [
  model("gpt-6-sol", "GPT-6 Sol", { isDefault: true, capabilities: effort }),
  model("gpt-6-luna", "GPT-6 Luna", { capabilities: effort }),
]);
export const pi = (models, rest) => provider("pi", "pi", "Pi", models, rest);
export const tide = model("sea/tide", "Tide", { ...mute, capabilities: effort });
export const buoy = model("sea/buoy", "Buoy", { capabilities: effort });
export const fog = model("sea/fog", "Fog", { isDefault: true });
export const api = (rest = {}) => ({ kind: "openaiCompatible", baseUrl: "https://api.openai.com/v1", apiKey: "", enabled: true, ...rest });
export const listed = { models: [{ id: "gpt-6-luna", name: "GPT 6 Luna" }, { id: "wave-1", name: "Wave" }] };
export const on = (instanceId, model, options) => ({ instanceId, model, ...(options ? { options } : {}) });
export const high = [{ id: "reasoningEffort", value: "high" }];
export const sol = on("codex", "gpt-6-sol", high);

/** Puts the web app's files into `dir`, from `withPackages`, and loads them by name. */
export function loader(dir) {
  const at = join(dir, "packages/client-runtime");
  for (const [name, text] of Object.entries(FILES)) writeFileSync(join(at, name), text);
  return (name) => import(pathToFileURL(join(at, name)).href);
}
