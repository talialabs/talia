// Writes what a pull request's markdown field completes, from the web app's own code:
// tests/upstream/expected/comment_help.json. Places are in bytes, as the client counts them.
// Needs `. scripts/upstream-env.sh`, then `node comment_help.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { withPackages } from "./web.mjs";

const bytes = (text, units) => Buffer.byteLength(text.slice(0, units), "utf8");

const both = { mentions: true, referenceSigils: ["#"] };
const all = { mentions: true, referenceSigils: ["#", "!"] };
const only = { referenceSigils: ["!"] };
const none = {};

// `|` is where the caret is.
const typed = [
  "@|", "@ab|", "hi @ab|", "hi @ab| there", "hi @ab|c", "(@ab|)", "((cc @a.b-c|))", "a@b|",
  "#|", "#12|", "see #12| now", "(#12|)", "#12|)", "!7|", "#fix-thing|", "#a.b|", "@-a|", "@_a|",
  "@é|", "@é́|", "@́|", "@名前|", "好，@ab|", "好。#3|", "@ab|。", "@ab|,", "@ab|.",
  "word #|1", "x\n@|", "x\t#4|", "x #5|", "x﻿@y|", "x#|", "##1|", "@@a|",
  "#１２|", "@ab|！", "😀@ab|", "@ab|😀", "@Σ|", "$a|", "/x|", "@a b|", "[@ab|]", "“@ab|",
];

const at = (marked) => {
  const units = marked.indexOf("|");
  return { text: marked.slice(0, units) + marked.slice(units + 1), units };
};

const replaced = [
  ["@ab|", "@abby"], ["@ab| x", "@abby"], ["@ab|\tx", "@abby"], ["@ab|\nx", "@abby"],
  ["(@ab|)", "@abby"], ["@ab|。", "@abby"], ["see #1| end", "#12"], ["é @|", "@名"],
  ["@ab|　", "@abby"],
];

const searches = [
  ["#", "#007"], ["#", "#000"], ["#", "#0a"], ["#", "#"], ["#", "@ab"], ["#", null], ["@", "@007"],
  ["@", "@ab"], ["!", "!01"],
];

const long = ["a".repeat(130), "é".repeat(101), "é".repeat(60), "a".repeat(99) + "😀b", "a".repeat(98) + "😀bc"];

const options = {
  authors: [
    { login: "amelie", name: "Amélie Poulain", avatarUrl: null },
    { login: "bob", name: null, avatarUrl: null },
    { login: "carol", name: "Sigrid Straße", avatarUrl: null },
    { login: "dimitris", name: "ΓΙΩΡΓΟΣ", avatarUrl: null },
    ...Array.from({ length: 10 }, (_, i) => ({ login: `user${i}`, name: null, avatarUrl: null })),
  ],
  references: [
    { reference: "#12", kind: "issue", number: 12, title: "Crème brûlée", state: "open" },
    { reference: "#120", kind: "change-request", number: 120, title: "Fix the thing", state: "merged" },
    { reference: "!12", kind: "change-request", number: 12, title: "Fix the other", state: "closed" },
    { reference: "#7", kind: "issue", number: 7, title: "fix 12 more", state: "closed" },
    ...Array.from({ length: 10 }, (_, i) => ({ reference: `#${300 + i}`, kind: "issue", number: 300 + i, title: "many", state: "open" })),
  ],
};

const asked = [
  "@|", "@a|", "@AM|", "@amelie p|", "@amél|", "@ame|", "@pou|", "@straße|", "@γιωργος|", "@γιωργοσ|",
  "@user|", "@zzz|", "#|", "#1|", "#012|", "#fix|", "#creme|", "#thing|", "!1|", "!fix|", "#3|",
];

await withPackages(async (dir) => {
  const web = await import(join(dir, "packages/shared/src/pullRequestComposerTrigger.ts"));
  const detect = [];
  for (const marked of typed) {
    const { text, units } = at(marked);
    for (const [name, support] of Object.entries({ both, all, only, none })) {
      const found = web.detectPullRequestComposerTrigger(text, units, support);
      detect.push({
        text,
        cursor: bytes(text, units),
        support: name,
        found: found && {
          sigil: found.sigil,
          query: found.query,
          start: bytes(text, found.rangeStart),
          end: bytes(text, found.rangeEnd),
        },
      });
    }
  }
  const insert = replaced.map(([marked, token]) => {
    const { text, units } = at(marked);
    const trigger = web.detectPullRequestComposerTrigger(text, units, all);
    const next = web.insertPullRequestCompletion(text, trigger, token);
    return {
      text,
      cursor: bytes(text, units),
      token,
      after: next.text,
      caret: bytes(next.text, next.cursor),
      still: next.stillTriggers,
    };
  });
  const keys = long.map((query) => ({ query, key: web.pullRequestCompletionKey({ sigil: "@", query }) }));
  const search = searches.map(([sigil, rested]) => ({
    sigil,
    rested,
    search: web.debouncedPullRequestCompletionSearch({ sigil }, rested) ?? null,
  }));
  const narrow = asked.map((marked) => {
    const { text, units } = at(marked);
    const trigger = web.detectPullRequestComposerTrigger(text, units, all);
    return {
      text,
      cursor: bytes(text, units),
      tokens: trigger ? web.pullRequestCompletions(trigger, options, 8).map((one) => one.token) : null,
    };
  });
  writeFileSync(
    join(import.meta.dirname, "expected/comment_help.json"),
    `${JSON.stringify({ options, detect, insert, keys, search, narrow }, null, 1)}\n`,
  );
});
