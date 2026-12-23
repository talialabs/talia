// Writes expected/model_mentions.json: the models the web app's `@` offers for made-up providers, in
// order, from its own `matchComposerModelItems` and `rankComposerModelMentions`.
// Needs `. scripts/upstream-env.sh`, then `node model_mentions.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });
const whole = (source, name) => {
  const found = source.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"));
  if (!found) throw new Error(`no function ${name}`);
  return found[0].replace(/^(export )?/, "export ");
};

const model = (slug, name, more = {}) => ({ slug, name, ...more });
// Every model says its own short name or has none to be derived.
const providers = [
  {
    instanceId: "claudeAgent",
    driver: "claudeAgent",
    displayName: "Claude",
    models: [
      model("claude-opus-5-5", "Claude Opus 5.5", { shortName: "Opus 5.5" }),
      model("claude-sonnet-5-5", "Claude Sonnet 5.5", { shortName: "Sonnet 5.5" }),
      model("claude-haiku-5-5", "Claude Haiku 5.5", { shortName: "Haiku 5.5" }),
      model("claude-opus-4-1", "Claude Opus 4.1", { shortName: "Opus 4.1", isLegacy: true }),
    ],
  },
  {
    instanceId: "claude_work",
    driver: "claudeAgent",
    displayName: "Claude Work",
    models: [model("claude-sonnet-5-5", "Claude Sonnet 5.5", { shortName: "Sonnet 5.5" })],
  },
  {
    instanceId: "routed",
    driver: "opencode",
    displayName: "Router",
    models: [
      model("anthropic/claude-opus", "Anthropic: Opus", { shortName: "Opus", subProvider: "Anthropic" }),
      model("google/gemini-3-pro", "Gemini 3 Pro", { shortName: "3 Pro", subProvider: "Google" }),
      model("ollama/eclair", "Éclair mini", { shortName: "Éclair", subProvider: "Ollama (local)" }),
      model("openai/gpt-6", "GPT-6 [1m]", { shortName: "6" }),
    ],
  },
  {
    instanceId: "many",
    driver: "opencode",
    displayName: "Many",
    models: Array.from({ length: 11 }, (_, at) => model(`many/m${at}`, `Lantern ${at}`, { shortName: `L${at}` })),
  },
  {
    instanceId: "off",
    driver: "opencode",
    displayName: "Switched off",
    off: true,
    models: [model("off/opus", "Opus hidden away", { shortName: "Off" })],
  },
];
const queries = [
  "", "o", "op", "opu", "opus", "OPUS", "opus 5", "opus:5", "claude/opus", "claude-opus", "gpt-6", "gpt:6",
  "6", "1m", "[1", "son", "sonnet work", "work", "router", "anthropic", "google pro", "gem", "éclair",
  "e\u0301clair", "local", "lantern", "lan 1", "-", "--x", "a-", "snt", "laude", "opencode", "4.1", "5-5",
  "haiku", "claudeagent",
];

const dir = mkdtempSync(join(tmpdir(), "model-mentions-"));
try {
  const put = (name, text) => writeFileSync(join(dir, name), text);
  put("searchRanking.ts", read("packages/shared/src/searchRanking.ts"));
  put(
    "modelSearch.ts",
    read("packages/client-runtime/src/modelSearch.ts").replace("@t3tools/shared/searchRanking", "./searchRanking.ts"),
  );
  put("mentions.ts", read("packages/client-runtime/src/composerModelMentions.ts"));
  const icons = read("apps/web/src/components/chat/providerIconUtils.ts");
  put(
    "web.ts",
    [
      'import { rankComposerModelMentions } from "./mentions.ts";',
      "const isProviderInstancePickerReady = (entry) => entry.ready;",
      icons.match(/^(export )?const escapeRegExp[\s\S]*?;\n/m)?.[0] ?? whole(icons, "escapeRegExp"),
      whole(icons, "stripLeadingQualifier"),
      whole(icons, "getDisplayModelName"),
      whole(read("apps/web/src/components/chat/composerModelMentions.ts"), "matchComposerModelItems"),
    ].join("\n"),
  );
  const web = await import(join(dir, "web.ts"));
  const { formatComposerModelMention } = await import(join(dir, "mentions.ts"));
  const instanceEntries = providers.map((one) => ({
    instanceId: one.instanceId,
    driverKind: one.driver,
    displayName: one.displayName,
    ready: !one.off,
  }));
  const modelOptionsByInstance = new Map(providers.map((one) => [one.instanceId, one.models]));
  const out = {
    providers,
    queries: queries.map((query) => ({
      query,
      found: web.matchComposerModelItems({ instanceEntries, modelOptionsByInstance, query }).map((item) => ({
        mention: formatComposerModelMention(item.instanceId, item.model),
        label: item.label,
        description: item.description,
      })),
    })),
  };
  const expected = new URL("expected/", import.meta.url);
  mkdirSync(expected, { recursive: true });
  writeFileSync(new URL("model_mentions.json", expected), `${JSON.stringify(out, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
