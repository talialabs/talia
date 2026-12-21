// Records what upstream makes of a model selection, into
// tests/fixtures/selections.json: the compiled selection of many models and
// options, and which of them a running process can take over.
import * as fs from "node:fs";
import { adapters, crate, exposing, load } from "./upstream.mjs";

exposing(`${adapters}/ClaudeAdapter.ts`, [
  "canApplyClaudeSelectionLive",
  "claudeLiveSelectionFlagSettings",
]);
const { compileClaudeModelSelection } = await load("apps/server/src/claudeModelOptions.ts");
const catalogs = await load("apps/server/src/provider/ClaudeModelCatalog.ts");
const { canApplyClaudeSelectionLive, claudeLiveSelectionFlagSettings } = await load(
  `${adapters}/ClaudeAdapter.ts`,
);
const bundled = catalogs.BUNDLED_CLAUDE_MODEL_CATALOG;

const select = (id, ids, more = {}) => ({
  id,
  label: id,
  type: "select",
  options: ids.map((option) => ({ id: option, label: option })),
  ...more,
});
const efforts = (...options) => ({ ...select("effort", []), options });
const customModels = [
  "opus",
  "  plain-custom  ",
  { slug: "haiku", name: "My Haiku" },
  { slug: "bare", name: "Bare", capabilities: {} },
  {
    slug: "toggled",
    name: "Toggled",
    capabilities: {
      optionDescriptors: [
        efforts({ id: "low", label: "Low", isDefault: true }, { id: "ultracode", label: "U" }),
        { id: "thinking", label: "Thinking", type: "boolean" },
      ],
    },
  },
  {
    slug: "toggled-default",
    capabilities: {
      optionDescriptors: [
        efforts(
          { id: "low", label: "Low" },
          { id: "xhigh", label: "X" },
          { id: "ultracode", label: "U", isDefault: true },
        ),
        { id: "fastMode", label: "Fast", type: "boolean", currentValue: true },
      ],
    },
  },
  {
    slug: "toggled-current",
    capabilities: {
      optionDescriptors: [
        select("effort", ["low", "ultracode", "ultrathink"], {
          currentValue: "ultracode",
          promptInjectedValues: ["ultrathink"],
        }),
      ],
    },
  },
  { slug: "toggled", name: "Second", capabilities: {} },
  { slug: bundled.models[0].model.slug, name: "Shadow", capabilities: {} },
];

const slugs = bundled.models.map(({ model }) => model.slug);
const aliases = bundled.models.flatMap(({ model }) => model.aliases ?? []);
const models = [
  ...slugs,
  ...aliases,
  aliases[0].toUpperCase(),
  ` ${slugs[0]} `,
  `${slugs[0]}-20260101`,
  `${slugs[0]}-2026010`,
  "opus",
  "sonnet",
  "fable",
  "OPUS",
  "unknown-model",
];
const customSlugs = ["plain-custom", "bare", "toggled", "toggled-default", "toggled-current"];
const option = (id, value) => ({ id, value });
const levels = ["low", "medium", "high", "xhigh", "max", "ultracode", "ultrathink", "nonsense"];
const optionSets = [
  undefined,
  [],
  ...levels.map((level) => [option("effort", level)]),
  [option("effort", " high ")],
  [option("effort", true)],
  [option("effort", "low"), option("effort", "high")],
  [option("effort", "ultracode"), option("ultracode", false)],
  [option("ultracode", true)],
  [option("thinking", true)],
  [option("thinking", false), option("effort", "high")],
  [option("fastMode", true)],
  [option("fastMode", false), option("contextWindow", "1m")],
  [option("contextWindow", "200k")],
  [option("contextWindow", "1m"), option("effort", "max")],
  [option("contextWindow", "nonsense")],
];

const record = (catalog, names, models) => {
  const cases = models.flatMap((model) =>
    optionSets.map((options) => {
      const selection = { instanceId: "claudeAgent", model, ...(options && { options }) };
      const compiled = compileClaudeModelSelection(selection, catalog);
      return {
        model,
        options,
        // Holds the model id, the effort, the settings and the pinned alias.
        identity: JSON.parse(compiled.queryIdentity),
        promptEffort: compiled.promptEffort,
        live: claudeLiveSelectionFlagSettings(compiled),
        contextWindow: catalogs.resolveClaudeCatalogContextWindowTokens(catalog, selection),
        compiled,
      };
    }),
  );
  return {
    names: names.map((model) => ({
      model,
      slug: catalogs.resolveClaudeModelSlug(catalog, model),
      reportedSlug: catalogs.resolveClaudeReportedModelSlug(catalog, model),
      name: catalogs.resolveClaudeCatalogModel(catalog, model)?.model.name ?? model,
    })),
    cases: cases.map(({ compiled: _, ...rest }) => rest),
    // By case, whether the process of the case `step` later can take it over.
    takeovers: [1, 7, optionSets.length + 3].map((step) => ({
      step,
      canBecome: cases
        .map(({ compiled }, at) =>
          canApplyClaudeSelectionLive(cases[(at + step) % cases.length].compiled, compiled) ? 1 : 0,
        )
        .join(""),
    })),
  };
};

const scoped = catalogs.scopeClaudeModelCatalog(bundled, customModels);
const names = [...models, "haiku", ...customSlugs];
const fixture = {
  customModels,
  bundled: record(bundled, names, [...slugs, aliases[0].toUpperCase(), "opus", "unknown-model"]),
  scoped: record(scoped, names, [slugs[0], "opus", "haiku", ...customSlugs]),
};
// One case per line keeps the file readable and its diffs small.
const lines = (value, depth = 0) => {
  const pad = "  ".repeat(depth + 1);
  const end = "  ".repeat(depth);
  if (depth > 2 || value === null || typeof value !== "object") return JSON.stringify(value);
  if (Array.isArray(value)) {
    return `[\n${value.map((item) => pad + JSON.stringify(item)).join(",\n")}\n${end}]`;
  }
  const entries = Object.entries(value).map(
    ([key, item]) => `${pad}${JSON.stringify(key)}: ${lines(item, depth + 1)}`,
  );
  return `{\n${entries.join(",\n")}\n${end}}`;
};
fs.writeFileSync(`${crate}tests/fixtures/selections.json`, `${lines(fixture)}\n`);
