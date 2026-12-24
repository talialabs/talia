// Writes expected/model_list.json: what the redesigned web app's own code makes of made-up
// providers and models — the search's order (`modelSearch.ts`), a provider's two letters
// (`providerInstanceDisplay.ts`), whether its models are offered (`providerInstances.ts`) and what
// it says of models that need an update (`providerUpdateRequiredModels.ts`).
// Needs `. scripts/upstream-env.sh`, then `node model_list.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

/** The named top-level function or constant of a source file. */
const one = (source, name) => {
  const found =
    source.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m")) ??
    source.match(new RegExp(`^(export )?const ${name} = .*\\n`, "m"));
  if (!found) throw new Error(`no ${name}`);
  return found[0].replace(/^(export )?/, "export ");
};

const model = (slug, name, more = {}) => ({ slug, name, ...more });
const provider = (driverKind, providerDisplayName, models) =>
  models.map((found) => ({ driverKind, providerDisplayName, ...found }));
const models = [
  ...provider("claudeAgent", "Claude", [
    model("claude-opus-5-5", "Claude Opus 5.5", { shortName: "Opus 5.5" }),
    model("claude-sonnet-5-5", "Claude Sonnet 5.5", { shortName: "Sonnet 5.5", isFavorite: true }),
    model("claude-haiku-5-5", "Claude Haiku 5.5", { shortName: "Haiku 5.5" }),
    model("claude-opus-4-1", "Claude Opus 4.1", { shortName: "Opus 4.1" }),
  ]),
  ...provider("claudeAgent", "Claude Work", [
    model("claude-sonnet-5-5", "Claude Sonnet 5.5", { shortName: "Sonnet 5.5" }),
  ]),
  ...provider("codex", "Codex", [
    model("gpt-6-codex", "GPT-6 Codex", { shortName: "6 Codex" }),
    model("gpt-6-mini", "GPT-6 mini"),
    model("o4-preview", "o4 preview"),
  ]),
  ...provider("opencode", "OpenCode", [
    model("anthropic/claude-opus", "Claude Opus", { subProvider: "Anthropic" }),
    model("google/gemini-3-pro", "Gemini 3 Pro", { subProvider: "Google", isFavorite: true }),
    model("ollama/llama", "Llama 4 — Éclair \u{1F600}", { subProvider: "Ollama (local)" }),
  ]),
];
const queries = [
  "", "  ", "opu", "son", "SON", "snt", "opus 5", "5 opus", "claude", "clde", "cla work", "codex",
  "gpt", "gpt-6", "6 co", "mini", "o4", "41", "4.1", "4 1", "pro", "goo", "google pro", "gem pro",
  "anthropic", "opencode", "open code", "ocd", "llama", "lma", "éclair", "local", "(loc", "zzz",
  "xq", "sonnet 5.5", "claude sonnet 5.5", "claude-sonnet-5-5", "opus 5.5", "claude opus",
  "claudeagent", "agent", "ai", "o", "5", "-5-", "/", "work son",
];

const names = [
  "Claude", "Claude Work", "claude_work", "ClaudeProx", "ClaudeProx Work", "Codex (hub)",
  "Theo's Codex", "Codex 'hub'", "codexPersonalAccount", "a b c", "x", "Grok Build (legacy ACP)",
  "C++ box", "work.account@home", "Éclair local", "  spaced   out  ", "42", "",
  // Other letters and emoji: whole characters, joined marks, names that are nothing but marks.
  "🚀 Rocket", "Team 🚀", "👩‍💻 Dev", "🇪🇸 Spain", "👍🏽", "E\u0301clair local", "straße", "ﬁne print",
  "Ünal Öz", "Дом работа", "仕事 アカウント", "#️⃣ Work", "\u0301", "’quoted’ name", "O'Brien", "Ilya – lab",
  "aBcDe", "iPhone", "한글", "\u1112\u1161\u11ab\u1100\u1173\u11af",
];

// Accounts side by side, for the letters that tell two of the same pair apart. Every name is made
// up.
const account = (displayName, more = {}) => ({ displayName, driverKind: "claudeAgent", enabled: true, ...more });
const teams = [
  ["Job Harness · Owen", "Job Harness · Angel"].map((name) => account(name)),
  ["Job Harness · Owen", "Job Harness · Omar", "Job Harness · Olga"].map((name) => account(name)),
  ["Work", "Work", "Workshop"].map((name) => account(name)),
  ["Claude Work", "Claude Web", "Claude Wide", "CW"].map((name) => account(name)),
  ["Acme Lab", "Acme Lab Two", "Acme Lab Three"].map((name) => account(name)),
  ["Me Account", "Me Again", "Other"].map((name) => account(name)),
  ["Red Team", "Red Tape"].map((name) => account(name)),
  ["ClaudeProx", "Claude Personal"].map((name) => account(name)),
  ["Team 🚀 Alpha", "Team 🚀 Avocado", "Team 🚀 Beta"].map((name) => account(name)),
  [account("Shop Night"), account("Shop North", { enabled: false }), account("Shop Noon")],
  [account("Shop Night", { enabled: false }), account("Shop North", { enabled: false })],
  [account("Shop Night"), account("Shop North", { driverKind: "codex" })],
  [
    account("Box One", { driverKind: "acpRegistry", acpRegistryAgentId: "a" }),
    account("Box Other", { driverKind: "acpRegistry", acpRegistryAgentId: "b" }),
    account("Box Only", { driverKind: "acpRegistry", acpRegistryAgentId: "a" }),
  ],
  [account("Work"), account("Home")],
];

const states = [];
for (const enabled of [true, false])
  for (const isAvailable of [true, false])
    for (const status of ["ready", "warning", "error", "disabled"])
      for (const rest of [
        {},
        { modelsRetained: true },
        { installed: false },
        { auth: { status: "unauthenticated" } },
        { models: [] },
        { subProviders: [{ name: "A" }], models: [{ subProvider: "A" }] },
        { subProviders: [{ name: "A", unavailableReason: "no key" }], models: [{ subProvider: "A" }] },
        { subProviders: [{ name: "A" }], models: [{ subProvider: "B" }] },
      ]) {
        const state = {
          enabled,
          isAvailable,
          status,
          installed: rest.installed ?? true,
          auth: rest.auth ?? { status: "authenticated" },
          models: rest.models ?? [{}],
        };
        if (rest.modelsRetained !== undefined) state.modelsRetained = rest.modelsRetained;
        if (rest.subProviders !== undefined) state.subProviders = rest.subProviders;
        states.push(state);
      }

const needs = (slug, name, minVersion) => ({ slug, name, minVersion });
const fable = needs("claude-fable-5-2", "Claude Fable 5.2", "2.1.321");
const opus = needs("claude-opus-6", "Claude Opus 6", "2.1.400");
const mythos = needs("claude-mythos-6", "Claude Mythos 6", "2.1.99");
const gpt = needs("gpt-7", "GPT-7", "0.150.0");
const brew = "brew upgrade --cask claude-code";
const advice = (latestVersion, updateCommand = "npm i -g x") => ({ versionAdvisory: { latestVersion, updateCommand } });
const notices = [];
for (const [driver, updateRequiredModels] of [
  ["claudeAgent", [fable]],
  ["claudeAgent", [fable, opus]],
  ["claudeAgent", [opus, fable, mythos]],
  ["claudeAgent", [needs("a", "A", "v3.0.0-beta.2"), needs("b", "B", "3.0.0-beta.10")]],
  ["codex", [gpt]],
  ["cursor", [gpt]],
  ["opencode", [gpt]],
  ["harbour", [gpt]],
  ["claudeAgent", []],
])
  for (const rest of [
    {},
    advice("2.1.100"),
    advice("2.1.100", brew),
    advice("v0.149.0"),
    advice("9.0.0"),
    advice("2.1.321"),
    advice("soon"),
    advice(null),
  ])
    // Searching is tried where there is the most to pick from.
    for (const query of updateRequiredModels.length === 3 ? ["", "  ", "OPUS", "fable-5", "zzz"] : [""])
      notices.push({ provider: { driver, updateRequiredModels, ...rest }, query });

/** `PROVIDER_DISPLAY_NAMES`, whose keys are constants of the contracts. */
const displayNames = () => {
  const source = read("packages/contracts/src/model.ts");
  const kinds = new Map(
    [...source.matchAll(/(\w+_DRIVER_KIND)\s*=\s*ProviderDriverKind\.make\("(\w+)"\)/g)].map((found) => [found[1], found[2]]),
  );
  const table = source.match(/PROVIDER_DISPLAY_NAMES[^=]*= \{([\s\S]*?)\n\};/)[1];
  return Object.fromEntries(
    [...table.matchAll(/\[(?:ProviderDriverKind\.make\("(\w+)"\)|(\w+))\]: "([^"]+)"/g)].map((found) => [
      found[1] ?? kinds.get(found[2]),
      found[3],
    ]),
  );
};

// The message functions of the web app, giving back its English words.
const gt = `
const said = (value) => (typeof value === "string" ? value : Object.values(value)[0]);
export const msg = (strings, ...values) =>
  strings.reduce((all, words, at) => all + words + (at < values.length ? said(values[at]) : ""), "");
export const part = msg;
export const select = (choice, cases) => cases[Object.values(choice)[0]];
export const mSource = (words) => words;
`;

const dir = mkdtempSync(join(tmpdir(), "model-list-"));
try {
  const put = (name, text) => writeFileSync(join(dir, name), text);
  put("searchRanking.ts", read("packages/shared/src/searchRanking.ts"));
  put(
    "modelSearch.ts",
    read("packages/client-runtime/src/modelSearch.ts").replace("@t3tools/shared/searchRanking", "./searchRanking.ts"),
  );
  const display = read("packages/client-runtime/src/state/providerInstanceDisplay.ts");
  const cut = read("packages/shared/src/String.ts");
  const instances = read("apps/web/src/providerInstances.ts");
  put("String.ts", cut.replace(/^import .*"@t3tools\/contracts";$/m, "const THREAD_SEARCH_QUERY_MAX_LENGTH = 256;"));
  put(
    "web.ts",
    [
      'import { graphemeCutIndex } from "./String.ts";',
      one(display, "hasVisibleGlyph"),
      one(display, "providerInstanceGlyphs"),
      one(display, "providerInstanceWords"),
      one(display, "providerInstanceInitials"),
      one(display, "distinguishingInitials"),
      one(display, "isBadgeSibling"),
      one(display, "resolveProviderInstanceInitials"),
      one(instances, "isProviderInstanceHealthy"),
      one(instances, "isProviderInstancePickerReady"),
    ].join("\n"),
  );
  put("gt.ts", gt);
  put("semver.ts", read("packages/shared/src/semver.ts"));
  put("listFormat.ts", read("packages/client-runtime/src/listFormat.ts").replace('from "gt-i18n";\nimport type', 'from "./gt.ts";\nimport type'));
  put(
    "updates.ts",
    read("packages/client-runtime/src/providerUpdateRequiredModels.ts")
      .replace(/^import .*"@t3tools\/contracts";$/m, `const PROVIDER_DISPLAY_NAMES = ${JSON.stringify(displayNames())};`)
      .replace("@t3tools/shared/semver", "./semver.ts")
      .replace('from "gt-i18n";\nimport {', 'from "./gt.ts";\nimport {'),
  );
  const updates = await import(join(dir, "updates.ts"));
  const { rankModelPickerSearch } = await import(join(dir, "modelSearch.ts"));
  const web = await import(join(dir, "web.ts"));

  const out = {
    models,
    searches: queries.map((query) => ({
      query,
      found: rankModelPickerSearch(models, query, (found) => found).map((found) => models.indexOf(found)),
    })),
    notices: notices.map(({ provider, query }) => ({
      provider,
      query,
      notice: updates.formatProviderUpdateRequiredNotice(provider, query),
      lags: updates.providerUpdateChannelLags(provider, query),
    })),
    initials: names.map((name) => ({ name, initials: web.providerInstanceInitials(name) })),
    teams: teams.map((team) => {
      const entries = team.map((entry, at) => ({ instanceId: `i${at}`, ...entry }));
      return { entries, letters: entries.map((entry) => web.resolveProviderInstanceInitials(entry, entries)) };
    }),
    ready: states.map((state) => ({
      state,
      ready: web.isProviderInstancePickerReady({
        ...state,
        snapshot: state,
      }),
    })),
  };
  mkdirSync("expected", { recursive: true });
  writeFileSync("expected/model_list.json", JSON.stringify(out, null, 1) + "\n");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
