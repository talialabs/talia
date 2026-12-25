// Writes expected/speech_browser.json and ../../src/dictation/language_names.tsv: what the web
// app's model browser does with a list of speech models. Needs `. scripts/upstream-env.sh`, then
// `node speech_browser.mjs`.
//
// The web app's own code is run (the recommendations, the search, the filter and the sorts, the
// order and the names of languages, how a number is written) over the models of talia's catalog,
// which carries Handy's reference measurements.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 26,
  });

/** A top-level declaration of a source file, up to the brace that closes it. */
const taken = (source, start, end = "\n}\n") => {
  const from = source.indexOf(start);
  if (from < 0) throw new Error(`${start} is gone`);
  const to = source.indexOf(end, from);
  return source.slice(from, to + end.length).replace(/^export /, "") + "\n";
};

const shared = read("packages/shared/src/speech.ts");
const paths = read("packages/shared/src/path.ts");
const search = read("packages/client-runtime/src/speechModelSearch.ts");
const browser = read("apps/web/src/components/settings/speechModelBrowser.ts");
const comparison = read("apps/web/src/components/settings/SpeechModelComparison.tsx");
const select = read("apps/web/src/components/settings/SpeechLanguageSelect.tsx");
const code = [
  `const recommendationPolicy = ${read("packages/shared/src/speechRecommendationPolicy.json")};`,
  taken(shared, "export function recommendSpeechModels"),
  taken(shared, "export function effectiveSpeechLanguage"),
  taken(shared, "export function chooseSetupSpeechModel"),
  taken(paths, "const LATIN_FOLDS", "\n};\n"),
  paths.split("\n").find((one) => one.startsWith("const LATIN_FOLD_PATTERN")),
  taken(paths, "export function foldLatinDiacritics"),
  taken(paths, "export function foldLatinLowercase"),
  taken(paths, "export function foldSearchText"),
  "const languageNames = new Map();",
  taken(search, "export function speechLanguageLabel"),
  taken(search, "export function speechModelMatchesSearch"),
  taken(browser, "const modelSortOrder", "\n};\n"),
  taken(browser, "export function filterSpeechModels"),
  taken(comparison, "const commonLanguages", "\n];\n"),
  taken(select, "export function compareLanguageLabels"),
  taken(comparison, "export function orderSpeechLanguages"),
  "export { chooseSetupSpeechModel, recommendSpeechModels, speechLanguageLabel, filterSpeechModels, orderSpeechLanguages };",
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "talia-speech-browser-"));
const path = join(folder, "web.ts");
writeFileSync(path, code);
const web = await import(path);
rmSync(folder, { recursive: true });

const catalog = JSON.parse(
  readFileSync(new URL("../../../../../crates/talia-speech/src/catalog.json", import.meta.url), "utf8"),
).models;
const STATES = ["downloadable", "downloadable", "installed", "downloadable", "downloading"];
// As the server sends them.
const wire = catalog.map((model, index) => ({
  id: model.id,
  name: model.name,
  description: model.description,
  size: model.size,
  languages: model.languages,
  supportsLanguageDetection: model.supportsLanguageDetection,
  supportsStreaming: model.supportsStreaming,
  supportsTranslation: model.supportsTranslation,
  active: index === 7,
  state: index === 7 ? "installed" : STATES[index % STATES.length],
  ...(model.benchmark && {
    benchmark: {
      accuracy: model.benchmark.accuracy,
      secondsPer30s: model.benchmark.secondsPer30s.accelerated,
      ...(model.benchmark.secondsPer30s.cpu !== undefined && {
        cpuSecondsPer30s: model.benchmark.secondsPer30s.cpu,
      }),
    },
  }),
}));
// As the contract decodes them.
const models = wire.map((model) => ({
  ...model,
  ...(model.benchmark && {
    benchmark: {
      accuracy: model.benchmark.accuracy,
      secondsPer30s: {
        accelerated: model.benchmark.secondsPer30s,
        ...(model.benchmark.cpuSecondsPer30s !== undefined && {
          cpu: model.benchmark.cpuSecondsPer30s,
        }),
      },
    },
  }),
}));

const chosen = [[], ["en"], ["de"], ["en", "fr"], ["zh"], ["ca"], ["yue", "en"], ["sw"]];
const tiers = ["cpu", "accelerated", undefined];
const recommended = chosen.flatMap((languages) =>
  tiers.map((tier) => ({
    languages,
    tier: tier ?? null,
    roles: [...web.recommendSpeechModels(models, languages, tier)],
  })),
);

const setups = [];
for (const selectedModelId of [models[7].id, models[0].id, "gone"]) {
  for (const intent of ["auto", "en", "ca", "xx"]) {
    for (const preferred of [[], ["de"], ["xx", "en"]]) {
      for (const benchmarkTier of ["cpu", "accelerated"]) {
        const input = { selectedModelId, intent, preferred, benchmarkTier };
        const setup = web.chooseSetupSpeechModel(models, input);
        setups.push({ ...input, id: setup?.model.id ?? null });
      }
    }
  }
}

const filtered = [];
for (const sort of ["recommended", "size", "accuracy", "speed"]) {
  for (const languages of [[], ["en"], ["de", "en"]]) {
    for (const tier of ["cpu", "accelerated"]) {
      const options = { search: "", languages, downloadedOnly: false, sort, tier };
      filtered.push(options);
    }
  }
}
for (const search of ["whisper", "  LARGE ", "german", "Französisch", "stream", "yue", "zzz", "é"]) {
  filtered.push({ search, languages: [], downloadedOnly: false, sort: "recommended", tier: "cpu" });
}
filtered.push({ search: "", languages: [], downloadedOnly: true, sort: "size", tier: "cpu" });
const filters = filtered.map((options) => ({
  ...options,
  ids: web
    .filterSpeechModels(models, {
      search: options.search,
      locale: "en",
      languages: options.languages,
      downloadedOnly: options.downloadedOnly,
      sort: options.sort,
      accuracyLanguage: options.languages[0] ?? "en",
      benchmarkTier: options.tier,
    })
    .map((model) => model.id),
}));

const spoken = [...new Set(catalog.flatMap((model) => model.languages))].sort();
const orders = [[], ["de"], ["cy", "en"]].map((preferred) => ({
  languages: spoken,
  preferred,
  ordered: web.orderSpeechLanguages(spoken, preferred, "en"),
}));

const decimal = new Intl.NumberFormat("en", { maximumFractionDigits: 2 });
const decimals = [
  0, 1, 3.27, 3.275, 1.005, 2.675, 0.004, 0.005, 10.42, 12.999, 1.5852047556142668,
  0.9572431397574984, 99.995,
].map((value) => [value, decimal.format(value)]);

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/speech_browser.json", import.meta.url),
  JSON.stringify({ models: wire, recommended, setups, filters, orders, decimals }) + "\n",
);
writeFileSync(
  new URL("../../src/dictation/language_names.tsv", import.meta.url),
  spoken.map((code) => `${code}\t${web.speechLanguageLabel(code, "en")}\n`).join(""),
);
