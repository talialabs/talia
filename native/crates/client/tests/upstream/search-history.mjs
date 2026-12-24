// Writes expected/search-history.json: which searches the web app keeps, from its own code, for
// made-up words. Needs `. scripts/upstream-env.sh`, then `node search-history.mjs`.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const source = join(process.env.TALIA_UPSTREAM, "packages/client-runtime/src/searchQueryHistory.ts");
const { rememberSearchQuery, readSearchQueryHistory } = await import(pathToFileURL(source).href);

const ten = Array.from({ length: 10 }, (_, at) => `search ${at}`);
// [history, the words searched for]
const REMEMBER = [
  [[], "lamp"],
  [["fog"], "lamp"],
  [["fog", "lamp"], "lamp"],
  [["lamp", "fog"], "lamp"],
  [["lamp"], ""],
  [["lamp"], "   "],
  [["lamp"], "  fog  "],
  [["lamp"], "Lamp"],
  [["fog horn"], "fog  horn"],
  [ten, "new"],
  [ten, "search 9"],
  [ten, "  "],
  // What JavaScript takes for space around a word, and what it does not.
  [[], "\u00a0\ufeff\tlamp\u3000\u2028"],
  [[], "\u0085lamp\u0085"],
  [[], "\u200blamp\u200b"],
  [["\ud83d\udd26"], "\ud83d\udd26 torch"],
];
const KEPT = [
  null,
  "lamp",
  { queries: ["lamp"] },
  [],
  ["lamp", "fog"],
  ["lamp", 3, null, ["fog"], "horn"],
  [" lamp ", "lamp", "", "   ", "fog"],
  [...ten, "one more"],
  ["a", "a", ...ten],
  ["\ufefflamp", "\u0085fog"],
];

const expected = {
  remember: REMEMBER.map(([history, value]) => ({
    history,
    value,
    after: rememberSearchQuery(history, value),
  })),
  read: KEPT.map((kept) => ({ kept, read: readSearchQueryHistory(kept) })),
};
mkdirSync(new URL("expected", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/search-history.json", import.meta.url),
  `${JSON.stringify(expected, null, 1)}\n`,
);
