// Writes expected/model-switch.json: what the redesigned web app says under a sent message that went
// to another model, account or effort than the one before: its own `resolveSwitchNote` and
// `switchNoteDetails` for a message's `modelSwitch`.
// Needs `. scripts/upstream-env.sh`, then `node model-switch.mjs`.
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
  return found[0].replace(/^export /, "");
};
const fn = (source, name) => pick(source, `^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`);

const shared = read("packages/shared/src/model.ts");
const handoff = read("packages/client-runtime/src/handoff.ts");
const traits = read("packages/client-runtime/src/modelTraits.ts");
const execution = read("packages/client-runtime/src/state/threadExecution.ts");

const program = [
  read("packages/provider-core/src/modelShortName.ts").replace(/^export /gm, ""),
  `const msg = (words) => words;`,
  // The families a driver's own names begin with, and its name (\`providerClients.ts\`).
  `const FAMILIES = { codex: ["GPT-", "GPT "], claudeAgent: ["Claude "], cursor: ["Grok "] };
   const resolveModelShortName = (model, driver) => model.shortName || modelShortName(model.name, FAMILIES[driver] ?? []);
   // Every account of the cases has a name of its own.
   const resolveProviderInstanceDisplayName = (provider) => provider.displayName;`,
  pick(execution, "^export const REASONING_EFFORT_OPTION_IDS[\\s\\S]*?;\\n"),
  pick(shared, "^(export )?const DEFAULT_VARIANT_CHOICE_ID[\\s\\S]*?;\\n"),
  ...["formatModelSlugName", "getRawSelectionValueById", "getProviderOptionSelectionValue",
    "getProviderOptionStringSelectionValue", "getModelSelectionStringOptionValue", "getReportedOptionValue",
    "getProviderOptionCurrentValue"].map((name) => fn(shared, name)),
  ...["isReasoningControl", "isReasoningSelect"].map((name) => fn(traits, name)),
  ...["resolveSwitchSelections", "resolveSwitchNote", "switchNoteDetails", "normalizeLabel", "resolveSwitchEndpoint",
    "displaySwitchModelName", "resolveEffort"].map((name) => fn(handoff, name)),
  pick(handoff, "^const statedEffortLabel[\\s\\S]*?;\\n"),
  `export { resolveSwitchNote, switchNoteDetails };`,
].join("\n");

const effort = (id, levels) => ({
  optionDescriptors: [
    {
      id,
      label: "Effort",
      type: "select",
      options: levels.map((level) => ({
        id: level.replace("*", ""),
        label: level.replace("*", "").replace(/^./, (first) => first.toUpperCase()),
        ...(level.endsWith("*") ? { isDefault: true } : {}),
      })),
    },
  ],
});
const claude = [
  { slug: "claude-opus-5-5", name: "Claude Opus 5.5", capabilities: effort("effort", ["low", "high*", "xhigh"]) },
  { slug: "claude-haiku-4-5", name: "Claude Haiku 4.5" },
  { slug: "claude-sonnet-5-5", name: "Claude Sonnet 5.5", shortName: "Sonnet", capabilities: effort("effort", ["low", "medium*"]) },
];
const providers = [
  { instanceId: "claudeAgent", driver: "claudeAgent", displayName: "Lamp", models: claude },
  { instanceId: "claude_work", driver: "claudeAgent", displayName: "Desk", models: claude },
  { instanceId: "codex", driver: "codex", displayName: "Codex", models: [
    { slug: "gpt-6-sol", name: "GPT-6 Sol", capabilities: effort("reasoningEffort", ["low", "medium*"]) },
  ] },
];
const on = (instanceId, model, options = {}) => ({
  instanceId,
  model,
  options: Object.entries(options).map(([id, value]) => ({ id, value })),
});
const CASES = [
  [on("claudeAgent", "claude-haiku-4-5"), on("claudeAgent", "claude-opus-5-5")],
  [on("claudeAgent", "claude-opus-5-5", { effort: "low" }), on("claudeAgent", "claude-opus-5-5", { effort: "xhigh" })],
  [on("claudeAgent", "claude-opus-5-5"), on("claudeAgent", "claude-opus-5-5", { effort: "high" })],
  [on("claudeAgent", "claude-opus-5-5"), on("claudeAgent", "claude-opus-5-5", { effort: "low" })],
  [on("claudeAgent", "claude-opus-5-5"), on("claudeAgent", "claude-opus-5-5", { fastMode: true })],
  [on("claudeAgent", "claude-opus-5-5"), on("claudeAgent", "claude-sonnet-5-5", { effort: "low" })],
  [on("claudeAgent", "claude-opus-5-5"), on("claude_work", "claude-opus-5-5")],
  [on("claudeAgent", "claude-opus-5-5"), on("claude_work", "claude-haiku-4-5")],
  [on("claudeAgent", "claude-opus-5-5"), on("codex", "gpt-6-sol")],
  [on("claudeAgent", "claude-opus-3", { effort: "low" }), on("claudeAgent", "claude-opus-5-5")],
  [on("claudeAgent", "claude-opus-3", { effort: "high" }), on("claudeAgent", "claude-opus-5-5")],
  [on("claudeAgent", "claude-opus-3"), on("claudeAgent", "claude-opus-3", { effort: "ultrathink" })],
  [on("claudeAgent", "claude-opus-5-5", { effort: "ultrathink" }), on("claudeAgent", "claude-opus-5-5")],
  [on("gone", "my-model"), on("codex", "gpt-6-sol")],
  [on("gone", "my-model", { variant: "t3:default" }), on("gone", "my-model", { variant: "max" })],
];

const dir = mkdtempSync(join(tmpdir(), "model-switch-"));
try {
  writeFileSync(join(dir, "note.ts"), program);
  const upstream = await import(join(dir, "note.ts"));
  const cases = CASES.map(([from, to]) => {
    const note = upstream.resolveSwitchNote({ from, to }, providers);
    return {
      from,
      to,
      note: note && {
        from: note.from.label,
        to: note.to.label,
        accounts: note.providerChanged,
        detail: upstream.switchNoteDetails(note, (words) => words).transition,
      },
    };
  });
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/model-switch.json", import.meta.url), `${JSON.stringify({ providers, cases }, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
