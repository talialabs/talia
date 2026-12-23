// Writes expected/text_generators.json: what the web app's text generator settings
// (`TextGeneratorsSettings` over `textGenerators.ts`) make of saved generators and typed forms: the
// name, the service, whether the address is asked for, a new id, whether the form can be saved, the
// model search, and what picking a model saves. Run from the web app's own code. Needs
// `. scripts/upstream-env.sh`, then `node text_generators.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source, withPackages } from "./web.mjs";

const WEB = source("apps/web/src/textGenerators.ts");
const VIEW = source("apps/web/src/components/settings/TextGeneratorsSettings.tsx");

/** The source from `from` up to `to`, which must both be there. */
function between(text, from, to) {
  const start = text.indexOf(from);
  const end = text.indexOf(to, start + from.length);
  if (start < 0 || end < 0) throw new Error(`not in the web app: ${from} … ${to}`);
  return text.slice(start, end);
}

const PROGRAM = `
import { providerClients } from "@t3tools/client-runtime/provider-clients";
import { ProviderDriverKind, ProviderInstanceId, TextGeneratorConfig } from "@t3tools/contracts";
import { pickModelSelection } from "@t3tools/shared/model";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

const msg = (text) => (Array.isArray(text) ? text[0] : typeof text === "string" ? text : msg);
const mSource = (text) => text;

${between(WEB, "export const TEXT_GENERATOR_PRESETS", "type ModelsKey")}
${between(VIEW, "const decodeTextGenerator", "type Saved")}
${between(VIEW, "/** Text tasks a generator can write", "/**\n * Connect checks")}

export { TEXT_GENERATOR_PRESETS as presets, TASKS as tasks };
export const drivers = providerClients.definitions.map((one) => one.driverKind);

export const read = (config) => {
  let asks;
  const existing = config;
  const preset = TEXT_GENERATOR_PRESETS[0];
  ${between(VIEW, "const showBaseUrl =", "const canConnect")}
  return {
    name: textGeneratorDisplayName(config),
    brand: textGeneratorBrand(config),
    asks: showBaseUrl,
    address: config.baseUrl.replace(/^https?:\\/\\//, ""),
  };
};

export const form = ({ kind, label, baseUrl, apiKey: typed, enabled }) => {
  const preset = {};
  const existing = { enabled };
  const keyDraft = typed;
  const storedKey = "";
  ${between(VIEW, "const apiKey = typeof keyDraft", "const kind =")}
  return Option.getOrNull(
    ${between(VIEW, "decodeTextGenerator({\n    kind,", "  const keyRequired").trim().replace(/;$/, "")}
  );
};

export const newId = (base, settings, providers) => nextTextGeneratorId(base, settings, providers);

export const search = (models, query) => {
  ${between(VIEW, "const needle = query.trim()", "  return (\n")}
  return shown.map((model) => model.id);
};

export const pick = (settings, settingKey, instanceId, model) => {
  ${between(VIEW, "const own = settings[settingKey];", "  const targets =")}
  return { follows: own === null, patch: { [settingKey]: pickModelSelection(selection, instanceId, model) } };
};
`;

const URLS = [
  "https://api.openai.com/v1",
  "https://openrouter.ai/api/v1",
  "https://eu.openrouter.ai/api/v1",
  "https://api.anthropic.com/v1",
  "http://localhost:11434/v1",
  "http://ollama.lan/v1",
  "http://127.0.0.1:1234/v1",
  "https://models.example.com:443/v1",
  "http://models.example.com:80",
  "HTTPS://Models.Example.COM/v1",
  "http://[::1]:8080/v1",
  "https://bücher.example/v1",
  "not a url",
];
const SAVED = URLS.flatMap((baseUrl) => [
  { kind: "openaiCompatible", baseUrl },
  { kind: "anthropic", baseUrl },
]).concat([{ kind: "openaiCompatible", baseUrl: "http://localhost:11434/v1", label: "Mine" }]);

const form = (baseUrl, rest = {}) => ({ kind: "openaiCompatible", label: "", baseUrl, apiKey: "", enabled: true, ...rest });
const FORMS = [
  ...URLS.map((url) => form(url)),
  form("  https://a.example/v1 \t", { label: "  Named  ", apiKey: "  word  " }),
  form(""),
  form("   "),
  form("ftp://a.example/v1"),
  form("file:///tmp/a"),
  form("https://user@a.example"),
  form("https://:word@a.example"),
  form("https://a.example/v1?x=1"),
  form("https://a.example/v1?"),
  form("https://a.example/v1#"),
  form("https://a.example/v1#x"),
  form("https://a.example/" + "x".repeat(2030)),
  form("https://a.example/" + "x".repeat(2031)),
  form("localhost:11434/v1"),
  form("https://a.example", { label: "   ", enabled: false }),
  form("https://a.example", { apiKey: { provider: "vault", reference: "op://a/b" } }),
];

const IDS = [
  { base: "openai", settings: {}, providers: [] },
  { base: "custom", settings: { textGenerators: { custom: {}, "custom-2": {} } }, providers: [] },
  { base: "openai", settings: { providerInstances: { openai: {} } }, providers: [{ instanceId: "openai-2" }] },
  { base: "codex", settings: {}, providers: [] },
  { base: "openrouter", settings: { textGenerators: { openrouter: {} } }, providers: [] },
];

const MODELS = [
  { id: "gpt-mini", name: "GPT Mini" },
  { id: "qwen3:8b", name: "qwen3:8b" },
  { id: "vendor/large", name: "Vendor: Large" },
];
const QUERIES = ["", "  ", "GPT", " mini ", "qwen3:", "Vendor:", "/LARGE", "none"];

const own = { instanceId: "codex", model: "m", options: [{ id: "reasoningEffort", value: "low" }] };
const PICKS = [
  { own: { textGenerationModelSelection: own }, key: "textGenerationModelSelection", instance: "codex", model: "m" },
  { own: { textGenerationModelSelection: own }, key: "textGenerationModelSelection", instance: "codex", model: "n" },
  { own: { textGenerationModelSelection: own }, key: "textGenerationModelSelection", instance: "openai", model: "m" },
  { own: { textGenerationModelSelection: own, sourceControlWriterModelSelection: null }, key: "sourceControlWriterModelSelection", instance: "codex", model: "m" },
  { own: { textGenerationModelSelection: own, speechPostProcessingModelSelection: null }, key: "speechPostProcessingModelSelection", instance: "openai", model: "x" },
  { own: { textGenerationModelSelection: own, speechPostProcessingModelSelection: { instanceId: "openai", model: "x" } }, key: "speechPostProcessingModelSelection", instance: "openai", model: "x" },
];

await withPackages(async (dir) => {
  const at = join(dir, "packages/client-runtime");
  writeFileSync(join(at, "web_text_generators.ts"), PROGRAM);
  const web = await import(pathToFileURL(join(at, "web_text_generators.ts")).href);
  const out = {
    presets: web.presets,
    tasks: web.tasks,
    drivers: web.drivers,
    saved: SAVED.map((config) => ({ config, ...web.read(config) })),
    forms: FORMS.map((typed) => ({ typed, entry: web.form(typed) })),
    ids: IDS.map((one) => ({
      ...one,
      id: web.newId(one.base, { providerInstances: {}, textGenerators: {}, ...one.settings }, one.providers),
    })),
    models: MODELS,
    searches: QUERIES.map((query) => ({ query, left: web.search(MODELS, query) })),
    picks: PICKS.map((one) => ({ ...one, ...web.pick(one.own, one.key, one.instance, one.model) })),
  };
  writeFileSync(new URL("expected/text_generators.json", import.meta.url), `${JSON.stringify(out, null, 1)}\n`);
});
