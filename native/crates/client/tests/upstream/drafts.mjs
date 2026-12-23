// Writes expected/drafts.json: the words a row of an unsent draft says of what is written in it, run
// from the web app's own code (`SidebarDraftRow` in sidebar/SidebarDraftBlock.tsx and the shared
// text functions it calls). Needs `. scripts/upstream-env.sh`, then `node drafts.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });

const link = (label, id = "a_1", kind = "file", image = "") => `${image}[${label}](t3-context://v1/${kind}/${id})`;
const cite = "[two readings](t3-citation://v1?environment=env-1&thread=thread-1&message=msg_01&text=two+readings&comment=Why+two%3F)";
const PROMPTS = [
  "",
  "   \n\t ",
  "Please check the signal timing",
  "  first line  \nsecond line",
  "\n\n  after blank lines\nmore",
  "nur\u00a0ein\u3000Leer\ufeffzeichen\u3000",
  "see [app.ts](src/app.ts) now",
  "see [app.ts](src/app.ts)",
  "**[app.ts](src/app.ts)** and ([b.rs](./b.rs)). Thanks",
  "«[a.md](a.md)» „[a.md](a.md)“ ‹[a.md](a.md)›",
  "（[a.md](a.md)）。谢谢",
  "see[a.md](a.md) not a link",
  "see [a.md](a.md)x not a link",
  "see [other](src/app.ts) keeps its words",
  "[site.com](https://site.com) and [c](C:/x/c) and [d](mailto:d) and [e](//host/e)",
  "[my file.ts](dir/my%20file.ts) [bad%.ts](dir/bad%.ts) [50%25.ts](50%2525.ts)",
  "[a\\[1\\].ts](x/a%5B1%5D.ts) [b&#91;2&#93;.ts](b%5B2%5D.ts) [R&D.md](R&D.md)",
  "[](dir/) [ ](x) [x.ts](x\\y\\x.ts)",
  "open [ [a.ts](a.ts) and [[b.ts](b.ts)]",
  "@src/app.ts stays as it is, and $skill too",
  "\u3002[a.md](\u3002[a.md](\u3002[a.md](a.md) end",
  `${"[x](".repeat(3)}y) [x](x)`,
  `[${"n".repeat(512)}](${"n".repeat(512)}) [${"m".repeat(513)}](${"m".repeat(513)})`,
  `[${"😀".repeat(300)}](${"😀".repeat(300)}) end`,
  `look at ${link("app.ts L3-9")} please`,
  `${link("shot.png", "x-1", "image", "!")}`,
  `${link("  spaced   label ")} and ${link("", "f")}`,
  `\`\`\`\n${link("in code")}\n\`\`\``,
  `${cite} is what I mean`,
  `[a.ts](a.ts)\n[b.ts](b.ts)`,
  `😀 [é.ts](%C3%A9.ts) ${link("😀 pic", "p", "image")}`,
];

const dir = mkdtempSync(join(tmpdir(), "drafts-"));
try {
  const tar = join(dir, "source.tar");
  git("archive", "-o", tar, WEB, "packages/shared/src", "packages/contracts/src");
  execFileSync("tar", ["-xf", tar, "-C", dir]);
  for (const name of ["shared", "contracts"]) {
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

  const shared = (name) => import(join(dir, `packages/shared/src/${name}.ts`));
  const { composerFileLinksToPlainText } = await shared("composerInlineTokens");
  const { replaceComposerContextReferences } = await shared("composerContextReferences");
  const { assistantCitationsToPlainText } = await shared("assistantCitations");

  const block = git("show", `${WEB}:apps/web/src/components/sidebar/SidebarDraftBlock.tsx`).toString("utf8");
  const found = block.match(/^  const promptPreview =[\s\S]*?(?=^  const accessibility)/m);
  if (!found) throw new Error("the draft row no longer makes its words here");
  const preview = new Function(
    "composer", "props", "terminalLabels", "assistantCitationsToPlainText",
    "composerFileLinksToPlainText", "replaceComposerContextReferences", "gt", "plural", "part",
    `${found[0]}\nreturn preview;`,
  );
  const gt = (_, ...values) => values.join("");
  const plural = ({ count }, forms) => (count === 1 ? forms.one : forms.other);
  const part = (strings, ...values) =>
    strings.reduce((all, one, at) => all + one + (at < values.length ? values[at].count : ""), "");
  const run = (prompt, attachments, fallbackLabel) =>
    preview(
      {
        prompt,
        images: Array.from({ length: attachments }),
        persistedAttachments: [],
        files: [],
        terminalContexts: [],
        previewAnnotations: [],
        reviewComments: [],
      },
      { fallbackLabel },
      new Map(),
      assistantCitationsToPlainText,
      composerFileLinksToPlainText,
      replaceComposerContextReferences,
      gt,
      plural,
      part,
    );

  const cases = [];
  for (const prompt of PROMPTS) cases.push({ words: prompt, attachments: 0, terminal: null });
  for (const attachments of [0, 1, 2, 11])
    for (const terminal of [null, "zsh"])
      for (const words of ["", "  \n ", "words"]) cases.push({ words, attachments, terminal });
  writeFileSync(
    join(dirname(new URL(import.meta.url).pathname), "expected/drafts.json"),
    `${JSON.stringify(cases.map((one) => ({ ...one, preview: run(one.words, one.attachments, one.terminal) })), null, 1)}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}
