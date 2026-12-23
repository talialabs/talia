// Writes expected/file_find.json: what the matching of the web app's code editor (@pierre/diffs)
// finds in a few lines. Needs `. scripts/upstream-env.sh`, then `node file_find.mjs`.
import { mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const store = join(upstream, "node_modules/.pnpm");
const pierre = readdirSync(store).find((name) => name.startsWith("@pierre+diffs@"));
const search = join(store, pierre, "node_modules/@pierre/diffs/dist/search/index.js");
const { searchDocument } = await import(pathToFileURL(search));

const LINES = [
  "const Lamp = lamp(lamps);",
  "  // The LAMP is lit; lamp_off() and lamp-on stay.",
  "a.b[0] += 1 + (a.b[1] ?? $x);",
  "Grüße, grüsse und GRÜSSE",
  "",
  "x = 'x' \"x\" `x` <x> {x} x\ty",
  "😀lamp😀 lamp",
  "aaaa",
  "éclair ÉCLAIR",
];

const starts = [];
let length = 0;
for (const line of LINES) {
  starts.push(length);
  length += line.length + 1;
}
const all = LINES.join("\n");
const document = {
  textLength: all.length,
  lineCount: LINES.length,
  getLineText: (line) => LINES[line],
  getLineStartOffset: (line) => starts[line],
  charAt: (offset) => all.charAt(offset),
};

const TEXTS = ["lamp", "Lamp", "a.b", "a", "aa", "x", "grüße", "GRÜSSE", "éclair", "😀", "(", "$x", "no such", ""];
const EXPRESSIONS = ["l.mp", "\\bla", "a+", "[0-9]+", "^\\s*//", "x$", "lamp|off", "(", "a*", "\\n", "é.", "a{2}"];

const cases = [];
const run = (text, regex) => {
  for (const caseSensitive of [false, true]) {
    for (const wholeWord of [false, true]) {
      const params = { text, regex, caseSensitive, wholeWord };
      const matches = searchDocument(document, params).map(([from, to]) => {
        const line = starts.findLastIndex((start) => start <= from);
        return [line, from - starts[line], to - starts[line]];
      });
      cases.push({ ...params, matches });
    }
  }
};
TEXTS.forEach((text) => run(text, false));
EXPRESSIONS.forEach((text) => run(text, true));

mkdirSync(new URL("expected", import.meta.url), { recursive: true });
const lines = cases.map((one) => `    ${JSON.stringify(one)}`).join(",\n");
writeFileSync(
  new URL("expected/file_find.json", import.meta.url),
  `{\n  "lines": ${JSON.stringify(LINES)},\n  "cases": [\n${lines}\n  ]\n}\n`,
);
