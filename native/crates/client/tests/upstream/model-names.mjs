// Writes expected/model-names.json: the words the redesigned web app puts on its model button, from
// its own code. Needs `. scripts/upstream-env.sh`, then `node model-names.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

// `providerClients.ts`: the families a driver's own names begin with.
const FAMILIES = {
  codex: ["GPT-", "GPT "],
  claudeAgent: ["Claude "],
  antigravity: ["Gemini "],
  cursor: ["Grok "],
  muse: ["Muse "],
};

const CASES = [
  ["claudeAgent", "Claude Opus 5.5"],
  ["claudeAgent", "Claude 5"],
  ["claudeAgent", "Opus"],
  ["claudeAgent", "Anthropic: Claude Haiku 5.5"],
  ["codex", "GPT-6"],
  ["codex", "GPT-6 Sol"],
  ["codex", "GPT-6.1-Codex-Max"],
  ["codex", "gpt-6-mini"],
  ["cursor", "Claude Sonnet 5.5"],
  ["cursor", "Gemini 4 Pro"],
  ["cursor", "Grok 4.1 Fast"],
  ["opencode", "OpenAI: GPT-6 Sol"],
  ["opencode", "Z.ai: GLM 5"],
  ["opencode", "Claude Opus 5.5 (Thinking)"],
  ["muse", "Muse Spark 2"],
  ["antigravity", "Gemini 3 Pro"],
  ["pi", "lowercase: model"],
  ["pi", "A very long vendor name indeed: Model"],
  ["cursor", "Sonnet 5.5", "Copilot"],
  ["cursor", "Copilot: Sonnet 5.5", "Copilot"],
  ["cursor", "copilot / Sonnet 5.5", "Copilot"],
  ["cursor", "Copilot-Sonnet", " Copilot "],
  ["cursor", "Copilot Sonnet", "Copilot"],
  ["cursor", "Copilotage", "Copilot"],
  ["cursor", "Copilot", "Copilot"],
];

const dir = mkdtempSync(join(tmpdir(), "model-names-"));
try {
  writeFileSync(join(dir, "short.ts"), read("packages/provider-core/src/modelShortName.ts"));
  const utils = read("apps/web/src/components/chat/providerIconUtils.ts");
  const helpers = ["escapeRegExp", "stripLeadingQualifier"]
    .map((name) => utils.match(new RegExp(`^function ${name}\\([\\s\\S]*?\\n}\\n`, "m"))[0])
    .join("");
  writeFileSync(join(dir, "strip.ts"), `${helpers}export { stripLeadingQualifier };\n`);
  const { modelShortName } = await import(join(dir, "short.ts"));
  const { stripLeadingQualifier } = await import(join(dir, "strip.ts"));
  const answers = CASES.map(([driver, name, subProvider]) => {
    const short = modelShortName(name, FAMILIES[driver] ?? []) ?? name;
    return { driver, name, subProvider: subProvider ?? "", words: stripLeadingQualifier(short, subProvider) };
  });
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/model-names.json", import.meta.url), `${JSON.stringify(answers, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
