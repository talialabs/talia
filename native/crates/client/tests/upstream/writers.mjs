// Writes expected/writers.json: which models the web app's settings offer for writing a text, and
// what they show for the chosen one, from its own code: `useTextGenerationTargets`,
// `getTextGenerationModelOptionsByInstance` and `resolveAppModelSelectionState`.
// Needs `. scripts/upstream-env.sh`, then `node writers.mjs`.
import { writeFileSync } from "node:fs";
import { withPackages } from "./web.mjs";
import {
  api, buoy, codex, fog, high, listed, loader, model, mute, on, pi, sol, tide,
} from "./setting_models.mjs";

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
  const load = loader(dir);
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
