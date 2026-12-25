// Writes expected/effort-button.json: what refurnish's effort button says of a model's options,
// with its levels named: its own `buildTraitsTriggerDisplay` and `getTraitsSpeedDisplay`, and
// the lines of `describeComposerEffort` that pick the words.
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
    "getProviderOptionCurrentValue", "getProviderOptionCurrentLabel"].map((name) => fn(shared, name)),
  pick(traits, "^const REASONING_DESCRIPTOR_IDS[\\s\\S]*?;\\n"),
  ...["isReasoningControl", "isReasoningSelect", "buildTraitsTriggerDisplay"].map((name) =>
    fn(traits, name)),
  fn(speed, "getTraitsSpeedDisplay"),
  fn(traits, "selectableProviderOptionChoices"),
  fn(picker, "isReasoningMenuOption"),
  fn(picker, "isComposerModelOption"),
  fn(button, "splitSpeed"),
  fn(button, "columnControls"),
  `export function said(caps, options) {
     const resolve = mSource;
     const all = getProviderOptionDescriptors({ caps, selections: options });
     const visibility = {
       descriptors: all,
       selectDescriptors: all.filter((one) => one.type === "select"),
       booleanDescriptors: all.filter((one) => one.type === "boolean"),
       ultrathinkPromptControlled: false,
       primarySelectDescriptor: null,
     };
     const traits = { reportedModelSelection: null };
     const modelSelection = { instanceId: "one", model: "m", options };
     ${lines("const reasoning =", "if (descriptors.length === 0)")}
     if (descriptors.length === 0) {
       if (!visibility.descriptors.some(isComposerModelOption)) return null;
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

const dir = mkdtempSync(join(tmpdir(), "effort-button-"));
try {
  writeFileSync(join(dir, "button.ts"), program);
  const upstream = await import(join(dir, "button.ts"));
  const cases = CASES.map(([descriptors, options]) => ({
    descriptors,
    options,
    said: upstream.said({ optionDescriptors: descriptors }, options),
  }));
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/effort-button.json", import.meta.url), `${JSON.stringify(cases, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
