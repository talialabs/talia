// Documents to read as markdown, and markdown to write as documents.

import { ADF } from "./tracker-fixtures.mjs";

const doc = (...content) => ({ type: "doc", version: 1, content });
const p = (...content) => ({ type: "paragraph", content });
const t = (text, ...marks) => (marks.length === 0 ? { type: "text", text } : { type: "text", text, marks });
const cell = (type, ...content) => ({ type, content });
const row = (...content) => ({ type: "tableRow", content });

export const adfCases = [
  ADF,
  null,
  "a string already",
  {},
  doc(),
  doc(p(t("plain"))),
  doc(p(t("  ", { type: "strong" }), t("x", { type: "strike" }, { type: "em" }))),
  doc(p(t("a`b``c", { type: "code" }), t("`", { type: "code" }), t(" x ", { type: "code" }))),
  doc(p(t("u_v _w_ x__y 1_2 é_è"))),
  doc(p(t("> quote\n  - item\n + plus\n=== \n12) twelve"))),
  doc({ type: "heading", attrs: { level: 9 }, content: [t("deep ##")] }),
  doc({ type: "orderedList", content: [{ type: "listItem", content: [p(t("a")), p(t("b"))] }, { type: "listItem", content: [p(t("c"))] }] }),
  doc({ type: "panel", content: [p(t("in a panel")), p()] }),
  doc({ type: "expand", content: [p(t("untitled"))] }),
  doc({ type: "table", content: [] }),
  doc({ type: "table", content: [row(cell("tableHeader", p(t("h")))), row(cell("tableCell", p(t("a"), { type: "hardBreak" }, t("b"))))] }),
  doc({ type: "table", content: [row(cell("tableHeader", p(t("h")), p(t("two"))))] }),
  doc({ type: "table", content: [row({ type: "tableHeader", attrs: { colspan: 2 }, content: [p(t("wide"))] })] }),
  doc(p(t("sub", { type: "subsup", attrs: { type: "sub" } }))),
  doc({ type: "taskList", content: [{ type: "taskList", content: [] }] }),
  doc(p(t("angle", { type: "link", attrs: { href: "https://example.com/<a> b" } }), t("\\", { type: "link", attrs: { href: "a\\(b)" } }))),
  doc({ type: "codeBlock", content: [t("````")] }),
  doc(p({ type: "mention", attrs: {} }, { type: "emoji", attrs: { text: "😀" } }, { type: "date", attrs: {} }, { type: "inlineCard", attrs: {} })),
];

export const markdownCases = [
  "",
  "   ",
  "plain",
  "Some **bold** *em* ~~gone~~ `code` words",
  "**bold `code` [link](https://example.com)**",
  "*a **b** c* **x *y* z**",
  "# One\n\n## Two\n\ntext\n###### Six",
  "line one\nline two  \nline three\\\nline four",
  "```rs\nfn main() {}\n```\n\n```\nbare\n```\n\n    indented",
  "- a\n- b\n  - c\n\n1. one\n2. two\n\n3) three",
  "5. five\n6. six",
  "- [x] done\n- [ ] not done",
  "- [x] done\n- plain",
  "- [ ] parent\n  - [ ] child",
  "1. [x] numbered",
  "- item\n\n  second paragraph\n\n  ```\n  code\n  ```",
  "> quoted\n> more\n>\n> > nested\n\n> # heading in quote\n> ---",
  "---\n\n***",
  "| a | b |\n|---|:-:|\n| 1 | **2** |\n| 3 |",
  "> | a |\n> |---|\n> | 1 |",
  "![alt](https://example.com/i.png) ![](https://example.com/j.png)",
  "[titled](https://example.com \"title\")",
  "<https://example.com> and https://bare.example.com/path?q=1. Also www.example.com, and (see https://example.com/a_(b)).",
  "mail me@example.com now",
  "[ref][a] and [b] and ![c][a]\n\n[a]: https://example.com/a\n[B]: https://example.com/b\n[a]: https://example.com/second",
  "<div>html</div>\n\ninline <b>bold</b> <!-- note -->",
  "a &amp; b &lt; c \\* d",
  "#no heading\n\nterm\n: not a definition",
  "Setext\n===\n\nOther\n---",
  "* [ ]\n* [x] ",
  "text\n\n\n\nmore",
  "footnote[^1]\n\n[^1]: note",
  "a ~single~ tilde",
  "\tcode with tab",
  "- a\n\n- loose b",
  "**unclosed and _half",
  "nbsp\u00a0here and emoji 🎉 then **é**",
];
