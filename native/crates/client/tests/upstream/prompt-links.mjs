// Writes expected/prompt-links.json: the links the web app's "Copy prompt link" builds for invented
// prompts, from its own `promptLinks.ts`, at the address of an invented server. Needs
// `. scripts/upstream-env.sh`, then `node prompt-links.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
  });
const store = join(process.env.TALIA_UPSTREAM, "node_modules/.pnpm");
const found = readdirSync(store).find((name) => /^typescript@6\./.test(name));
const ts = createRequire(import.meta.url)(join(store, found, "node_modules/typescript"));

const load = (source, imports) => {
  const code = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const module = { exports: {} };
  new Function("require", "module", "exports", code)(
    (name) => imports[name] ?? {},
    module,
    module.exports,
  );
  return module.exports;
};

// Only the trimming of `model.ts`, which the rest of the file would need the contracts for.
const model = read("packages/shared/src/model.ts");
const trimming = [
  /^export const SLASH_COMMAND_PATTERN = .*$/m,
  /^export function trimMessageText\([\s\S]*?^}$/m,
].map((part) => model.match(part)[0]);
const links = load(read("packages/shared/src/promptLinks.ts"), {
  "./model.ts": load(trimming.join("\n"), {}),
  "./connectAuth.ts": {},
  "./url.ts": {},
});

const ORIGIN = "https://box.example:8443";
const prompts = [
  "Fix the lamp",
  "  Fix the lamp  ",
  "\n\n  indented\n    more\n",
  "   one indented line   ",
  "/review the lamp\nand the lens",
  "  /review\nall",
  "/usr/lib/lamp\nis missing",
  "a & b = c? #1 + 100% ~ *-._",
  "Liebe Grüße — 灯台 👩‍🚀",
  "",
  "   \n  ",
  "\u200b\u2060",
  "\u200d",
  "x\u200by",
  "a".repeat(8000),
  "a".repeat(8001),
  "👩".repeat(4001),
];
const contexts = [
  null,
  { repository: null, provider: null, model: "gpt" },
  { repository: null, provider: "codex", model: null },
  {
    repository: { host: "github.com", path: "keeper/lamp", url: "https://github.com/keeper/lamp" },
    provider: "claudeAgent",
    model: "claude-opus",
  },
  {
    repository: {
      host: "gitlab.com",
      path: "keeper/sea/lamp",
      url: "https://gitlab.com/keeper/sea/lamp",
    },
    provider: null,
    model: null,
  },
];

const cases = [];
for (const prompt of prompts) {
  for (const context of prompt === "Fix the lamp" ? contexts : [null]) {
    // `promptLinkFor`, at the server's own address.
    const trimmed = load(trimming.join("\n"), {}).trimMessageText(prompt);
    const link =
      trimmed.length > links.PROMPT_LINK_MAX_PROMPT_LENGTH ||
      links.sanitizeLinkedPrompt(trimmed).text.length === 0
        ? null
        : links.buildNewThreadLink({ prompt: trimmed, ...context, origin: ORIGIN });
    cases.push({ prompt, context, link });
  }
}

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/prompt-links.json", import.meta.url),
  `${JSON.stringify(cases, null, 1)}\n`,
);
