// What the web app sends of the draft with a transcript to be cleaned, by its own `cleanupContext`.
// Run from this folder after `. ../../../../../scripts/upstream-env.sh`.
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

const source = execFileSync(
  "git",
  [
    "-C",
    process.env.TALIA_UPSTREAM,
    "show",
    "6deba9acf3:apps/web/src/speech/voiceInputSession.ts",
  ],
  { encoding: "utf8" },
);
const from = source.indexOf("function cleanupContext(");
const to = source.indexOf("\n}\n", from) + 3;
const code = stripTypeScriptTypes(source.slice(from, to));
const cleanupContext = new Function(`${code}; return cleanupContext;`)();

let seed = 7;
const below = (n) => (seed = (seed * 48271) % 2147483647) % n;
const letters = ["a", "b", " ", "\n", "é", "я", "中"];
const cases = [];
for (let index = 0; index < 60; index++) {
  const length = [0, 5, 40, 1023, 1025, 2500, 4000][below(7)];
  const text = Array.from({ length }, () => letters[below(letters.length)]).join("");
  const start = below(length + 1);
  const end = index % 2 ? start : start + below(length - start + 1);
  const bytes = (at) => Buffer.byteLength(text.slice(0, at));
  const sent = cleanupContext({ text, selection: { start, end } });
  cases.push({ text, start: bytes(start), end: bytes(end), sent });
}
writeFileSync("expected/cleanup.json", `${JSON.stringify(cases)}\n`);
console.log(cases.length);
