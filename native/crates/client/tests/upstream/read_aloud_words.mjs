// What the web app's voice says for emoji and formulas, from upstream's own code with the same
// libraries: writes `../../src/read_aloud/emoji_names.txt` and `expected/read_aloud_words.json`.
// Needs `. scripts/upstream-env.sh`, then `node read_aloud_words.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const show = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 26,
  });
const require = createRequire(join(process.env.TALIA_UPSTREAM, "apps/web/package.json"));
const katex = require("katex");
const sre = require("speech-rule-engine");
const shortcodes = createRequire(
  join(process.env.TALIA_UPSTREAM, "packages/client-runtime/package.json"),
)("emojibase-data/en/shortcodes/cldr.json");

// The names, as `readAloudEmoji.ts` makes them.
const EMOJI =
  /\p{Regional_Indicator}{2}|[#*0-9]\uFE0F?\u20E3|\p{Extended_Pictographic}[\uFE0F\p{Emoji_Modifier}]*(?:\u200D\p{Extended_Pictographic}[\uFE0F\p{Emoji_Modifier}]*)*/gu;
const VARIANT = /[\uFE0F\u{1F3FB}-\u{1F3FF}]/gu;
const VARIANT_HEXCODE = /-(?:FE0F|1F3F[B-F])\b/g;
const TONE = /_tone\d(?:-\d)?$/;
const nameByHexcode = new Map();
for (const [hexcode, shortcode] of Object.entries(shortcodes)) {
  const key = hexcode.replace(VARIANT_HEXCODE, "");
  const name = typeof shortcode === "string" ? shortcode : shortcode[0];
  if (name && !nameByHexcode.has(key)) {
    nameByHexcode.set(key, name.replace(TONE, "").replaceAll("_", " "));
  }
}
const emoji = (text) =>
  nameByHexcode.get(
    Array.from(text.replace(VARIANT, ""), (character) =>
      character.codePointAt(0).toString(16).toUpperCase().padStart(4, "0"),
    ).join("-"),
  );
// Only what the pattern can match, with or without its presentation selector, can be asked for.
const reachable = [...nameByHexcode].filter(([key]) => {
  const text = String.fromCodePoint(...key.split("-").map((hex) => parseInt(hex, 16)));
  return [text, text.replace("\u20E3", "\uFE0F\u20E3"), text.split("\u200D").join("\uFE0F\u200D") + "\uFE0F"].some(
    (shown) => shown.match(EMOJI)?.[0] === shown,
  );
});
writeFileSync(
  new URL("../../src/read_aloud/emoji_names.txt", import.meta.url),
  reachable.map(([key, name]) => `${key} ${name}\n`).join(""),
);

await sre.setupEngine({ locale: "en", domain: "clearspeak", modality: "speech" });
await sre.engineReady();

// The pinned web commit's rules in a folder of their own, with the packages of the installed
// checkout beside them: nothing is written into the shared checkout.
const dir = mkdtempSync(join(tmpdir(), "read-aloud-words-"));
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
  const { readAloudSpeech, speakTex } = await import(join(dir, "readAloud.ts"));
  const math = (tex) => speakTex(katex, (markup) => sre.toSpeech(markup), tex, false);

  // Formulas this app must have words for.
  const said = String.raw`x
42
3.14
x+y
a-b
-x
a = b
x < y
x > y
a \le b
a \geq b
a \ne b
a \approx b
a \times b
a \cdot b
a \div b
a \pm b
x^2
x^3
x^4
x^n
x^{n+1}
x^{10}
x^{21}
x^0
x^1
x^{-1}
x^{-n}
e^{i\pi}
e^{-x^2}
2^n
10^6
x_i
x_1
x_{i+1}
x_{ij}
a_n^2
x_i^n
f'(x)
x'
\frac{a}{b}
\frac{1}{2}
\frac{2}{3}
\frac{3}{4}
\frac{7}{100}
\frac{x+1}{2}
\frac{a+b}{c-d}
\frac{\pi}{2}
\frac{x^2}{2}
\frac{2x}{3}
\frac{dy}{dx}
\frac{f(x)}{g(x)}
2\frac{1}{2}
\sqrt{2}
\sqrt{x+1}
\sqrt[3]{x}
\sqrt[n]{x}
\sqrt{a^2+b^2}
\sqrt{\frac{a}{b}}
x = \frac{-b \pm \sqrt{b^2-4ac}}{2a}
\alpha + \beta
\Delta t
\lambda
\Sigma
\infty
\sum_{i=1}^{n} i
\sum_{i=1}^n x_i
\prod_{i=1}^n i
\sum_i x_i
\int_0^1 x\,dx
\int f(x) dx
\int_{-\infty}^{\infty} e^{-x^2} dx = \sqrt{\pi}
\lim_{x \to 0} f(x)
x \to \infty
f(x)
f(x, y)
f(n) = f(n-1) + f(n-2)
T(n) = 2T(n/2) + O(n)
g(n) = n^2
f(x)^2
(a+b)^2
(x+1)^n
(-1)^n
2(x+1)
[0, 1]
(a, b)
[a,b)
|x| \le 1
O(1)
O(n)
O(n^2)
O(n \log n)
O(\log n)
\Theta(n)
\Omega(n \log n)
\log_2 n
\log n + 1
n \log n
\ln x
\sin \theta
\sin^2 x
\cos(x)
\sin(x+y)
\max(a, b)
\min_i x_i
E = mc^2
E \approx 4.4\,\mathrm{MWh}
\text{speed} = \frac{d}{t}
n!
100\%
a, b, c
1 + 2 + \ldots + n
x \in S
A \subset B
A \cup B
A \cap B
\forall x
\mathbb{R}
\hat{y} = wx + b
x \gg 1
a \neq 0
a \implies b`.split("\n");

  // And what it may leave as source, but must never say otherwise: things put together.
  const atoms = ["a", "x", "n", "2", "10", "\\pi", "k", "c", "f", "d"];
  const ends = ["", "+1", "-y", " b"];
  const shapes = [
    (a, b) => `${a}(${b})`,
    (a, b) => `${a}^{${b}}`,
    (a, b) => `${a}_{${b}}`,
    (a, b) => `\\frac{${a}}{${b}}`,
    (a, b) => `\\sqrt{${a}}${b}`,
    (a, b) => `\\sqrt[${a}]{${b}}`,
    (a, b) => `${a}${b}`,
    (a, b) => `${a} - ${b}`,
    (a, b) => `-${a}^{-${b}}`,
    (a, b) => `${a}^{${b}^2}`,
    (a, b) => `${a}_{${b}}^{2}`,
    (a, b) => `(${a})(${b})`,
    (a, b) => `(${a})^{${b}}`,
    (a, b) => `(${a}+${b})^2`,
    (a, b) => `[${a}]${b}`,
    (a, b) => `|${a}|^{${b}}`,
    (a, b) => `\\frac{${a}}{${b}}(x)`,
    (a, b) => `\\log_{${a}} ${b}`,
    (a, b) => `\\log(${a}${b})`,
    (a, b) => `\\sin ${a} ${b}`,
    (a, b) => `\\sin(${a}) + ${b}`,
    (a, b) => `\\max_{${a}} ${b}`,
    (a, b) => `\\sum_{${a}} ${b}`,
    (a, b) => `\\int_{${a}}^{${b}} x`,
    (a, b) => `${a}! + ${b}'`,
    (a, b) => `${a} = \\frac{1}{${b}}`,
    (a, b) => `\\frac{\\sqrt{${a}}}{${b}}`,
    (a, b) => `\\sqrt{${a}^{${b}}}`,
    (a, b) => `${a}{(${b})}`,
    (a, b) => `f_{${a}}(${b})`,
    (a, b) => `${a}(${b}, y)`,
    (a, b) => `${a} ${b}(y+1)`,
  ];
  const made = [];
  for (const shape of shapes) {
    for (const [index, first] of atoms.entries()) {
      for (const [at, second] of atoms.entries()) {
        const end = ends[(index + at) % ends.length];
        made.push(shape(first, second), shape(first + end, second), shape(first, second + end));
      }
    }
  }
  const small = [];
  for (let over = 0; over <= 21; over++) for (const under of [1, 2, 3, 4, 5, 8, 10, 11, 100]) small.push(`\\frac{${over}}{${under}}`);
  for (let power = 0; power <= 24; power++) small.push(`x^{${power}}`);
  const rest = [...new Set([...made, ...small])].sort().filter((_, index) => index % 5 === 0 || small.includes(_));
  const formulas = [
    ...said.map((tex) => [tex, math(tex) ?? null, true]),
    ...rest.map((tex) => [tex, math(tex) ?? null, false]),
  ];

  // Whole answers, invented.
  const answers = [
    "Done 🎉 All tests pass ✅.",
    "👍🏽 to that, and 🧑‍💻 ships it 🚀!",
    "| Lamp | State |\n| --- | --- |\n| North | 🟢 |\n| South | 🔴 |\n",
    "Flags 🇯🇵 🇨🇭, keys 1️⃣ #️⃣, marks © ® ™ ↔ and ❤️.",
    "Code keeps it: `say 🚀` here 🚀, and 🤷‍♀️ .",
    "🔥🔥 , then ⚠️ : careful.",
    "The area is $\\pi r^2$, so $r = \\sqrt{\\frac{A}{\\pi}}$.",
    "Energy:\n\n$$\nE = mc^2\n$$\n\nThat is all.",
    "It costs $5 a night, or $0.60 to $12.50 a season.",
    "Inline \\(x^2 + y^2\\) and a block:\n\n\\[\n\\sum_{i=1}^{n} i\n\\]\n",
    "Kept as code: `$x^2$` and `\\(y\\)`.",
    "```math\nx_1 + x_2\n```\n\nAfter it.",
  ];
  const speech = answers.map((answer) => [
    answer,
    readAloudSpeech(answer, true, { emoji }).text,
    readAloudSpeech(answer, true, { emoji, math }).text,
  ]);
  writeFileSync(
    new URL("expected/read_aloud_words.json", import.meta.url),
    `{"formulas":[\n${formulas.map((one) => JSON.stringify(one)).join(",\n")}\n],"speech":[\n${speech.map((one) => JSON.stringify(one)).join(",\n")}\n]}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}
