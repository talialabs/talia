// Records into tests/fixtures/embeds.json what upstream's
// generatedImageMarkdown.ts appends to a reply; `src/oracle_tests.rs` compares.
import * as fs from "node:fs";
import { crate, load } from "./upstream.mjs";

const { appendGeneratedImageEmbeds } = await load("packages/shared/src/generatedImageMarkdown.ts");

const picture = "/home/me/.codex/generated_images/a.png";
const odd = "/tmp/a b%20?#&<>\\c.png";
const replies = [
  "",
  "Here it is.",
  "Here it is.\n",
  `Already ![one](${picture}) shown.`,
  `Already ![one](<${picture}>) shown.`,
  `Already ![one](file://${picture}) shown.`,
  `Already ![one](${picture}?v=2#top) shown.`,
  `![one][ref]\n\n[ref]: ${picture}`,
  `A link [one](${picture}) shows nothing.`,
  `\`![one](${picture})\` in code shows nothing.`,
  "```\ncode",
  "```sh\ncode\n",
  "````\ncode\n```",
  "```\ncode\n```",
  "~~~\ncode\n~~~~  ",
  "~~~\ncode\n```",
  "   ```\ncode\n\n",
  "```",
  "- item\n\n  ```\n  nested",
  "> ```\n> quoted",
  "    ```\nindented",
  "```\nclosed\n```\n\nThen text.",
  "<script>\nlet a;",
  "<PRE class=x>\ntext",
  "<pre>\ntext</pre>",
  "<!-- note",
  "<!-- note -->",
  "<div>\ntext",
  "Text <!-- note",
];
const saved = [[picture], [picture, picture], [odd], [picture, "/tmp/b.png"]];
const cases = [];
for (const text of replies) {
  cases.push({ text, saved: [picture], out: appendGeneratedImageEmbeds(text, [picture]) });
}
for (const paths of saved) {
  cases.push({ text: "Done.", saved: paths, out: appendGeneratedImageEmbeds("Done.", paths) });
}
const once = appendGeneratedImageEmbeds("Done.", [odd]);
cases.push({ text: once, saved: [odd], out: appendGeneratedImageEmbeds(once, [odd]) });
fs.writeFileSync(`${crate}tests/fixtures/embeds.json`, `${JSON.stringify(cases, null, 2)}\n`);
