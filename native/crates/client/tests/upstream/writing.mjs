// Writes expected/writing.json: what the redesigned web app's own code makes of what is written in
// the message field: the Markdown it sends for a text, what Return does in a list, a quote and a
// code block, the languages of the code block picker, and which pasted text becomes a file.
//
// The editor is the web app's (its extensions of TipTap, without chips and views) and is never put
// on a page. The order in which a Return is tried is that of ComposerPromptEditorTiptap.tsx, which
// is written out here in `lineBreak`.
// Needs `. scripts/upstream-env.sh`, then `node writing.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });
// What is sent for each of these, as typed or pasted.
const WRITTEN = [
  "", "one", "one\ntwo", "one\n\ntwo", "one\n\n\ntwo", "one\n", "  two spaces\n\ttab",
  "- a\n- b", "- a\n- b\nafter", "- a\n- b\n\nafter", "- a\n\n\nafter", "- a\n\n\n\nafter", "- a\n", "- a\n\n",
  "* a\n+ b\n- c", "-  wide\n-\n- ", "- a\n  - b\n    - c\n- d", "  - in\n- out", "- a\n\t- tab",
  "1. a\n2. b\nafter", "5) e\n6) f", "before\n2. two", "before\n\n2. two", "before\n1. one", "before\n\n1. one",
  "before\n\n\n3. three", "- [ ] open\n- [x] done\ntail", "- [X]no\n- [ ] ", "1. [ ] box", "- a\n1. b\n- c",
  "- a\n> q", "> q\nafter", "> q\n\nafter", "> q\n\n\nafter", "> a\n> b\n>c\n> \ntail", "> q\n- l\ntail",
  "> q\n```\nx\n```", "- a\n```\nx\n```\ntail", "- a\n\n```\nx\n```", "- a\n# head", "- a\n\n# head",
  "# head\n- a\ntail", "## two  spaces\ntext", "#no heading", "text\n---", "text\n***", "text\n\n---",
  "---", "---\ntail", "---\n", "- a\n---", "text\n- - -",
  "```\ncode\n```", "```js\nconst a = 1;\n```\nafter", "```\n\n```", "```ts\n```", "```ts\n\n\n```",
  "```\nopen", "```js", "```\n", "text\n```\n- not a list\n\n> not a quote\n```\ntext",
  "~~~\n```\n~~~", "````\n```\n````", "```\n ```\n```", "```\n~~~\n```", "``` js extra\nx\n```  ",
  "a ``` b", " ```\nx\n```", "- ```\n- x", "> ```\n> x\n> ```", "```\nx\n``` not closing\ny\n```",
  "**bold** and *italic* and ~~gone~~ and `code`", "__init__ _x_", "a * b * c", "***both***",
  "*a **b** c*", "**a *b* c**", "**open", "`a``b`", "[link](http://x.y) <tag> &amp; \\*", "2 * 3 * 4",
  "- **x**\n- `y`", "$$\n- not\n$$\ntail", "$$\nx^2\n$$\nafter", "x $a - b$ y\n- z",
  "線性代數\n- 考試 😀\n後",
  "1. a\n1. b", "3. a\n1. b\ntail", "1. a\n5. b", "1. a\n\n2. b", "- a\n\n- b", "* [ ] x\n+ [x] y",
  "| a | b |\n|-|-|\n| 1 | 2 |", "1.  a\n10. b",
];

// A line break with the caret at `|`: Shift+Return, or Return where Return does not send.
const BREAKS = [
  "|", "a|", "a|b", "|a", "a\n|", "a\n\nb|",
  "- a|", "- ab|cd", "- |abc", "- a\n- |", "- |", "* a|", "+ a|", "-  a|", "- a|\n- b", "- a\n  - b|",
  "- a\n  - |", "- a\n  - b\n  - |\n- c", "intro\n\n- a|\n\ntail",
  "1. a|", "1) a|", "09. a|", "1. a|\n2. b\n3. c", "1. a\n2. |\n3. c", "3. a|\n3. b", "1. a\n  1. |",
  "1. a\n   - |", "999999999. a|",
  "- [ ] a|", "- [x] a|", "- [ ] ab|cd", "- [ ] |", "- a\n- [ ] |", "- [ ] a\n  - [ ] |", "1. [ ] a|",
  "> a|", "> ab|cd", "> a\n> |", "> a\n> |\n> b", "> |", ">a|", "> - x|",
  "# head|", "text\n---|",
  "  ```|", "- ```|", "> ```|", "```a`b|",
  "```\n|\n```", "```\na|\n```", "```\n  a|\n```", "```\n\ta|b\n```", "```\n    |\n```", "```\na|\n",
  "```\na\n|\n```", "```\na\n\n|\n```", "```\n\n|\n```", "```\na\n  \n|\n```", "```\na\n\n|\nb\n```",
  "```\na\n```|", "~~~\na\n~~~|", "```js\n|\n```", "```js|\n```", "```\n- a|\n```", "```\n> a|\n```",
];

// A Return after a fence that was typed: the line is still a paragraph.
const TYPED = ["```|", "```js|", "~~~py|", "text\n```|", "```|\n\nbelow", "text\n```ts x|\nbelow"];

// Text pasted at `|`.
const PASTED = [
  ["|", "- a\n- b"], ["- |", "- a\n- b"], ["- |", "x\ny"], ["- |", "x"], ["- |", "1. a\n2. b"],
  ["- |", "- a\n- b\n"], ["- |", "x\ny\n"], ["- |", "- a\n  - b\n- c"], ["- a\n- |\n- z", "* b\n* c"],
  ["- |tail", "x\ny"], ["- a\n  - |", "- b\n  - c\n- d"], ["1. |", "a\nb"], ["3. |\n4. z", "a\nb"],
  ["9. |\n10. z", "1. a\n2. b"], ["- [ ] |", "a\nb"], ["- [x] |", "- [ ] a\n- [x] b"], ["- ab|", "x\ny"],
  ["- |", "text\n\nmore"], ["> |", "a\nb"], ["> q|", "- a\n- b"], ["a|", "b\nc"], ["a |", "- b\n- c"],
  ["a|z", "- b\n- c"], ["a\n|", "- b\n- c"], ["|z", "- b\n- c"], ["a |", "> q"], ["a|", "```js\nx\n```"],
  ["```\n|\n```", "- a\n```"], ["```js\nab|\n```", "x\ny"], ["a |z", "b"], ["- a|", "- b\n- c"],
];

// The languages picker: what the info string of a fence says, and what choosing one makes of it.
const INFOS = [
  "", "js", "JS", " ts ", "typescript", "py title=x", " rb  {1,3}", "c++", "C#", "plaintext", "txt",
  "unknown", "sh", "yml", "asm", "s", "sv", "md", "  ",
];
const CHOSEN = ["", "rust", "python"];
const QUERIES = ["", "a", "ts", "js", "c", "c#", "c++", "PY", "sh", "script", "plain", "zzz", " go "];

// Which pasted text becomes a file: [characters of the paste, its bytes a character, what is in
// the field, the selection, files there are].
const PASTES = [
  [32767, "a"], [32768, "a"], [10923, "中"], [10922, "中"], [8192, "😀"], [1, "a"], [0, "a"],
];
const FIELDS = [[0, 0, 0], [100000, 100000, 100000], [119999, 119999, 119999], [119999, 0, 119999], [90000, 0, 0]];
const NAMES = [[], ["pasted-text.txt"], ["Pasted-Text.TXT", "pasted-text-2.txt"], ["pasted-text-2.txt"], ["a.txt"]];
const TEXTS = ["a\r\nb\rc\n", "\uFEFFa\uFEFF", "\r\r\n\n"];

const dir = mkdtempSync(join(tmpdir(), "writing-"));
try {
  const tar = join(dir, "source.tar");
  git("archive", "-o", tar, WEB, "packages/shared/src", "packages/contracts/src",
    "packages/client-runtime/src", "packages/client-runtime/package.json",
    "apps/web/src/composer-code-languages.ts", "apps/web/src/components/composerInlineTokenPaste.ts",
    "apps/web/src/components/ComposerPromptEditorTiptap.tsx");
  execFileSync("tar", ["-xf", tar, "-C", dir]);
  const exports = JSON.parse(readFileSync(join(dir, "packages/client-runtime/package.json"), "utf8")).exports;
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
      .replace(/"@t3tools\/shared\/([\w./-]+)"/g, (_, name) => `"${to(`packages/shared/src/${name}.ts`)}"`)
      .replace(/"@t3tools\/client-runtime\/([\w./-]+)"/g, (whole, name) => {
        const entry = exports[`./${name}`];
        const at = typeof entry === "string" ? entry : (entry?.default ?? entry?.types);
        return typeof at === "string" ? `"${to(join("packages/client-runtime", at))}"` : whole;
      });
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
  localise("apps/web/src");
  // The language names are marked for translation; here they stay English.
  const named = join(dir, "apps/web/src/composer-code-languages.ts");
  writeFileSync(named, readFileSync(named, "utf8")
    .replace(/^import \{ mSource, msg \} from "gt-react";$/m, "const mSource = (text) => text;\nconst msg = mSource;")
    .replace(/^import type \{ MessageResolver \}.*$/m, ""));

  const editorFile = (name) => import(join(dir, `packages/client-runtime/src/composerEditor/${name}.ts`));
  const rich = await editorFile("richTextDoc");
  const code = await editorFile("codeBlock");
  const paste = await import(join(dir, "packages/client-runtime/src/textPaste.ts"));
  const languages = await import(join(dir, "apps/web/src/composer-code-languages.ts"));
  // `readPastedPlainText`, the one function of its file that is needed here.
  const tokenPaste = readFileSync(join(dir, "apps/web/src/components/composerInlineTokenPaste.ts"), "utf8");
  const reader = tokenPaste.slice(tokenPaste.indexOf("export function readPastedPlainText"));
  writeFileSync(join(dir, "packages/shared/src/pasted.ts"), reader.slice(0, reader.indexOf("\n}\n") + 3));
  const { readPastedPlainText } = await import(join(dir, "packages/shared/src/pasted.ts"));
  const contracts = await import(join(dir, "packages/contracts/src/chatAttachment.ts"));

  // The editor's packages, as the two folders have them, so that there is one copy of it.
  let files = 0;
  const from = async (folder, lines) => {
    const file = join(dir, folder, `from-package-${(files += 1)}.ts`);
    writeFileSync(file, lines);
    return import(file);
  };
  symlinkSync(join(upstream, "apps/web/node_modules"), join(dir, "apps/web/node_modules"));
  writeFileSync(join(dir, "apps/web/package.json"), '{"type":"module"}');
  const { Editor, getSchema, newlineInCode } = await from("packages/client-runtime/src",
    'export { Editor, getSchema } from "@tiptap/core";\nexport { newlineInCode } from "@tiptap/pm/commands";\n');
  const { StarterKit } = await from("apps/web/src", 'export { StarterKit } from "@tiptap/starter-kit";\n');
  const { Slice, Fragment } = await from("packages/client-runtime/src",
    'export { Slice, Fragment } from "@tiptap/pm/model";\n');
  const extensions = [
    StarterKit.configure({
      blockquote: false, bulletList: false, codeBlock: false, heading: false, horizontalRule: false,
      listItem: false, link: false, orderedList: false, underline: false, dropcursor: false,
      gapcursor: false, trailingNode: false, code: false, listKeymap: false, italic: false,
      bold: false, strike: false,
    }),
    rich.ComposerItalicExtension,
    rich.ComposerBoldExtension,
    rich.ComposerStrikeExtension,
    rich.ComposerCodeExtension,
    rich.ComposerCodeBlockExtension,
    ...rich.ComposerBlockExtensions,
    ...rich.ComposerListExtensions,
    rich.ComposerTaskListExtension,
    rich.ComposerTaskItemExtension,
  ];
  const schema = getSchema(extensions);
  const document = (value) => rich.buildDocJson(value, () => null);
  const sent = (value) => rich.serializeEditorDoc(schema.nodeFromJSON(document(value))).value;

  // What Shift+Return, or a Return that does not send, makes of the field.
  const lineBreak = (field, literalText = false) => {
    const at = field.indexOf("|");
    const value = field.slice(0, at) + field.slice(at + 1);
    const content = rich.buildDocJson(value, () => null, { literalText });
    const editor = new Editor({ element: null, extensions, content });
    const map = rich.serializeEditorDoc(editor.state.doc);
    const offset = rich.serializedMarkdownOffset(value, map.value, at);
    editor.commands.setTextSelection(rich.flatToPm(map, rich.markdownToFlat(map, offset)));
    let state = editor.state;
    const dispatch = (tr) => {
      state = state.apply(tr);
    };
    const caret = () => {
      const after = rich.serializeEditorDoc(state.doc);
      const md = rich.flatToMarkdown(after, rich.pmToFlat(after, state.selection.head));
      return `${after.value.slice(0, md)}|${after.value.slice(md)}`;
    };
    const result = (kind) => ({ field, kind, sent: sent(value), after: caret() });
    if (code.selectionInOneCodeBlock(state)) {
      const view = { get state() { return state; }, dispatch };
      if (!(code.exitCodeBlockOnClosingFence(state, dispatch) ||
          code.exitCodeBlockOnTrailingBlankLines(view) ||
          code.indentedNewlineInCodeBlock(state, dispatch))) {
        newlineInCode(state, dispatch);
      }
      return result("code");
    }
    if (code.convertCodeFenceOnEnter(state, dispatch)) return result("fence");
    const active = editor.isActive("listItem") || editor.isActive("taskItem");
    let done = active && rich.splitOrLiftListItem(editor, () => true);
    const inQuote = () => {
      const { $from } = editor.state.selection;
      for (let depth = $from.depth; depth > 0; depth -= 1) {
        if ($from.node(depth).type.name === "blockquote") return true;
      }
      return false;
    };
    if (!done && inQuote() && editor.state.selection.$from.parent.content.size === 0) {
      done = editor.commands.lift("blockquote");
    }
    if (!done) editor.commands.splitBlock({ keepMarks: true });
    state = editor.state;
    return result("line");
  };

  // `insertClipboardText` of the component, for a paste without chips.
  const component = readFileSync(join(dir, "apps/web/src/components/ComposerPromptEditorTiptap.tsx"), "utf8");
  const body = (name) => {
    const rest = component.slice(component.indexOf(`\nfunction ${name}(`));
    return rest.slice(0, rest.indexOf("\n}\n") + 3);
  };
  writeFileSync(join(dir, "packages/client-runtime/src/listPaste.ts"),
    `export ${body("listToPaste").trimStart()}${body("indentListItems")}`);
  const { listToPaste } = await import(join(dir, "packages/client-runtime/src/listPaste.ts"));
  const pasteInto = ([field, pasted]) => {
    const at = field.indexOf("|");
    const value = field.slice(0, at) + field.slice(at + 1);
    const editor = new Editor({ element: null, extensions, content: document(value) });
    const map = rich.serializeEditorDoc(editor.state.doc);
    const offset = rich.serializedMarkdownOffset(value, map.value, at);
    editor.commands.setTextSelection(rich.flatToPm(map, rich.markdownToFlat(map, offset)));
    const text = readPastedPlainText({ getData: () => pasted });
    const { $from } = editor.state.selection;
    if (code.selectionInOneCodeBlock(editor.state)) {
      editor.view.dispatch(editor.state.tr.insertText(text));
    } else {
      const names = [];
      for (let depth = $from.depth; depth > 0; depth -= 1) names.push($from.node(depth).type.name);
      const nested = names.some((name) => ["listItem", "taskItem", "blockquote"].includes(name));
      const list = $from.parentOffset === 0 && $from.depth >= 3 &&
        ["listItem", "taskItem"].includes($from.node(-1).type.name)
        ? listToPaste(rich.buildTiptapContent(text, () => null), $from.node(-2), $from.node(-1))
        : undefined;
      const blocks = rich.buildTiptapContent(text, () => null, { blocks: !nested });
      const content = blocks.length === 1 && blocks[0].type === "paragraph" ? (blocks[0].content ?? []) : blocks;
      editor.chain().command(({ tr, commands }) => {
        if (list) {
          const $at = tr.selection.$from;
          const listPos = $at.before(-2);
          const node = tr.doc.type.schema.nodeFromJSON(list);
          tr.replaceSelection(Slice.maxOpen(Fragment.from(node)));
          if (node.type.name === "orderedList") {
            rich.renumberFollowingItems(tr, listPos, $at.index(-2), String($at.node(-1).attrs.marker));
          }
          return true;
        }
        const nodes = content.every((json) => json.type !== "text")
          ? content.map((json) => tr.doc.type.schema.nodeFromJSON(json)) : [];
        if (nodes.length < 2 || !nodes.every((node) => node.isBlock)) return commands.insertContent(content);
        const open = (node) => (node.type.name === "paragraph" ? 1 : 0);
        tr.replaceSelection(new Slice(Fragment.from(nodes), open(nodes[0]), open(nodes.at(-1))));
        return true;
      }).run();
    }
    return { field, pasted, sent: rich.serializeEditorDoc(editor.state.doc).value };
  };
  const pasted = PASTED.map(pasteInto);

  const written = WRITTEN.map((text) => ({ text, sent: sent(text) }));
  const breaks = BREAKS.map((field) => lineBreak(field));
  const typed = TYPED.map((field) => lineBreak(field, true));
  const infos = INFOS.map((info) => ({
    info,
    language: languages.languageOfInfoString(info),
    label: languages.codeLanguageLabel(languages.languageOfInfoString(info)),
    with: CHOSEN.map((language) => languages.withInfoStringLanguage(info, language)),
  }));
  const list = languages.CODE_BLOCK_LANGUAGES.map(({ id, label }) => [id, label]);
  const searches = QUERIES.map((query) => ({
    query,
    ids: languages.filterCodeLanguages(languages.CODE_BLOCK_LANGUAGES, query).map(({ id }) => id),
  }));
  const pastes = [];
  for (const [characters, character] of PASTES) {
    const text = character.repeat(characters);
    for (const [length, start, end] of FIELDS) {
      const exceeds = paste.wouldTextPasteExceedLimit({
        valueLength: length,
        selection: { start, end },
        textLength: text.length,
        maxLength: contracts.PROVIDER_SEND_TURN_MAX_INPUT_CHARS,
      });
      pastes.push({
        characters, character, length, start, end, exceeds,
        disposition: paste.pastedTextDisposition({
          text, canAttach: true, wouldExceedInputLimit: exceeds, bypass: false,
        }),
      });
    }
  }
  const names = NAMES.map((taken) => ({ taken, name: paste.nextPastedTextFileName(taken) }));
  const texts = TEXTS.map((text) => ({
    text,
    read: readPastedPlainText({ getData: () => text }),
  }));

  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(
    new URL("expected/writing.json", import.meta.url),
    `${JSON.stringify({ written, breaks, typed, pasted, infos, languages: list, searches, pastes, names, texts }, null, 1)}\n`,
  );
  console.log(`${written.length} texts, ${breaks.length + typed.length} line breaks, ${infos.length} info strings, ` +
    `${pastes.length} sizes, ${pasted.length} pastes into a field`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
