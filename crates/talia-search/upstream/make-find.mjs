// Records upstream's text of rendered messages and where queries occur in it.
//
//   . scripts/upstream-env.sh
//   node crates/talia-search/upstream/make-find.mjs
import { cleanUp, shared, write } from "./lib.mjs";

const Find = await shared("threadFindText.ts");
const Occurrences = await shared("threadSearch.ts");

const cwd = "/work/talia";
const skills = [
  { name: "review", displayName: "Code Review" },
  { name: "deploy", displayName: "  " },
  { name: "ns:ship", displayName: "Ship It" },
];

const F = "```";
// Known to differ, and so left out: single-tilde strikethrough, an image
// given by reference, and a path in a raw <code> element.
const markdown = [
  "plain answer about the auth token",
  "two paragraphs\n\nsecond one\nwrapped line\n\n\nthird",
  "a line with `inline_code` and `word` spans",
  "# Heading\n\nBody under it.\n\n## Second *emphasis* **strong** ~~gone~~",
  "- one\n- two\n- three",
  "- one\n\n- two\n\n- loose three",
  "1. first\n2. second\n   - nested a\n   - nested b\n3. third",
  "- item with\n  a continuation\n- [x] done task\n- [ ] open task",
  "> a quote\n> on two lines\n\nafter",
  `before\n\n${F}ts\nconst token = "auth";\n  indented();\n${F}\n\nafter`,
  `- step\n\n  ${F}sh\n  cargo test\n  ${F}\n- next`,
  "| Name | Value |\n| --- | ---: |\n| auth | `true` |\n| token | 42 |",
  "See [the docs](https://example.com/docs) and <https://example.com/a>.",
  "Bare https://example.com/path and www.example.org here.",
  "Edited `src/auth/token.rs:42` and `crates/talia-search/src/lib.rs`.",
  "Both `a/mod.rs` and `b/mod.rs` changed, plus `mod.rs:7:3`.",
  "Range `src/main.rs:10-20`, hash `src/main.rs#L5C2`, home `~/notes/todo.md`.",
  "Not files: `cargo test`, `v1.2.3`, `example.com:8080`, `127.0.0.1:4176`, `a.b()`, `Makefile:3`.",
  "Link to [token.rs](src/auth/token.rs) and [the token module](src/auth/token.rs:12).",
  "Absolute [x](/work/talia/src/lib.rs#L10-L12) and [notes](./notes.md) and [dir](docs/).",
  "A file URL [f](file:///work/talia/a%20b.txt) and [spaces](<docs/My File.md>).",
  "![screenshot](shots/one.png) alt only, ![doc](docs/spec.pdf) as a chip",
  "[![badge](https://img.example/x.svg)](https://ci.example)",
  "Line one  \nhard broken\\\nand again",
  "text<br>broken<br/>by html, <b>bold</b> <span>span</span>",
  "<details><summary>More</summary>\n\nhidden auth text\n\n</details>",
  "<!-- a comment --> visible &amp; decoded &lt;tag&gt; &#42; &copy;",
  "<div>\nblock html token\n</div>",
  "A footnote[^1] and another[^b].\n\n[^1]: first note\n[^b]: second note",
  "★ Insight ─────────────────────\nfirst point\n`second` point\n─────────────────────\n\nplain after",
  "`★ Insight ─────────────────────`\n- bullet one\n- bullet two\n`─────────────────────`",
  "soft\nbreaks\nstay joined\n\n* list*ish",
  "CRLF line\r\nsecond\r\n\r\nthird",
  "Escapes \\* not emphasis \\_ and \\[brackets\\] & an ampersand",
  "Currency $5 and $review is a skill, **$review** too, $ns:ship. but $20k is money",
  "---\n\nafter a rule\n\n***",
  "Setext\n===\n\nAnother\n---",
  "    indented code block\n    second line",
  "trailing spaces   \n\n   leading spaces",
  "emoji 🎉 and 日本語の**テキスト**です",
  "> [!NOTE]\n> alert body",
  "see the [quote](t3-citation://v1/a/b/c?text=q&start=0&end=1&prefix=&suffix=&comment=my%20comment) here",
  "",
  "   ",
  "see /work/talia/src/lib.rs for details, and ~/notes/todo.md:4.",
  "nested **bold _and italic_** with `code` in a [link *text*](https://x.test)",
  "1. one\n\n   paragraph in one\n\n2. two\n\n> - quoted list\n> - more",
  "| a | b |\n|---|---|\n| `src/a.rs` | **x** [y](y.md) |\n| | empty |",
  "Line with trailing backslash\\\n\n<https://auto.test> <user@example.com> and user@example.com",
  "Term\n: not a definition\n\n~~~\nfenced with tildes\n~~~\n\nunclosed:\n```\ncode to the end",
  "Emoji :smile: and a URL in parens (https://example.com/a_(b)) done",
];

const user = [
  "please fix the auth token",
  "first line\nsecond line\n\nthird",
  "run $review and $deploy then $unknown, ($ns:ship)!",
  "look at src/auth/token.rs:42 and /work/talia/README.md",
  "**bold** request with `src/lib.rs`",
  "- a list\n- of items\nwith a lazy line",
  "raw <b>html</b> stays <br> literal",
  "a [skill file](t3-context://v1/file/abc123) reference and more",
  "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]",
  "Ultrathink:\n[User attached one or more files without additional text. Respond using the conversation context and the attached files.]",
  "price is $5 / month * 2",
  `${F}\ncode from the user\n${F}`,
];

const plans = [
  "# Ship search\n\n## Summary\n\nIndex the messages.\n\n## Steps\n\n1. index\n2. query",
  "## Fix `auth` \\*bug\\*\n\nDo the thing.",
  "No heading here, just prose about a plan.",
  "Intro line.\n\n# Later title\n\nbody",
  "Title\n=====\n\nbody text",
];

const assistant = (text, streaming = false) =>
  Find.searchableMessageSegments({ role: "assistant", text, streaming }, cwd, skills, "dark", false, "/home/someone");

const messages = [
  ...markdown.map((text) => ({ role: "assistant", text, streaming: false, expected: assistant(text) })),
  { role: "assistant", text: "", streaming: true, expected: assistant("", true) },
  ...[...user, ...markdown.slice(0, 16)].map((text) => ({
    role: "user",
    text,
    streaming: false,
    expected: Find.searchableMessageSegments(
      { role: "user", text, streaming: false, context: [] },
      cwd,
      skills,
      "dark",
      false,
      "/home/someone",
    ),
  })),
];

const proposed = plans.map((text) => ({
  text,
  expected: Find.searchablePlanSegments(text, cwd, "dark", false, "/home/someone"),
}));

const texts = [
  "Auth AUTH auth authauth",
  "İstanbul istanbul ISTANBUL i̇stanbul",
  "Kelvin K and k, \u212a",
  "curly ‘single’ and “double” quotes, straight 'single' \"double\"",
  "σοφος ΣΟΦΟΣ Σοφός",
  "café cafe\u0301 CAFÉ cafe",
  "한 하 \u1112\u1161\u11ab \u1112\u1161",
  "ế e\u0302\u0301 ê\u0301",
  "two  spaces\nand\ta tab  and more",
  "  leading and   trailing  ",
  "aaaa",
  "🎉🎉 party 🎉",
  "가나다 がぎ か\u3099",
  "naïve nai\u0308ve",
  "weiß WEIẞ",
];
const queries = [
  "a", "au", "auth", "AUTH", "aa", "istanbul", "İstanbul", "i", "k", "kelvin k", "'single'",
  "\"double\"", "’single’", "σοφος", "ΣΟΦΟΣ", "ς", "cafe", "café", "cafe\u0301", "하", "한",
  "\u1112\u1161", "ế", "ê", "two spaces", "spaces and a", " leading", "  trailing", "🎉", "🎉 p",
  "が", "か", "nai", "naïve", "weiß", "weiss", "e", "\u0301",
];
const occurrences = queries.map((query) => ({
  query,
  found: texts.map((text) => {
    const lengths = [];
    const offsets = Occurrences.findThreadSearchOccurrences(text, query, lengths);
    return offsets.map((offset, at) => [offset, lengths[at]]);
  }),
}));

write("find.json", { cwd, skills, messages, plans: proposed, texts, occurrences });
cleanUp();
