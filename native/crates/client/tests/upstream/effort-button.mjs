// Writes expected/effort-button.json: what refurnish's effort button says of a model's options,
// with its levels named: its own `buildTraitsTriggerDisplay` and `getTraitsSpeedDisplay`, and
// the lines of `describeComposerEffort` that pick the words; for a message with "ultrathink" also
// where that stands, and what the keys for the level then do (`getReasoningTraitStep`). And
// expected/saved-options.json: the same of a model that is unavailable, with only what was chosen
// for it known (`buildUnavailableModelOptionDescriptors`), and the lines its list then has.
// Needs `. scripts/upstream-env.sh`, then `node effort-button.mjs`.
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { read } from "./refurnish.mjs";

const pick = (source, pattern) => {
  const found = source.match(new RegExp(pattern, "m"));
  if (!found) throw new Error(`not in upstream: ${pattern}`);
  return found[0].replace(/^export /, "");
};
const fn = (source, name) => pick(source, `^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`);

const shared = read("packages/shared/src/model.ts");
const traits = read("packages/client-runtime/src/modelTraits.ts");
const speed = read("apps/web/src/components/chat/TraitsSpeed.tsx");
const picker = read("apps/web/src/components/chat/TraitsPicker.tsx");
const button = read("apps/web/src/components/chat/ComposerModelEffort.tsx");
const execution = read("packages/client-runtime/src/state/threadExecution.ts");

const stepping = fn(picker, "getReasoningTraitStep");
const steps = stepping.slice(stepping.indexOf("if (selected.modelIsUnavailable"));
if (steps.length >= stepping.length) throw new Error("not in upstream: getReasoningTraitStep");
const describe = fn(button, "describeComposerEffort");
const lines = (from, to) => {
  const start = describe.indexOf(from);
  const end = describe.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`not in upstream: ${from}`);
  return describe.slice(start, end);
};

const program = [
  `const msg = (words, ...values) => {
     if (!Array.isArray(words)) return typeof words === "string" ? words : msg;
     return words.reduce((all, part, at) => all + part + (at < values.length ? Object.values(values[at])[0] : ""), "");
   };
   const mSource = (words) => words;`,
  pick(execution, "^export const REASONING_EFFORT_OPTION_IDS[\\s\\S]*?;\\n"),
  pick(shared, "^(export )?const DEFAULT_VARIANT_CHOICE_ID[\\s\\S]*?;\\n"),
  ...["trimOrNull", "getRawSelectionValueById", "resolveDescriptorChoiceValue", "cloneDescriptor", "withDescriptorCurrentValue",
    "withLegacyUltracodeEffort", "getProviderOptionDescriptors", "getReportedOptionValue",
    "getProviderOptionCurrentValue", "getProviderOptionCurrentLabel",
    "buildProviderOptionSelectionsFromDescriptors", "isClaudeUltrathinkPrompt"].map((name) => fn(shared, name)),
  pick(traits, "^const REASONING_DESCRIPTOR_IDS[\\s\\S]*?;\\n"),
  ...["isReasoningControl", "isReasoningSelect", "buildTraitsTriggerDisplay", "getPromptControlledTraits",
    "getTraitSelectChange", "replaceDescriptorCurrentValue", "getDescriptorStringValue"].map((name) =>
    fn(traits, name)),
  fn(speed, "getTraitsSpeedDisplay"),
  fn(traits, "selectableProviderOptionChoices"),
  fn(picker, "readPromptUltrathink"),
  pick(picker, "^const SAVED_OPTION_LABELS[\\s\\S]*?;\\n"),
  fn(picker, "savedOptionLabel"),
  fn(picker, "buildUnavailableModelOptionDescriptors"),
  fn(picker, "isReasoningMenuOption"),
  fn(picker, "isComposerModelOption"),
  fn(button, "splitSpeed"),
  fn(button, "columnControls"),
  `const controlled = (caps, options, prompt) => {
     const descriptors = getProviderOptionDescriptors({ caps, selections: options });
     return {
       descriptors,
       selectDescriptors: descriptors.filter((one) => one.type === "select"),
       booleanDescriptors: descriptors.filter((one) => one.type === "boolean"),
       modelIsUnavailable: false,
       ...getPromptControlledTraits(descriptors, prompt, true),
     };
   };
   export function typed(caps, options, prompt) {
     const { ultrathinkPromptControlled, ultrathinkInBodyText } = controlled(caps, options, prompt);
     return ultrathinkInBodyText ? "body" : ultrathinkPromptControlled ? "prefix" : "none";
   }
   const steps = (input, selected) => {
     ${steps}
   export function step(caps, options, prompt, direction) {
     const selected = controlled(caps, options, prompt);
     const input = { instanceId: "one", model: "m", modelOptions: options, reportedModelSelection: null, prompt, direction };
     const change = steps(input, selected);
     const id = selected.selectDescriptors.find(isReasoningSelect)?.id;
     return change && { value: change.modelOptions.find((one) => one.id === id).value, prompt: change.prompt };
   }
   const unavailable = (options) => {
     const kept = options.filter((option) => option.id !== "agent" || option.value !== "plan");
     const descriptors = buildUnavailableModelOptionDescriptors(kept, mSource);
     return {
       descriptors,
       selectDescriptors: descriptors.filter((one) => one.type === "select"),
       booleanDescriptors: descriptors.filter((one) => one.type === "boolean"),
       modelIsUnavailable: true,
       ...getPromptControlledTraits(descriptors, "", true),
     };
   };
   export function saved(options) {
     const visibility = unavailable(options);
     if (visibility.descriptors.length === 0) return { said: null, lines: [] };
     const selection = { instanceId: "one", model: "m", options };
     const lines = visibility.descriptors.map((one) => [one.label, getProviderOptionCurrentLabel(one, selection, null)]);
     return { said: told(visibility, options), lines };
   }
   export const said = (caps, options, prompt) => told(controlled(caps, options, prompt), options);
   function told(visibility, options) {
     const resolve = mSource;
     const traits = { reportedModelSelection: null };
     const modelSelection = { instanceId: "one", model: "m", options };
     ${lines("const reasoning =", "if (descriptors.length === 0)")}
     if (descriptors.length === 0) {
       if (!visibility.modelIsUnavailable && !visibility.descriptors.some(isComposerModelOption)) return null;
       return { words: ["Options"], ultracode: false, detail: "Options" };
     }
     ${lines("const display =", "const glyph =")}
     // The levels are named, not drawn.
     const glyph = null, effortDisplay = "label";
     ${lines("const word =", "return {")}
     // The button's own children, in their order.
     const words = [word ?? detail, ...(fast && word ? [display.speedLabel] : [])];
     return { words, ultracode: display.ultracode, detail };
   }`,
].join("\n");

const select = (id, options, more = {}) => ({
  id,
  label: id,
  type: "select",
  options: options.map((option) => ({
    id: option.replace("*", ""),
    label: option.replace("*", "").replace(/^./, (first) => first.toUpperCase()),
    ...(option.endsWith("*") ? { isDefault: true } : {}),
  })),
  ...more,
});
const flag = (id, label, more = {}) => ({ id, label, type: "boolean", ...more });
const effort = select("effort", ["low", "high*", "max", "ultrathink"], { promptInjectedValues: ["ultrathink"] });
const claude = [effort, flag("fastMode", "Fast Mode"), flag("ultracode", "Ultracode", { currentValue: false })];
const codex = [
  select("reasoningEffort", ["low", "medium*", "high"]),
  select("serviceTier", ["default*", "fast", "ultrafast", "flex"]),
];
const set = (id, value) => ({ id, value });
const CASES = [
  [claude, []],
  [claude, [set("effort", "max")]],
  [claude, [set("effort", "ultrathink")]],
  [claude, [set("fastMode", true)]],
  [claude, [set("ultracode", true)]],
  [claude, [set("effort", "low"), set("fastMode", true), set("ultracode", true)]],
  [claude, [set("effort", "gone")]],
  [codex, []],
  [codex, [set("serviceTier", "fast")]],
  [codex, [set("reasoningEffort", "high"), set("serviceTier", "ultrafast")]],
  [codex, [set("serviceTier", "flex")]],
  [[select("reasoningEffort", ["low", "medium*"], { currentValue: "low" })], []],
  [[flag("fastMode", "Fast Mode")], []],
  [[flag("fastMode", "Fast Mode")], [set("fastMode", true)]],
  [[flag("thinking", "Thinking")], []],
  [[flag("thinking", "Thinking"), flag("fastMode", "Fast Mode")], [set("thinking", true), set("fastMode", true)]],
  [[select("depth", ["one*", "two"], { role: "reasoning" }), select("agent", ["build*", "review"])], []],
  [[select("agent", ["build*", "review"])], []],
  [[], []],
];
const asked = [effort, flag("fastMode", "Fast Mode")];
const later = [select("agent", ["build*", "review"]), effort];
const middle = select("effort", ["low", "high*", "ultrathink", "max"], { promptInjectedValues: ["ultrathink"] });
const SAVED = [
  [],
  [set("reasoningEffort", "high")],
  [set("reasoningEffort", "high"), set("serviceTier", "fast")],
  [set("serviceTier", "Fast")],
  [set("serviceTier", "default")],
  [set("effort", "max"), set("fastMode", true), set("ultracode", true)],
  [set("fastMode", false)],
  [set("variant", "low"), set("agent", "build")],
  [set("agent", "plan")],
  [set("agent", "review")],
  [set("agent", "plan"), set("thinking", true)],
  [set("someOther2Option", "x"), set("thinking_level", "low")],
];
const PROMPTS = [
  "Ultrathink: find it",
  "ultrathink:\n\u00a0\ufefffind it",
  "Ultrathink:",
  " Ultrathink: find it",
  "Please ultrathink this",
  "Ultrathink: and ULTRATHINK more",
  "ultrathinking",
  "ultrathink\u00e9",
  "ultrathin\u212a",
  "find it",
];

const dir = mkdtempSync(join(tmpdir(), "effort-button-"));
try {
  writeFileSync(join(dir, "button.ts"), program);
  const upstream = await import(join(dir, "button.ts"));
  const all = [
    ...CASES.map((one) => [...one, ""]),
    ...PROMPTS.flatMap((prompt) => [
      [asked, [], prompt],
      [asked, [set("effort", "max"), set("fastMode", true)], prompt],
      [[middle], [set("effort", "low")], prompt],
      [later, [], prompt],
      [codex, [], prompt],
    ]),
  ];
  const cases = all.map(([descriptors, options, prompt]) => {
    const caps = { optionDescriptors: descriptors };
    return {
      descriptors,
      options,
      prompt,
      said: upstream.said(caps, options, prompt),
      typed: upstream.typed(caps, options, prompt),
      up: upstream.step(caps, options, prompt, 1),
      down: upstream.step(caps, options, prompt, -1),
    };
  });
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/effort-button.json", import.meta.url), `${JSON.stringify(cases, null, 1)}\n`);
  const saved = SAVED.map((options) => ({ options, ...upstream.saved(options) }));
  writeFileSync(new URL("expected/saved-options.json", import.meta.url), `${JSON.stringify(saved, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
