// Writes expected/many.json: what the redesigned web app's own code sends to each model of a
// message to several at once (`resolveMultipleModelTargets` with `getComposerProviderState`), why
// one of them takes none, the words every thread gets (`trimMessageText`), and the access mode of
// such a send (`draftSupportedRuntimeModes`, `resolveCompatibleRuntimeMode`).
// Needs `. scripts/upstream-env.sh`, then `node many.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const shared = read("packages/shared/src/model.ts");
const providers = read("apps/web/src/providerModels.ts");
const state = read("apps/web/src/components/chat/composerProviderState.tsx");
const send = read("apps/web/src/components/chat/chatViewSend.ts");
const logic = read("apps/web/src/components/ChatView.logic.ts");
const modes = read("apps/web/src/components/chat/runtimeModeConfig.ts");
const contracts = read("packages/contracts/src/model.ts");
const references = read("packages/shared/src/composerContextReferences.ts");

/** The named top-level function of a source file. */
const fn = (source, name) => {
  const found = source.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"));
  if (!found) throw new Error(`no function ${name}`);
  return found[0].replace(/^export /, "");
};
/** The named top-level constant, up to the semicolon that ends a line. */
const value = (source, name) => {
  const found = source.match(new RegExp(`^(export )?const ${name}\\b[\\s\\S]*?;\\n`, "m"));
  if (!found) throw new Error(`no const ${name}`);
  return found[0].replace(/^export /, "");
};
const literal = (source, name) => value(source, name).match(/"([^"]*)"\s*;/)[1];

const order = [...modes.match(/runtimeModeConfig[\s\S]*?\n};\n/)[0].matchAll(/^  "?([a-z-]+)"?: \{$/gm)]
  .map((found) => found[1]);
const antigravity = literal(contracts, "ANTIGRAVITY_DEFAULT_MODEL");

const program = [
  // What the pieces take from their packages.
  `const msg = (words, ...values) => Array.isArray(words)
     ? words.reduce((all, part, at) => all + part + (at < values.length ? Object.values(values[at])[0] : ""), "")
     : words;
   const mSource = (words) => words;
   const MODEL_SLUG_ALIASES_BY_PROVIDER = {};
   const createModelCapabilities = (caps) => caps;
   const ANTIGRAVITY_DEFAULT_MODEL = ${JSON.stringify(antigravity)};
   const DEFAULT_MODEL_BY_PROVIDER = { antigravity: ANTIGRAVITY_DEFAULT_MODEL, acpRegistry: "default" };
   const runtimeModeOptions = ${JSON.stringify(order)};`,
  value(references, "ATTACHMENT_ONLY_BOOTSTRAP_PROMPT"),
  value(shared, "SLASH_COMMAND_PATTERN"),
  ...[
    "trimOrNull", "cloneSelection", "getRawSelectionValueById", "cloneSelections", "createModelSelection",
    "withImplicitFastModeDefault", "resolveDescriptorChoiceValue", "cloneDescriptor",
    "withDescriptorCurrentValue", "withLegacyUltracodeEffort", "getProviderOptionDescriptors",
    "getReportedOptionValue", "getProviderOptionCurrentValue",
    "buildProviderOptionSelectionsFromDescriptors",
    "buildExplicitProviderOptionSelectionsFromDescriptors", "isClaudeUltrathinkPrompt",
    "normalizeCustomModelSlug", "normalizeModelSlug", "resolveSelectableModel", "resolvePromptInjectedEffort",
    "trimMessageText", "applyClaudePromptEffortPrefix",
  ].map((name) => fn(shared, name)),
  value(shared, "DEFAULT_VARIANT_CHOICE_ID"),
  value(providers, "EMPTY_CAPABILITIES"),
  value(providers, "RUNTIME_MODEL_CATALOG_DRIVERS"),
  ...[
    "hasRuntimeModelCatalog", "isRuntimeModelDefaultAlias", "keepsUnavailableModelOptions",
    "getProviderModelCapabilities", "withoutPlanAgentOption",
  ].map((name) => fn(providers, name)),
  ...["getComposerPromptInjectionState", "resolveComposerOptionSelections", "getComposerProviderState"]
    .map((name) => fn(state, name)),
  fn(logic, "getAntigravitySendBlockReason"),
  fn(logic, "formatOutgoingPrompt"),
  fn(send, "resolveMultipleModelTargets"),
  fn(modes, "draftSupportedRuntimeModes"),
  fn(modes, "resolveCompatibleRuntimeMode"),
  `export { resolveMultipleModelTargets, trimMessageText, ATTACHMENT_ONLY_BOOTSTRAP_PROMPT,
     draftSupportedRuntimeModes, resolveCompatibleRuntimeMode };`,
].join("\n");

const select = (id, options, more = {}) => ({
  id,
  label: id,
  type: "select",
  options: options.map((option) => ({
    id: option.replace("*", ""),
    label: option.replace("*", ""),
    ...(option.endsWith("*") ? { isDefault: true } : {}),
  })),
  ...more,
});
const flag = (id, more = {}) => ({ id, label: id, type: "boolean", ...more });
const model = (slug, name, descriptors, more = {}) => ({
  slug,
  name,
  capabilities: { optionDescriptors: descriptors },
  ...more,
});
const provider = (instanceId, driver, models, more = {}) => ({
  instanceId,
  driver,
  enabled: true,
  installed: true,
  status: "ready",
  auth: { status: "authenticated" },
  models,
  ...more,
});

const effort = select("effort", ["low", "medium*", "high", "ultrathink"], {
  promptInjectedValues: ["ultrathink"],
});
const config = {
  providers: [
    provider("claudeAgent", "claudeAgent", [
      model("opus", "Opus", [effort, flag("fastMode"), flag("ultracode")], { aliases: ["big"] }),
      model("sonnet", "Sonnet", [select("effort", ["low", "high*"], { currentValue: "low" })]),
      model("haiku", "Haiku", []),
      model("fast", "Fast", [flag("fastMode", { currentValue: true })]),
    ], { supportedRuntimeModes: ["approval-required", "full-access"] }),
    provider("codex", "codex", [
      model("gpt", "GPT", [select("reasoningEffort", ["low", "medium*"]), flag("fastMode")]),
    ], { supportedRuntimeModes: ["auto-accept-edits", "auto"] }),
    provider("open", "opencode", [
      model("a/b", "B", [select("agent", ["build*", "plan"], { currentValue: "plan" }), select("variant", ["t3:default", "x"])]),
      model("a/c", "C", [select("agent", ["plan*"])]),
    ]),
    provider("gemini", "antigravity", [model("g-pro", "Pro", [], { aliases: ["pro"] })]),
    provider("gemini-out", "antigravity", [model("g-pro", "Pro", [])], { installed: false }),
    provider("gemini-signed", "antigravity", [model("g-pro", "Pro", [])], { auth: { status: "unauthenticated" } }),
    provider("gemini-unknown", "antigravity", [], { auth: { status: "unknown" } }),
    provider("gemini-empty", "antigravity", []),
    provider("off", "claudeAgent", [model("opus", "Opus", [])], { enabled: false }),
    provider("warned", "claudeAgent", [model("opus", "Opus", [])], { status: "warning" }),
    provider("gone", "claudeAgent", [model("opus", "Opus", [])], { availability: "unavailable" }),
    provider("acp", "acpRegistry", [model("m", "M", [flag("fastMode")])]),
  ],
};

const options = (...pairs) => pairs.map(([id, v]) => ({ id, value: v }));
const selections = [
  ["claudeAgent", "opus"],
  ["claudeAgent", "opus", options(["effort", "high"])],
  ["claudeAgent", "opus", options(["effort", "ultrathink"], ["fastMode", true])],
  ["claudeAgent", "opus", options(["effort", "ultracode"])],
  ["claudeAgent", "opus", options(["effort", "nonsense"], ["unknown", "x"])],
  ["claudeAgent", "opus", options(["effort", true])],
  ["claudeAgent", "big", options(["effort", " low "])],
  ["claudeAgent", "Sonnet"],
  ["claudeAgent", "sonnet", options(["effort", "max"])],
  ["claudeAgent", "haiku", options(["effort", "high"])],
  ["claudeAgent", "fast"],
  ["claudeAgent", "fast", options(["fastMode", "yes"])],
  ["claudeAgent", "gone-model", options(["effort", "high"])],
  ["codex", "gpt", options(["reasoningEffort", "low"])],
  ["codex", "gpt"],
  ["codex", "lost", options(["reasoningEffort", "low"], ["agent", "plan"])],
  ["codex", "lost", options(["agent", "plan"])],
  ["open", "a/b", options(["agent", "plan"], ["variant", "x"])],
  ["open", "a/c", options(["agent", "plan"])],
  ["gemini", "g-pro"],
  ["gemini", "pro"],
  ["gemini", "antigravity-default", options(["x", "y"])],
  ["gemini", "old"],
  ["gemini", "  "],
  ["gemini-out", "g-pro"],
  ["gemini-signed", "g-pro"],
  ["gemini-unknown", "g-pro"],
  ["gemini-empty", "g-pro"],
  ["off", "opus"],
  ["warned", "opus"],
  ["gone", "opus"],
  ["nobody", "opus"],
  ["acp", "default", options(["fastMode", true])],
  ["acp", "missing", options(["fastMode", true])],
].map(([instanceId, slug, set]) => ({ instanceId, model: slug, ...(set ? { options: set } : {}) }));

const written = [
  "", "   ", "\n\n", "hello", "  hello  ", "\n\n  indented\n    more  \n\n", "  one line ",
  "\n \n/plan\n  more", "  /run thing\nand more", "  / not a command\nmore", "  /a/b\nmore",
  "ultrathink about it", "\u{feff}\u{a0}padded\u{2028}", "   \n   ",
];

const temporary = mkdtempSync(join(tmpdir(), "many-"));
try {
  writeFileSync(join(temporary, "web.ts"), program);
  const web = await import(join(temporary, "web.ts"));
  const entries = config.providers.map((snapshot) => ({
    instanceId: snapshot.instanceId,
    driverKind: snapshot.driver,
    enabled: snapshot.enabled,
    status: snapshot.status,
    isAvailable: snapshot.availability !== "unavailable",
    snapshot,
    models: snapshot.models,
  }));
  const targets = web.resolveMultipleModelTargets(
    { selections, providerInstanceEntries: entries, messageText: "hi" },
    (words) => words,
  );
  const words = written.map((text) => {
    const messageText = web.trimMessageText(text);
    const [target] = web.resolveMultipleModelTargets(
      { selections: [selections[0]], providerInstanceEntries: entries, messageText },
      (found) => found,
    );
    return [text, target.text];
  });
  const sets = [
    ["claudeAgent"], ["codex"], ["claudeAgent", "codex"], ["claudeAgent", "open"], ["codex", "codex"],
  ];
  const access = sets.flatMap((instances) =>
    order.map((wanted) => {
      const supported = web.draftSupportedRuntimeModes(
        undefined,
        instances.map((instanceId) => ({ instanceId })),
        config.providers,
      );
      const found = web.resolveCompatibleRuntimeMode(wanted, supported);
      return { instances, wanted, modes: found.modes, mode: found.mode };
    }),
  );
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(
    new URL("expected/many.json", import.meta.url),
    `${JSON.stringify(
      { config, targets: selections.map((selection, at) => [selection, targets[at]]), words, access },
      null,
      1,
    )}\n`,
  );
} finally {
  rmSync(temporary, { recursive: true, force: true });
}
