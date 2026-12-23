// Writes ../../src/emoji/aliases.txt (GitHub's `:alias:` table of the web app) and expected/emoji.json:
// what the web app's own `expandGithubEmojiAliases` makes of made-up lines. Needs
// `. scripts/upstream-env.sh`, then `node emoji.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const work = mkdtempSync(join(tmpdir(), "emoji-"));
const table = read("packages/client-runtime/src/githubEmojiAliases.ts");
writeFileSync(join(work, "githubEmojiAliases.ts"), table);
const markdown = read("packages/client-runtime/src/pullRequestMarkdown.ts");
const from = markdown.indexOf("let githubEmojiByAlias");
writeFileSync(
  join(work, "expand.ts"),
  `import { GITHUB_EMOJI_ALIASES } from "./githubEmojiAliases.ts";\n${markdown.slice(from, markdown.indexOf("\n}\n", markdown.indexOf("function expandGithubEmojiAliases")) + 3)}`,
);
const { expandGithubEmojiAliases } = await import(join(work, "expand.ts"));
const { GITHUB_EMOJI_ALIASES } = await import(join(work, "githubEmojiAliases.ts"));

const lines = [
  "", "no colons", ":tada:", ":tada::rocket:", ":tada:tada:", ":+1: :-1:", "a :smile: b", ":nothing_here:",
  ":SMILE:", "::smile::", ": smile :", "10:30:00", ":heart_eyes:x", "x:sparkles:", ":white_check_mark: done",
  ":a:b:smile:", ":100:", "港 :fire: 港", ":smile", "smile:", ":::", ":t-rex:",
];
const expected = lines.map((line) => ({ line, shown: expandGithubEmojiAliases(line) }));
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/emoji.json", import.meta.url), `${JSON.stringify(expected, null, 1)}\n`);
mkdirSync(new URL("../../src/emoji/", import.meta.url), { recursive: true });
writeFileSync(new URL("../../src/emoji/aliases.txt", import.meta.url), `${GITHUB_EMOJI_ALIASES.trim()}\n`);
rmSync(work, { recursive: true, force: true });
