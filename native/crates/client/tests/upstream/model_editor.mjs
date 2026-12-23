// Writes expected/model_editor.json: what the web app's editor of an added model's name and
// options makes of a stored entry and of typed text (`customModelEditor.logic`). Run from the web
// app's own code. Needs `. scripts/upstream-env.sh`, then `node model_editor.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source, withPackages } from "./web.mjs";

const LOGIC = source("apps/web/src/components/settings/customModelEditor.logic.ts");

// The translator's functions give the English text back.
const PLAIN = `
const plain = (strings, ...values) =>
  strings.reduce((all, part, at) => all + part + (at < values.length ? Object.values(values[at])[0] : ""), "");
const msg = (first, ...values) => (Array.isArray(first) ? plain(first, ...values) : plain);
const mSource = (text) => text;
`;
const PROGRAM = LOGIC.replace(/^import \{ mSource[^\n]*"gt-react";$/m, PLAIN);
if (PROGRAM === LOGIC) throw new Error("not in the web app: the gt-react import");

const select = (id, label, options, more = {}) => ({ id, label, type: "select", options, ...more });
const choice = (id, label, more = {}) => ({ id, label, ...more });

const STORED = [
  "bare",
  { slug: "named", name: "A name" },
  { slug: "same", name: "same" },
  {
    slug: "full",
    name: "Full",
    capabilities: {
      optionDescriptors: [
        select("effort", "Reasoning", [choice("low", "Low", { isDefault: true }), choice("high", "High")], {
          currentValue: "high",
          description: "How long it thinks",
        }),
        { id: "fastMode", label: "Fast Mode", type: "boolean", currentValue: false },
        { id: "thinking", label: "Thinking", type: "boolean" },
      ],
    },
  },
  {
    slug: "defaulted",
    capabilities: {
      optionDescriptors: [
        select("effort", "Reasoning", [choice("low", "Low"), choice("high", "High", { isDefault: true })]),
        select("tier", "Speed", [choice("a", "A", { description: "first" }), choice("b", "B")], {
          currentValue: "gone",
        }),
      ],
    },
  },
  {
    slug: "injected",
    capabilities: {
      optionDescriptors: [
        select("effort", "Reasoning", [choice("high", "High"), choice("ultra", "Ultra", { isDefault: true })], {
          currentValue: "ultra",
          promptInjectedValues: ["ultra"],
          role: "reasoning",
        }),
      ],
    },
  },
];

const typed = (id, label, type, choices = [], more = {}) => ({ id, label, type, choices, ...more });
const value = (id, label = "", isDefault = false) => ({ id, label, isDefault });

const CHECKS = [
  { name: "  ", descriptors: [] },
  { name: " Spaced ", descriptors: [] },
  { name: "typed", descriptors: [] },
  { name: "", descriptors: [typed(" ", "L", "boolean")] },
  { name: "", descriptors: [typed("a", "L", "boolean"), typed(" a ", "M", "boolean")] },
  { name: "", descriptors: [typed("a", "  ", "boolean")] },
  { name: "", descriptors: [typed("a", "A", "select")] },
  { name: "", descriptors: [typed("a", "A", "select", [value(" ")])] },
  { name: "", descriptors: [typed("a", "A", "select", [value("x"), value(" x ")])] },
  { name: "", descriptors: [typed("a", "A", "boolean"), typed("b", "", "select")] },
  {
    name: "Mine",
    descriptors: [
      typed(" a ", " A ", "select", [value(" x "), value("y", " Why ", true), value("z", "  ")]),
      typed("on", "On", "boolean", [value("kept")], { currentBooleanValue: true }),
      typed("none", "None", "select", [value("x")]),
    ],
  },
];

const COPIES = ["codex", "claudeAgent"].map((driver) => ({
  driver,
  capabilities: {
    optionDescriptors: [
      select("contextWindow", "Context Window", [choice("200k", "200k", { isDefault: true })]),
      select("effort", "Reasoning", [choice("high", "High", { isDefault: true })], { currentValue: "high" }),
    ],
  },
}));

await withPackages(async (dir) => {
  const at = join(dir, "packages/shared");
  writeFileSync(join(at, "web_model_editor.ts"), PROGRAM);
  const logic = await import(pathToFileURL(join(at, "web_model_editor.ts")).href);
  const { readCustomModelEntries, toCustomModelSetting } = await import(
    pathToFileURL(join(at, "src/model.ts")).href
  );
  const wrong = (draft) => logic.validateDraft(draft, (text) => text);
  const saved = (draft) => toCustomModelSetting(logic.definitionFromDraft(draft));

  const presets = Object.entries(logic.DESCRIPTOR_PRESETS_BY_KIND).map(([driver, all]) => ({
    driver,
    presets: all
      .map((preset) => logic.resolveDescriptorPreset(preset))
      .map((preset) => ({
        id: preset.id,
        label: preset.label,
        toggle: preset.type === "boolean",
        choices: (preset.choices ?? []).map((c) => [c.id, c.label, c.isDefault === true]),
      })),
  }));
  const edits = STORED.map((stored) => {
    const [entry] = readCustomModelEntries([stored]);
    const draft = logic.draftFromDefinition(entry);
    const problem = wrong(draft);
    return { stored, name: draft.name, wrong: problem, ...(problem === null ? { saved: saved(draft) } : {}) };
  });
  const checks = CHECKS.map((one) => {
    const draft = { slug: "typed", ...one };
    const problem = wrong(draft);
    return { ...one, wrong: problem, ...(problem === null ? { saved: saved(draft) } : {}) };
  });
  const copies = COPIES.map(({ driver, capabilities }) => ({
    driver,
    capabilities,
    saved: saved({ slug: "copy", name: "", descriptors: logic.descriptorsFromCapabilities(capabilities, driver) }),
  }));
  writeFileSync(
    new URL("expected/model_editor.json", import.meta.url),
    `${JSON.stringify({ presets, edits, checks, copies }, null, 1)}\n`,
  );
});
