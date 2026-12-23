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
  const { markdownMathRanges } = await import(join(dir, "markdownMath.ts"));
  const speech = answers.map((answer) => [
    answer,
    readAloudSpeech(answer, true, { emoji }).text,
    readAloudSpeech(answer, true, { emoji, math }).text,
    // What the server is asked to say, and what it answers.
    markdownMathRanges(answer).map(({ tex, display }) => [tex.trim(), display, math(tex) ?? null]),
  ]);
  // Estimated word times and the loudness at a second, from the functions of `readAloud.ts` of
  // the client runtime, which are not exported: their own source is run.
  const runtime = show("packages/client-runtime/src/readAloud.ts");
  const cut = (from, to) => runtime.slice(runtime.indexOf(from), runtime.indexOf(to));
  writeFileSync(
    join(dir, "timing.ts"),
    cut("/** Spreads the words", "export type PlaybackClock") +
      cut("/** The loudness at `seconds`", "/**\n * Follows a synthesis") +
      "export { estimateWordTimings, levelAt };\n",
  );
  const { estimateWordTimings, levelAt } = await import(join(dir, "timing.ts"));
  const round = (value) => Math.round(value * 1000) / 1000;
  const text = "The lamp turns, slowly. Every ten seconds: 灯は点いています。 🚀 done";
  const levels = [0, 0.1, 0.2, 0.3, 0.4].map((seconds, index) => ({ seconds, level: [0, 0.5, 1, 0.25, 0.75][index] }));
  const timing = {
    text,
    estimated: estimateWordTimings(text, 8).map((word) => [word.start, word.end, round(word.startSeconds)]),
    levels,
    levelAt: [-1, 0, 0.04, 0.06, 0.15, 0.26, 0.4, 0.45, 0.5, 0.6, 3].map((seconds) => [seconds, round(levelAt(levels, seconds))]),
  };
  writeFileSync(
    new URL("expected/read_aloud_words.json", import.meta.url),
    `{"speech":[\n${speech.map((one) => JSON.stringify(one)).join(",\n")}\n],\n"timing":${JSON.stringify(timing)}}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}
