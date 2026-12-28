// Writes expected/project_accounts.json: what the web app's settings of a project come to where the
// project has accounts of its own switched off or on, from its own code: `resolveProjectSettings`,
// `useTextGenerationTargets`, `resolveDefaultModelSettingsPresentation` and what
// `SourceControlWritingSettings` does with them. `task`: `scheduledTaskDefaultModel`.
// Needs `. scripts/upstream-env.sh`, then `node project_accounts.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { withPackages } from "./web.mjs";
import {
  api, buoy, codex, effort, fog, high, loader, model, mute, on, pi, provider, sol, tide,
} from "./setting_models.mjs";

const claude = provider("claudeAgent", "claudeAgent", "Claude", [
  model("claude-opus-5-5", "Claude Opus 5.5", { isDefault: true, capabilities: effort }),
  model("claude-haiku-5-5", "Claude Haiku 5.5"),
]);
const spare = { ...codex, instanceId: "spare", displayName: "Spare" };
const words = provider("words", "opencode", "Words", [model("qwen-4", "Qwen 4")], { investigatesCheckout: false });
const every = [codex, claude, spare, words, pi([fog, buoy])];
const instances = {
  spare: { driver: "codex", enabled: true },
  words: { driver: "opencode", enabled: true },
  pi: { driver: "pi", enabled: true },
};
const [DEFAULT, TEXT, WRITER, GUIDE] = [
  "defaultModelSelection", "textGenerationModelSelection", "sourceControlWriterModelSelection", "reviewGuideModelSelection",
];
const off = (...ids) => ({ providerInstances: Object.fromEntries(ids.map((id) => [id, { enabled: false }])) });
const opus = on("claudeAgent", "claude-opus-5-5", high);
const second = on("spare", "gpt-6-sol", high);

/** `all`: the settings for all projects; `own`: the project's. */
const CASES = [
  { name: "none is off", all: { [DEFAULT]: opus, [TEXT]: sol, [WRITER]: second, [GUIDE]: opus }, own: { [TEXT]: second } },
  { name: "nothing is the project's", all: { [DEFAULT]: opus, [TEXT]: sol, [WRITER]: second } },
  { name: "one that nothing uses", all: { [DEFAULT]: opus, [TEXT]: sol }, own: off("spare") },
  { name: "its own choices", all: { [DEFAULT]: opus, [TEXT]: sol, [WRITER]: sol, [GUIDE]: opus }, own: { ...off("spare"), [DEFAULT]: second, [TEXT]: second, [WRITER]: second, [GUIDE]: second } },
  { name: "the choices for all", all: { [DEFAULT]: second, [TEXT]: second, [WRITER]: second, [GUIDE]: second }, own: off("spare") },
  { name: "the writer alone", all: { [DEFAULT]: opus, [TEXT]: sol, [WRITER]: second, [GUIDE]: second }, own: off("spare") },
  { name: "the guide goes to the writer", all: { [TEXT]: sol, [WRITER]: opus, [GUIDE]: second }, own: off("spare") },
  { name: "the text goes past the first", all: { [TEXT]: sol }, own: off("codex") },
  { name: "the text goes to an account of its own", all: { [TEXT]: sol }, own: off("codex", "claudeAgent", "pi") },
  { name: "the guide goes past one that reads nothing", all: { [TEXT]: on("words", "qwen-4"), [WRITER]: sol, [GUIDE]: sol }, own: off("codex") },
  { name: "every account", all: { [DEFAULT]: opus, [TEXT]: sol, [WRITER]: second, [GUIDE]: opus }, own: off("codex", "claudeAgent", "spare", "words", "pi") },
  { name: "every account but a generator", all: { [TEXT]: sol, [WRITER]: second, textGenerators: { openai: api() } }, own: off("codex", "claudeAgent", "spare", "words", "pi") },
  { name: "a generator is no account", all: { [TEXT]: on("openai", "wave-1"), [WRITER]: on("openai", "wave-1"), [GUIDE]: second, textGenerators: { openai: api() } }, own: off("openai", "spare") },
  { name: "a generator that is off", all: { [TEXT]: sol, textGenerators: { openai: api({ enabled: false }) } }, own: { [TEXT]: on("openai", "wave-1"), [WRITER]: on("openai", "wave-1") } },
  // The server tells of an account as on where any project has it on.
  { name: "one that only this project has on", all: { [TEXT]: sol, providerInstances: { ...instances, spare: { driver: "codex", enabled: false } } }, own: { providerInstances: { spare: { enabled: true } }, [TEXT]: second }, providers: [codex, claude, spare] },
  { name: "a model of the person's own", all: { [DEFAULT]: on("claudeAgent", "mine"), [TEXT]: sol, providerInstances: { ...instances, claudeAgent: { driver: "claudeAgent", enabled: true, config: { customModels: ["mine"] } } } }, own: off("codex"), providers: [codex, { ...claude, models: [...claude.models, model("mine", "Mine", { isCustom: true })] }, spare] },
  { name: "its default model is hidden", all: { [DEFAULT]: opus, [TEXT]: sol, providerModelPreferences: { spare: { hiddenModels: ["gpt-6-sol"], modelOrder: [] } } }, own: { [DEFAULT]: second } },
  { name: "it picks a default by itself", all: { [DEFAULT]: second, [TEXT]: sol }, own: { ...off("codex"), [DEFAULT]: null } },
  { name: "it has no writer of its own", all: { [TEXT]: second, [WRITER]: opus }, own: { ...off("spare"), [WRITER]: null } },
  { name: "the next in line writes no text", all: { [TEXT]: on("pi", "sea/tide", high), [WRITER]: second }, own: off("spare"), providers: [codex, spare, pi([tide, buoy])] },
  { name: "the writer's account writes none", all: { [TEXT]: sol, [WRITER]: on("words", "qwen-4") }, own: off("spare"), providers: [codex, spare, { ...words, ...mute }] },
  // What a scheduled task starts with where nothing is chosen, or what is chosen cannot run.
  // The text model is one that is listed: a hidden one stays named here, as the server goes on writing with it.
  { name: "a task and a hidden default", all: { [TEXT]: on("codex", "gpt-6-luna", high), providerModelPreferences: { codex: { hiddenModels: ["gpt-6-sol"], modelOrder: [] } } }, providers: [codex] },
  { name: "a task and a default further down", all: { [TEXT]: on("codex", "gpt-6-luna", high), providerModelPreferences: { codex: { hiddenModels: ["gpt-6-sol"], modelOrder: [] } } } },
  { name: "a task and the person's order", all: { [TEXT]: on("words", "b"), providerModelPreferences: { words: { hiddenModels: ["c"], modelOrder: ["c", "b"] } } }, providers: [{ ...words, models: [model("a", "A"), model("b", "B"), model("c", "C")] }] },
  { name: "a task and an older model", all: { [DEFAULT]: on("codex", "old"), [TEXT]: sol }, providers: [{ ...codex, models: [model("old", "Old", { isLegacy: true, isDefault: true }), ...codex.models] }] },
  { name: "a task and an account without a sign-in", all: { [DEFAULT]: sol, [TEXT]: sol }, providers: [{ ...codex, auth: { status: "unauthenticated" } }, claude] },
  { name: "a task and a program that is not there", all: { [DEFAULT]: sol, [TEXT]: sol }, providers: [{ ...codex, installed: false }, claude] },
  { name: "a task and a program that is not allowed", all: { [DEFAULT]: sol, [TEXT]: sol }, policy: { organization: "Example Corp", limits: { providers: { allowedDrivers: ["claudeAgent"] } } } },
];

await withPackages(async (dir) => {
  const load = loader(dir);
  const shared = (name) => import(pathToFileURL(join(dir, "packages/shared/src", name)).href);
  const [web, targets, presentation] = [await load("modelSelection.ts"), await load("targets.ts"), await load("presentation.ts")];
  const { resolveProjectSettings } = await shared("projectSettings.ts");
  const { scheduledTaskDefaultModel } = await import(pathToFileURL(join(dir, "packages/client-runtime/src/scheduledTaskModel.ts")).href);
  const { resolveReviewGuideModelSelection, resolveSourceControlWriterModelSelection } = await shared("serverSettings.ts");
  targets.answer({});
  const out = CASES.map((one) => {
    const providers = one.providers ?? every;
    const settings = {
      providerInstances: instances, textGenerators: {}, favorites: [], providerModelPreferences: {},
      [DEFAULT]: null, [TEXT]: null, [WRITER]: null, [GUIDE]: null, ...one.all,
      projectSettingsOverrides: one.own ? { p: one.own } : {},
    };
    const held = resolveProjectSettings(settings, "p").settings;
    const writing = providers.filter((provider) => provider.supportsTextGeneration !== false);
    const usable = (entries, among) => among.filter((provider) =>
      entries.some((entry) => entry.instanceId === provider.instanceId && entry.enabled && entry.isAvailable));
    const from = (selections) => targets.useTextGenerationTargets({ environmentId: "here", settings: held, providers: writing, projectId: "p", selections });
    const state = (selection, among, entries) =>
      web.resolveAppModelSelectionState({ ...held, [TEXT]: selection }, among, entries);
    const text = from([held[TEXT]]);
    const writer = from([held[WRITER], held[TEXT]]);
    const writers = usable(writer.entries, writer.providers);
    const agents = targets.useTextGenerationTargets({
      environmentId: "here", settings: { ...held, textGenerators: {} }, providers: writing.filter((provider) => provider.investigatesCheckout !== false), projectId: "p", selections: [],
    });
    const guides = usable(agents.entries, agents.providers);
    const everyone = targets.useTextGenerationTargets({ environmentId: "here", settings: { ...held, textGenerators: {} }, providers, projectId: "p", selections: [] });
    return {
      name: one.name,
      providers,
      settings,
      held: Object.fromEntries([DEFAULT, TEXT, WRITER, GUIDE].map((key) => [key, held[key]])),
      on: providers.map((provider) => provider.instanceId).filter((id) => everyone.entries.some((entry) => entry.instanceId === id && entry.enabled)),
      default: presentation.resolveDefaultModelSettingsPresentation({ entries: everyone.entries, providers, settings: held, projectId: "p" }).selection?.instanceId ?? null,
      task: scheduledTaskDefaultModel({ settings, providers, managedPolicy: one.policy }, { id: "p" }),
      ...(one.policy ? { policy: one.policy } : {}),
      note: presentation.resolveDefaultModelSettingsPresentation({ entries: everyone.entries, providers, settings: held, projectId: "p" }).providerNote,
      shown: {
        [TEXT]: state(held[TEXT], text.providers, text.entries),
        [WRITER]: held[WRITER] && state(resolveSourceControlWriterModelSelection(held, writers, "p"), writers),
        [GUIDE]: held[GUIDE] && state(resolveReviewGuideModelSelection(held, guides, "p"), guides),
      },
    };
  });
  writeFileSync(new URL("expected/project_accounts.json", import.meta.url), `${JSON.stringify(out, null, 1)}\n`);
});
