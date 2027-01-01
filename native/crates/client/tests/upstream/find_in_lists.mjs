// Writes expected/find_in_lists.json: what the lists of the web app find, by its own code, for made-up
// words and queries: the titles of threads, the names in the sentence over the settings, and the
// models and voices, which Base UI filters, the name and the id each by itself.
// Needs `. scripts/upstream-env.sh`, then `node find_in_lists.mjs`.
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";

const root = process.env.TALIA_UPSTREAM;
const { threadTitleMatchesQuery } = await import(
  `${root}/packages/client-runtime/src/state/threadSearch.ts`
);
const { foldSearchText } = await import(`${root}/packages/shared/src/path.ts`);
// The package does not offer it by name; `useComboboxFilter` is made of it.
const react = createRequire(`${root}/apps/web/package.json`).resolve("@base-ui/react/combobox");
const { getFilter } = createRequire(react)("../internals/filter.js");
// `SettingsScopeSentence.tsx`, `choiceValues`.
const inName = (words, query) => foldSearchText(words).includes(foldSearchText(query.trim()));
const filter = getFilter({ locale: "en" });

const WORDS = [
  "Harbour north pier",
  "Fix the \u201cfog signal\u201d at night",
  '"Fog" first, lamp later',
  "Caf\u00e9 Z\u00fcrich na\u00efve \u0141\u00f3d\u017a",
  "Cafe\u0301 on the quay",
  "STRASSE Stra\u00dfe \u00c6gir \u00d8resund",
  "\u039f\u03b4\u03cc\u03c2 \u03a3\u03bf\u03c6\u03af\u03b1\u03c2",
  "\u706f\u53f0\u306e\u971c \u30ac\u30a4\u30c9",
  "\u0130zmir limani",
  "The keeper\u2019s  log",
  "eleven_multilingual_v2",
  "gpt-4o-mini-tts",
  "Desk 192.168.1.20 /srv/harbour/lamp",
];
const QUERIES = [
  "", "  ", "harbour pier", "pier harbour", "north pi", "HARBOUR", "harbor", '"north pier"', '"harbour pier"',
  "\u201cfog signal\u201d", "fog signal", "signal fog", '"fog', "lamp first", "cafe", "caf\u00e9", "CAF\u00c9 quay", "zurich", "z\u00fcrich naive",
  "lodz", "strasse", "stra\u00dfe", "aegir", "oresund", "\u03bf\u03b4\u03bf\u03c3", "\u03bf\u03b4\u03cc\u03c2", "\u03c3\u03bf\u03c6\u03b9\u03b1\u03c3", "\u706f\u53f0", "\u971c",
  "izmir", "keeper's log", "keeper\u2019s", "multilingual v2", "multilingual_v2", "v2 eleven", "gpt4o", "gpt 4o", "gpt-4o mini", "192.168", "srv/harbour", "srv harbour", "desk lamp",
];
const cases = WORDS.flatMap((words) =>
  QUERIES.map((query) => ({
    words,
    query,
    title: threadTitleMatchesQuery(words, query),
    name: inName(words, query),
    label: filter.contains(words, query.trim()),
  })),
);
// `CatalogCombobox.tsx`, its `filter`.
const ROWS = [
  ["Flash v2", "eleven_flash_v2"],
  ["Ara", "ara"],
  ["Grok TTS", "grok-tts"],
  ["Gr\u00fc\u00df Gott", "voice42"],
  ["GPT-4o mini TTS (2025-12-15)", "openai/gpt-4o-mini-tts-2025-12-15"],
];
const ASKED = [
  "v2 eleven", "v2", "flash v2", "flash_v2", "eleven flash", "flash v2 eleven", ".", "-", "_", "..", "--", ". .", "\u2019", "ara ara",
  "ara", "tts grok", "grok-", "grok tts", "gott voice", "gott", "voice42", "tts openai", "openai gpt", "mini-tts", "(2025",
];
const rows = ROWS.flatMap(([name, id]) =>
  ASKED.map((query) => ({ name, id, query, found: filter.contains(name, query) || filter.contains(id, query) })),
);
const lines = (all) => all.map((one) => JSON.stringify(one)).join(",\n");
writeFileSync(
  new URL("expected/find_in_lists.json", import.meta.url),
  `{"words":[\n${lines(cases)}\n],"rows":[\n${lines(rows)}\n]}\n`,
);
