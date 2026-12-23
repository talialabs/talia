// Writes expected/vocabulary.json: what the web app's own dictionary editor and vocabulary do with
// made-up words. Needs `. scripts/upstream-env.sh`, then `node vocabulary.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const show = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 26,
  });
const between = (text, from, to) => {
  const start = text.indexOf(from);
  const end = text.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`not found: ${from}`);
  return text.slice(start, end);
};
const shared = show("packages/shared/src/speech.ts");
const panel = show("apps/web/src/components/settings/VoiceSettingsPanel.tsx");
const source = [
  between(shared, "const vocabularyKey", "  return { speechCustomWords, speechHints };"),
  "  return { speechCustomWords, speechHints };\n}",
  between(panel, "const normalizeTerm", "type ModelCardProps"),
  `export function editor(words: any, termDraft: string, aliasDraft: any) {
  const disabled = false;
  let next: any = null;
  const onChange = (words: any) => { next = words; };
  const setTermDraft = (_: string) => {};
  const setAliasDraft = (_: any) => {};
  const termInputRef: any = { current: null };
`,
  between(panel, "  const spellings = spellingsOf(words);", "  return (\n"),
  `  if (aliasDraft) addAlias(); else addTerm();
  return next;
}`,
].join("\n");
const folder = mkdtempSync(join(tmpdir(), "talia-vocabulary-"));
writeFileSync(join(folder, "words.ts"), source);
const web = await import(join(folder, "words.ts"));

let state = 11;
const pick = (count) => {
  state = (Math.imul(state, 1_664_525) + 1_013_904_223) >>> 0;
  return (state >>> 8) % count;
};
const WORDS = ["Talia", "talia", "Rune", "  two   words ", "", "Ünal", "ünal", "x".repeat(50), "y".repeat(51), "😀".repeat(26), "sorry"];
const word = () => WORDS[pick(WORDS.length)];
const many = (most, make) => Array.from({ length: pick(most + 1) }, make);
const entry = () => ({ term: word().trim() || "one", aliases: many(3, word) });

const cases = Array.from({ length: 300 }, (_, at) => {
  const words = many(4, entry);
  if (at % 50 === 1) words.push(...Array.from({ length: 98 }, (_, n) => ({ term: `w${n}`, aliases: [] })));
  if (at % 40 === 2) words.push({ term: "full", aliases: "abcdefgh".split("") });
  const personal = many(4, entry);
  const hints = many(3, word);
  const draft = many(4, word).join(pick(2) === 0 ? "," : "\n");
  const term = words.length && pick(5) !== 0 ? words[words.length - 1].term : "gone";
  const value = word();
  return {
    words,
    draft,
    added: web.editor(words, draft, null),
    term,
    value,
    aliased: web.editor(words, "", { term, value }),
    personal,
    hints,
    vocabulary: web.resolveSpeechVocabulary({ personal, project: words, hints }),
  };
});

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/vocabulary.json", import.meta.url),
  `[\n${cases.map((one) => JSON.stringify(one)).join(",\n")}\n]\n`,
);
rmSync(folder, { recursive: true });
