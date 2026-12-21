// Counts made-up monograms with upstream's `countProjectMonogramGraphemes`.
//
//   . scripts/upstream-env.sh
//   node crates/talia-projects/upstream/make-monogram-fixtures.mjs
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { load } from "./lib.mjs";

const { countProjectMonogramGraphemes } = await load(
  "../../packages/shared/src/projectMonogram.ts",
);

const written = [
  "",
  "a",
  "ab",
  "abc",
  "A1",
  "e\u0301a",
  "क्ष",
  "क्षत्र",
  "श्री",
  "ক্ষ",
  "ਸ੍ਰ",
  "ಕ್ಷ",
  "ര്\u200d",
  "ខ្ម",
  "က္က",
  "ᬓ᭄ᬱ",
  "ꦏ꧀ꦱ",
  "สำ",
  "ສຳ",
  "漢字",
  "한글",
  "\u{11107}\u{11133}\u{11107}",
  "a\u{11133}\u{11107}",
  "\u{1140E}\u{11442}\u{1140E}",
  "\u{11F12}\u{11F42}\u{11F12}",
  "ᨠ᩠ᨿ",
];

// One letter, one virama or stacker and a few marks of each script the rules
// name, mixed at random so that the rules meet each other.
const pool = [
  "a", "1", "\u0301", "\u200d", "ा",
  "क", "\u094d", "ষ", "\u09cd", "ਕ", "\u0a4d", "ક", "\u0acd", "କ", "\u0b4d",
  "క", "\u0c4d", "ಕ", "\u0ccd", "ക", "\u0d4d", "\u{11013}", "\u{11046}",
  "\u{11315}", "\u{1134d}", "\u{1158e}", "\u{115bf}", "ក", "\u17d2", "ක", "\u0dca",
  "က", "\u1039", "\u102b", "\u1038", "ᬓ", "\u1b44", "ᮊ", "\u1bab", "ꦏ", "\ua9c0",
  "ꯀ", "\uaaf6", "\u{11107}", "\u{11133}", "\u{1140e}", "\u{11442}", "\u{11f12}",
  "\u{11f42}", "ᨠ", "\u1a60", "\u1a56", "\u1a63", "น", "\u0e4d", "\u0e32", "ນ",
  "\u0ecd", "\u0eb2", " ", "-",
];

// Repeatable: the same cases on every run.
let seed = 7;
const random = (below) => {
  seed = (seed * 48271) % 2147483647;
  return seed % below;
};
const mixed = [];
for (let index = 0; index < 1500; index += 1) {
  // Mostly a letter with its own virama, else anything at all.
  let text = "";
  const length = 1 + random(6);
  for (let at = 0; at < length; at += 1) {
    if (random(2) === 0) {
      const pair = 5 + 2 * random(8);
      text += [pool[pair], pool[pair + 1], pool[pair]].slice(0, 1 + random(3)).join("");
    } else {
      text += pool[random(pool.length)];
    }
  }
  mixed.push(text);
}

const cases = [...written, ...mixed].map((text) => [text, countProjectMonogramGraphemes(text)]);
const out = NodePath.join(import.meta.dirname, "../tests/fixtures/monogram.json");
NodeFS.writeFileSync(out, `[\n${cases.map((entry) => JSON.stringify(entry)).join(",\n")}\n]\n`);
console.log(`${cases.length} cases`);
