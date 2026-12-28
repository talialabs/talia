// Writes expected/quotes.json: what the redesigned web app's own code makes of a quoted part of an
// answer: how a selection on the page is told, the link that goes into the message and what reads it
// back, the words of its chip, and where "Cite" puts the link into what is written.
//
// The page is made as ChatMarkdown makes it: remark-parse, remark-gfm, remark-rehype, without the
// line breaks a table cannot hold (hast-util-to-jsx-runtime). Its other parts (code colouring,
// file chips) are not run.
// Needs `. scripts/upstream-env.sh`, then `node quotes.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });

const store = join(upstream, "node_modules/.pnpm");
const dependency = async (name) => {
  const folder = readdirSync(store).find((one) => one.startsWith(`${name}@`));
  const require = createRequire(join(store, folder, "node_modules", name, "package.json"));
  return import(require.resolve(name));
};

const MARKDOWN = [
  "The signal waits for two readings below the limit. One is not enough.",
  "## Why **it** waits\n\nThe `delay` is *200 ms*, see [the notes](https://example.com/a).\nA second line.",
  "First paragraph.\n\nSecond paragraph, with more.\n\nThird.",
  "Steps:\n\n- one reading\n- one reading\n  - nested inside\n- last reading\n\nAfter the list.",
  "1. loose one\n\n2. loose two\n\n   with a second paragraph",
  "> quoted words\n> more of them\n\nplain words",
  "| Now | Then |\n| --- | --- |\n| 180 m | **200** m |\n\nUnder the table.",
  "Run this:\n\n```sh\nmake test\nmake run\n```\n\nThen wait.",
  "- [x] done thing\n- [ ] open thing",
  "a hard\\\nbreak and ~~gone~~ words",
  "線性代數 😀 考試  with   blanks\n\nand 😀 more",
  "![a picture](x.png) after it\n\n---\n\nbelow the rule",
  "Tight\n- item then code\n\n  ```\n  inside\n  ```\n- next",
  "## All done\n\nThe **lamp** is [lit].",
];

const TEXTS = [
  "The signal waits for two readings below the limit.",
  "One.\n\nTwo  three\tfour.\n",
  "  padded  ",
  "nur\u00a0ein\u3000Leer\ufeffzeichen und ein \u0085 keines",
  `${"a".repeat(31)}😀bc😀${"d".repeat(31)}`,
  `${"😀".repeat(40)} x ${"😀".repeat(40)}`,
  "線性代數的考試 (part 2) & [more] + 100% ~ done! 'quoted' *bold* a=b?c#d/e\\f",
];
// Parts of each, in UTF-16 units; -1 is the end.
const PARTS = [[0, -1], [0, 3], [4, 10], [3, 8], [5, 9], [31, 33], [33, 35], [80, 83], [2, 8]];
const IDS = [
  ["env-1", "thread:mcp:a/b", "msg_01"],
  ["env (2)", "t!'*~.-_", "claude:msg:%3A é"],
];
const COMMENTS = ["", "  ", "Why two?\nAnd not one & one?", "c".repeat(70), "  spaced \u00a0 comment  "];

// What stands in the field when "Cite" is pressed; `|` is the caret.
const FIELDS = [
  "|", "Hello|", "Hello |", "Hello |world", "Hello| world", "|Hello", "line\n|", "a\t|b",
  "```|", "```\ncode\n```|", "```\ncode\n``` |", "```\ncode\n```|\nmore", "~~~\nx\n~~~|", "> ```\n> x\n> ```|",
  "```\nopen\n``|", "text ```|", "word*|", "`code`|", "snake_|", "(|)", "😀|", "a  |  b",
];

// Links to what a message has beside its words, which become chips like quotes.
const CONTEXTS = [
  "see [a.ts L3](t3-context://v1/review-comment/abc_1) now",
  "![shot](t3-context://v1/image/x-1) and [](t3-context://v1/file/f)",
  "[a](t3-context://v1/File/x) [b](t3-context://v1/file/x/y) [c](t3-context://v1/file/x y) [d](t3-context://v1/file/é)",
  "[[nested]](t3-context://v1/file/a) [two\nlines](t3-context://v1/file/a) [ok](t3-context://v1/file/a)[next](t3-context://v1/file/b)",
  "```\n[in](t3-context://v1/file/a)\n```\n[out](t3-context://v1/file/b)",
  `[  many \\ blanks ](t3-context://v1/thread/a) [x](t3-context://v1/file/${"a".repeat(129)})`,
  "~~~\nopen [in](t3-context://v1/file/a)",
  "線 [線性](t3-context://v1/terminal/t1) 😀",
];

const dir = mkdtempSync(join(tmpdir(), "quotes-"));
try {
  const tar = join(dir, "source.tar");
  git("archive", "-o", tar, WEB, "packages/shared/src", "packages/contracts/src",
    "packages/client-runtime/src/composerEditor", "apps/web/src/lib/assistantTextSelection.ts",
    "apps/web/src/composer-logic.ts");
  execFileSync("tar", ["-xf", tar, "-C", dir]);
  for (const name of ["shared", "contracts", "client-runtime"]) {
    symlinkSync(join(upstream, `packages/${name}/node_modules`), join(dir, `packages/${name}/node_modules`));
    writeFileSync(join(dir, `packages/${name}/package.json`), '{"type":"module"}');
  }
  const local = (file) => {
    const path = join(dir, file);
    const to = (target) => relative(dirname(path), join(dir, target)).replace(/^(?!\.)/, "./");
    return readFileSync(path, "utf8")
      .replace(/"@t3tools\/contracts\/settings"/g, () => `"${to("packages/contracts/src/settings.ts")}"`)
      .replace(/"@t3tools\/contracts"/g, () => `"${to("packages/contracts/src/index.ts")}"`)
      .replace(/"@t3tools\/shared\/([\w./-]+)"/g, (_, name) => `"${to(`packages/shared/src/${name}.ts`)}"`);
  };
  const localise = (folder) => {
    for (const entry of readdirSync(join(dir, folder), { withFileTypes: true })) {
      const file = join(folder, entry.name);
      if (entry.isDirectory()) localise(file);
      else if (file.endsWith(".ts")) writeFileSync(join(dir, file), local(file));
    }
  };
  localise("packages/shared/src");
  localise("packages/client-runtime/src");

  // The reading of the page: the web app's file, without the two things it takes from the styles.
  const reading = join(dir, "packages/shared/src/reading.ts");
  writeFileSync(
    reading,
    readFileSync(join(dir, "apps/web/src/lib/assistantTextSelection.ts"), "utf8")
      .replace(/^import \{ MARKDOWN_CHROME_SELECTOR.*$/m,
        'const MARKDOWN_CHROME_SELECTOR = ".chrome";\nconst mathWrapperOf = (_: unknown): Element | null => null;')
      .replace(/^export \{\n  createAssistantTextSelector,\n  findAssistantCitationText,\n\} from .*$/m, "")
      .replace(/from "@t3tools\/shared\/assistantCitations"/g, 'from "./assistantCitations.ts"')
      .replace(/^import \{ type AssistantCitation \}/m, "import type { AssistantCitation }")
      .replace(/^  type AssistantTextSelector,\n\} from/m, "} from") + "\nexport { readAssistantText };\n",
  );

  const shared = await import(join(dir, "packages/shared/src/assistantCitations.ts"));
  const boundaries = await import(join(dir, "packages/client-runtime/src/composerEditor/inlineContextReferences.ts"));
  const { readAssistantText, captureAssistantTextSelection } = await import(reading);

  const references = await import(join(dir, "packages/shared/src/composerContextReferences.ts"));
  const bytes = (text, units) => Buffer.byteLength(text.slice(0, units), "utf8");
  const boundary = (text, at) => (shared.splitsSurrogatePair(text, at) ? at + 1 : at);

  const selectors = [];
  for (const text of TEXTS) {
    for (const [a, b] of PARTS) {
      const from = boundary(text, Math.min(a, text.length));
      const to = boundary(text, b < 0 ? text.length : Math.min(b, text.length));
      if (to <= from) continue;
      selectors.push({
        text,
        from: bytes(text, from),
        to: bytes(text, to),
        selector: shared.createAssistantTextSelector(text, from, to),
      });
    }
  }

  const citation = (environment, thread, message, selector, comment) =>
    shared.withAssistantCitationComment(
      { version: 1, environmentId: environment, threadId: thread, messageId: message, ...selector },
      comment,
    );
  const links = [];
  for (const [environment, thread, message] of IDS) {
    for (const text of TEXTS) {
      const selector = shared.createAssistantTextSelector(text, 0, text.length);
      for (const comment of COMMENTS) {
        const one = citation(environment, thread, message, selector, comment);
        links.push({
          environment,
          thread,
          message,
          text,
          comment: one.comment ?? null,
          link: shared.serializeAssistantCitation(one),
          label: shared.assistantCitationLabel(one),
        });
      }
    }
  }

  // Messages with links, sound and broken ones: what each app makes of them.
  const sound = shared.serializeAssistantCitation(
    citation("e", "t", "m", { text: "a quote", start: 2, end: 9, prefix: "I ", suffix: " ok" }, ""),
  );
  const noted = shared.serializeAssistantCitation(
    citation("e", "t", "m", { text: "a quote", start: 2, end: 9, prefix: "", suffix: "" }, "why?"),
  );
  const broken = [
    sound.replace("start=2", "start=-2"), sound.replace("end=9", "end=2"), sound.replace("end=9", "end=1e3"),
    sound.replace("text=a+quote", "text=+"), sound.replace("&suffix=+ok", ""), sound.replace(")", "&extra=1)"),
    sound.replace(")", "&end=9)"), sound.replace("/m?", "?"), sound.replace("/m?", "/m/n?"),
    sound.replace("/m?", "/%zz?"), sound.replace("/m?", "/%FF?"), sound.replace("/m?", "/%20?"),
    sound.replace("/m?", "/%20m%20?"), sound.replace(")", "#x)"), sound.replace("text=a+quote", "text=%zz%FF"),
    sound.replace("prefix=I+", `prefix=${"p".repeat(33)}`), sound.replace("end=9", "end=9007199254740993"),
    "[Assistant quote](t3-citation://v1/)", "[Assistant quote](t3-citation://v2/e/t/m?x=1)",
    "[Other](t3-citation://v1/e/t/m)", "[Assistant quote](https://example.com)", sound.slice(0, -1),
    `[Assistant quote](t3-citation://v1/x [Assistant quote](${sound.slice(18)}`,
  ];
  const messages = [
    "no link", sound, `${sound} and then?`, `${noted}\n\nSee ${sound}.`, `a ${sound}${noted} b`,
    ...broken.map((one) => `before ${one} after ${noted}`),
  ].map((text) => ({
    text,
    found: shared.collectAssistantCitations(text).map(({ citation, start, end }) => ({
      start: bytes(text, start),
      end: bytes(text, end),
      environment: citation.environmentId,
      thread: citation.threadId,
      message: citation.messageId,
      quote: citation.text,
      from: citation.start,
      to: citation.end,
      prefix: citation.prefix,
      suffix: citation.suffix,
      comment: citation.comment ?? null,
    })),
    plain: shared.assistantCitationsToPlainText(text),
  }));

  // "Cite" with the caret at `|`.
  const logic = readFileSync(join(dir, "apps/web/src/composer-logic.ts"), "utf8");
  const extend = logic.slice(logic.indexOf("export function extendReplacementRangeForTrailingSpace"));
  const extendFile = join(dir, "packages/shared/src/extend.ts");
  writeFileSync(extendFile, extend.slice(0, extend.indexOf("\n}\n") + 3));
  const { extendReplacementRangeForTrailingSpace } = await import(extendFile);
  const inserted = shared.serializeAssistantCitation(citation("e", "t", "m", { text: "q", start: 0, end: 1, prefix: "", suffix: "" }, ""));
  const fields = FIELDS.map((field) => {
    const at = field.indexOf("|");
    const prompt = field.slice(0, at) + field.slice(at + 1);
    const lead = boundaries.leadingBoundary(prompt, at);
    const chip = `${inserted} `;
    const end = extendReplacementRangeForTrailingSpace(prompt, at, chip);
    return { prompt, at: bytes(prompt, at), result: prompt.slice(0, at) + lead + chip + prompt.slice(end) };
  });

  // The page: each answer as read, and quotes of selections on it.
  const { JSDOM } = await dependency("jsdom");
  const { unified } = await dependency("unified");
  const remarkParse = (await dependency("remark-parse")).default;
  const remarkGfm = (await dependency("remark-gfm")).default;
  const remarkRehype = (await dependency("remark-rehype")).default;
  const processor = unified().use(remarkParse).use(remarkGfm).use(remarkRehype);
  const window = new JSDOM("<!DOCTYPE html><body></body>").window;
  const document = window.document;
  const TABLE = new Set(["table", "thead", "tbody", "tfoot", "tr"]);
  const element = (node, parent) => {
    if (node.type === "text") {
      if (parent.dataset?.table && node.value.trim() === "") return;
      const text = document.createTextNode(node.value);
      // Line breaks of the HTML between elements have no place in the Markdown.
      if (node.position === undefined && node.value === "\n") text.structural = true;
      parent.appendChild(text);
      return;
    }
    if (node.type !== "element") return;
    const made = document.createElement(node.tagName);
    for (const [name, value] of Object.entries(node.properties ?? {})) {
      if (name === "ariaHidden") made.setAttribute("aria-hidden", String(value));
    }
    if (TABLE.has(node.tagName)) made.dataset.table = "true";
    for (const child of node.children ?? []) element(child, made);
    parent.appendChild(made);
  };
  const BLOCKS = new Set("blockquote div h1 h2 h3 h4 h5 h6 hr li ol p pre table td th tr ul".split(" "));

  // The texts a screen shows: the words between two blocks' edges.
  const leaves = (root) => {
    const found = [];
    let open = null;
    const visit = (node) => {
      if (node.nodeType === 3) {
        // The line break of a hard break is shown; the ones between elements are not.
        const structural = node.data === "\n" && !(node.previousSibling?.nodeName === "BR") &&
          (node.previousSibling === null || BLOCKS.has(node.previousSibling.nodeName.toLowerCase()) ||
            (node.nextSibling && BLOCKS.has(node.nextSibling.nodeName.toLowerCase())));
        const marker = node.data === " " && node.previousSibling?.nodeName === "INPUT";
        if (structural || marker || node.data === "") return;
        if (!open) found.push((open = []));
        open.push(node);
        return;
      }
      const block = BLOCKS.has(node.nodeName.toLowerCase());
      if (block) open = null;
      for (const child of node.childNodes) visit(child);
      if (block) open = null;
    };
    visit(root);
    return found.map((nodes) => ({ nodes, text: nodes.map((node) => node.data).join("") }));
  };
  // The node and offset in it of offset `at` of a text.
  const point = (leaf, at) => {
    let left = at;
    for (const node of leaf.nodes) {
      if (left <= node.length) return [node, left];
      left -= node.length;
    }
    throw new Error("past the text");
  };

  // Where the app's screen has a text: its block's number, that of each list item around it, and
  // in a table those of its row and cell.
  const place = (leaf, root) => {
    let node = leaf.nodes[0];
    const items = [];
    const cell = [];
    while (node.parentNode !== root) {
      if (node.nodeName === "TD" || node.nodeName === "TH") {
        const row = node.parentNode;
        cell.push([...row.closest("table").querySelectorAll("tr")].indexOf(row), [...row.children].indexOf(node));
      }
      if (node.nodeName === "LI") {
        items.unshift([...node.parentNode.children].filter((one) => one.nodeName === "LI").indexOf(node));
      }
      node = node.parentNode;
    }
    return [[...root.children].indexOf(node), ...items, ...cell];
  };

  const answers = [];
  for (const markdown of MARKDOWN) {
    const tree = await processor.run(processor.parse(markdown));
    const viewport = document.createElement("div");
    const root = document.createElement("div");
    root.dataset.assistantCitationSource = "m";
    for (const child of tree.children) element(child, root);
    viewport.appendChild(root);
    document.body.replaceChildren(viewport);
    const texts = leaves(root);
    const selections = [];
    const select = (first, from, last, to) => {
      const start = texts[first];
      const end = texts[last];
      if (!start || !end) return;
      from = boundary(start.text, Math.min(from, start.text.length));
      to = boundary(end.text, to < 0 ? end.text.length : Math.min(to, end.text.length));
      if (first === last && to <= from) return;
      const range = document.createRange();
      range.setStart(...point(start, from));
      range.setEnd(...point(end, to));
      const captured = captureAssistantTextSelection(viewport, {
        isCollapsed: range.collapsed,
        rangeCount: 1,
        getRangeAt: () => range,
      });
      if (!captured) return;
      const parts = [];
      for (let index = first; index <= last; index++) {
        const leaf = texts[index];
        const { text } = leaf;
        const a = index === first ? from : 0;
        const b = index === last ? to : text.length;
        if (b > a) {
          parts.push({ text: text.slice(a, b), from: bytes(text, a), len: bytes(text, text.length), place: place(leaf, root) });
        }
      }
      selections.push({ parts, selector: captured.selector });
    };
    texts.forEach((leaf, index) => {
      select(index, 0, index, -1);
      select(index, 2, index, 9);
      select(index, 4, index + 1, 5);
      select(index, 0, index + 2, -1);
    });
    select(0, 1, texts.length - 1, -1);
    answers.push({ markdown, read: readAssistantText(root).text, selections });
  }

  const contexts = CONTEXTS.map((text) => ({
    text,
    found: references.collectComposerContextReferences(text).map((one) => ({
      start: bytes(text, one.start), end: bytes(text, one.end),
      kind: one.kind, id: one.contextId, label: one.label,
    })),
  }));

  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(
    new URL("expected/quotes.json", import.meta.url),
    `${JSON.stringify({ selectors, links, messages, fields, inserted, contexts, answers }, null, 1)}\n`,
  );
  console.log(`${selectors.length} selectors, ${links.length} links, ${messages.length} messages, ` +
    `${fields.length} fields, ${contexts.length} texts with context links, ${answers.reduce((sum, one) => sum + one.selections.length, 0)} selections`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
