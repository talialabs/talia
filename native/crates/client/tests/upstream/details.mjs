// Writes expected/details.json: the collapsible parts the web app reads in made-up answers, in the
// order they open. Needs `. scripts/upstream-env.sh`, then `node details.mjs`.
import { mkdirSync, writeFileSync } from "node:fs";
import { tree, close } from "./words.mjs";

const cases = [
  "<details>\n<summary>Log</summary>\n\nthe fog came\n\n</details>",
  "<details open>\n<summary>Log</summary>\n\nthe fog came\n\n</details>\n\nAfter.",
  "Before.\n\n<details>\n<summary>A <b>bold</b> &amp; <code>code</code> one</summary>\n\nx\n\n</details>",
  "<details>\n\nno summary\n\n</details>",
  "<DETAILS OPEN=\"\">\n<SUMMARY>loud</SUMMARY>\n\nx\n\n</DETAILS>",
  "<details class=\"a\" open>\n<summary>with a class</summary>\nx\n</details>",
  "<details><summary>one line</summary>x</details>",
  "<details>\n<summary>outer</summary>\n\n<details>\n<summary>inner</summary>\n\ndeep\n\n</details>\n\n</details>",
  "<details>\n<summary>one</summary>\n\nx\n\n</details>\n\n<details>\n<summary>two</summary>\n\ny\n\n</details>",
  "<details>\n<summary>never closed</summary>\n\nthe rest",
  "```html\n<details>\n<summary>in code</summary>\n</details>\n```",
  "    <details>\n    <summary>indented</summary>\n    </details>",
  "~~~\n<details>\n~~~\n\nwords",
  "Say `<details>` to fold.",
  "<detailsx>\nnot one\n</detailsx>",
  "<details>\n<summary>fenced close</summary>\n\n```\n</details>\n```\n\nstill inside\n\n</details>\n\noutside",
  "<details>\n<summary></summary>\n\nempty title\n\n</details>",
  "  <details>\n<summary>two spaces</summary>\n\nx\n\n</details>",
];

const text = (node) => (node.type === "text" ? node.value : (node.children ?? []).map(text).join(""));
const found = (node, all) => {
  if (node.type === "element" && node.tagName === "details") {
    const summary = node.children.find((child) => child.tagName === "summary");
    const said = summary ? text(summary).split(/\s+/).filter(Boolean).join(" ") : "";
    all.push({ open: node.properties.open !== undefined && node.properties.open !== false, summary: said || "Details" });
  }
  for (const child of node.children ?? []) found(child, all);
  return all;
};
mkdirSync(new URL("expected", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/details.json", import.meta.url),
  `${JSON.stringify(cases.map((words) => ({ words, details: found(tree(words), []) })), null, 1)}\n`);
await close();
