// Writes expected/read_aloud.json: what the web app's voice is given for an answer and the pieces it
// goes in, from upstream's own code. Needs `. scripts/upstream-env.sh`, then `node read_aloud.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const show = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 26,
  });

// Invented answers.
const answers = [
  "The harbour lamp is wired. It now turns every **ten** seconds",
  "# Done\n\nI changed `src/lamp.rs:12` and `./docs/tide table.md`.\n\n- the tide clock\n- the fog horn!\n",
  "Run this:\n\n```sh\ncargo run\n```\n\nThen press ⌘K, or ⌥⇧↓ to move → there.",
  "A wrapped paragraph\nover two lines\nand a third.",
  "| Lamp | State |\n| --- | --- |\n| North | lit |\n| South |  |\n",
  "See https://github.com/anyone/harbour/pull/12 and https://example.com/a/very/long/path?x=1 , or <https://example.com/docs>.",
  "It is in https://github.com/anyone/harbour/blob/main/src/tide%20table.rs and https://gitlab.com/group/sub/harbour/-/issues/4",
  "Read [the guide](https://example.com/guide) and [lamp.rs](src/lamp.rs#L3-L9), then [this part](src/lamp.rs:7).",
  "![a chart](chart.png)\n\n> [!WARNING]\n> Do not remove the fuse.\n\n> quoted words\n",
  "One<br>two<br/>three <span>four</span>.\n\n<div>hidden</div>\n\nfive",
  "- [x] first\n- [ ] second:\n  - nested `a/b.ts`\n\n1. one\n2. two\n\n---\n",
  "A note.[^1]\n\n[^1]: Kept here.\n[^2]: Never referred to.\n",
  "Keep `make && ./run.sh`, `example.com/index.html`, `v1.2/notes`, `Makefile:3` and `lib/...` as written.",
  "Really ?  Yes : it is so — &amp; more &lt;here&gt; *and* ~~not~~ there",
  "```mermaid\ngraph TD; A-->B\n```\n\nAfter the picture",
  "As \\[1\\] says, and \\[2, 3\\] too.",
  "",
];

const texts = [
  "First sentence. Second one is here! And a third? Then a much longer tail without any mark at all to cut",
  "灯は点いています。潮の時計も動きます。霧笛はまだです。",
  "word ".repeat(30),
  "x".repeat(70),
  "🌊".repeat(30),
];

// The pinned web commit's files in a folder of their own, with the packages of the installed
// checkout beside them: nothing is written into the shared checkout.
const dir = mkdtempSync(join(tmpdir(), "read-aloud-"));
try {
  symlinkSync(join(process.env.TALIA_UPSTREAM, "packages/shared/node_modules"), join(dir, "node_modules"));
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  const wanted = ["readAloud.ts"];
  const seen = new Set();
  while (wanted.length) {
    const name = wanted.pop();
    if (seen.has(name)) continue;
    seen.add(name);
    const source = show(`packages/shared/src/${name}`);
    writeFileSync(join(dir, name), source);
    for (const [, next] of source.matchAll(/from "\.\/([^"]+\.ts)"/g)) wanted.push(next);
  }
  const { readAloudText, splitReadAloudText } = await import(join(dir, "readAloud.ts"));
  const speech = answers.map((answer) => [answer, readAloudText(answer, true), readAloudText(answer, false)]);
  const pieces = texts.map((text) => [text, splitReadAloudText(text, 40)]);
  mkdirSync("expected", { recursive: true });
  writeFileSync("expected/read_aloud.json", `${JSON.stringify({ upstream: WEB, speech, pieces }, null, 1)}\n`);
  console.log(`${speech.length} answers, ${pieces.length} texts`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
