// Writes expected/file_markdown.json: what the redesigned web app's Markdown preview of a file
// makes of front matter (maskMarkdownFrontmatter), and of the links and pictures of a file in a
// folder (fileMarkdownBaseDir, resolveMarkdownFileLinkTarget, classifyMarkdownImageSource).
// Needs `. scripts/upstream-env.sh`, then `node file_markdown.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const SHARED = ["markdownFrontmatter.ts", "markdownLinks.ts", "fileLinks.ts", "markdownTaskEdits.ts"];

const show = (path) =>
  execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { encoding: "utf8", maxBuffer: 1 << 24 });
// The shared functions are imported from the checkout, which has to hold the same text.
execFileSync("git", ["-C", upstream, "diff", "--quiet", WEB, "--", ...SHARED.map((name) => `packages/shared/src/${name}`)]);
const shared = (name) => import(join(upstream, "packages/shared/src", name));
const { maskMarkdownFrontmatter } = await shared("markdownFrontmatter.ts");
const { resolveMarkdownFileLinkTarget, classifyMarkdownImageSource } = await shared("markdownLinks.ts");
const { resolvePathLinkTarget } = await shared("fileLinks.ts");
const { setMarkdownTaskChecked } = await shared("markdownTaskEdits.ts");
const { isWindowsAbsolutePath } = await shared("path.ts");

const preview = show("apps/web/src/components/files/FileMarkdownPreview.tsx");
const found = preview.match(/export function fileMarkdownBaseDir[\s\S]*?\n}\n/)[0];
const baseDir = new Function(
  "resolvePathLinkTarget",
  "isWindowsAbsolutePath",
  `${stripTypeScriptTypes(found.replace("export ", ""))}; return fileMarkdownBaseDir;`,
)(resolvePathLinkTarget, isWindowsAbsolutePath);

const TEXTS = [
  "---\ntitle: a\n---\n\nbody\n",
  "---\r\ntitle: a\r\nlist:\r\n  - b\r\n...\r\nbody",
  "---\n---\nbody",
  "--- \t\nx\n--- \nbody",
  "\uFEFF---\nx\n---\n",
  "---\rx\r---\rbody",
  "---\nx\n---",
  "---\nnever closed\n",
  "text\n---\nx\n---\n",
  "----\nx\n---\n",
  "---x\ny\n---\n",
  "---\nx\n----\ny\n---z\nw\n---\nbody",
  "",
  "---",
  "---\n",
];
const CWD = "/work/app";
const FILES = ["lamp.md", "docs/lamp.md", "docs/deep/er/lamp.md"];
const LINKS = [
  "other.md",
  "./other.md",
  "../other.md",
  "../../other.md:4",
  "sub/other.md#L12",
  "art/a%20b.md",
  "/work/app/src/main.rs:3",
  "/tmp/notes.txt",
];
const PICTURES = [
  "a.png",
  "./a.png",
  "../art/a.png",
  "art/a%20b.png",
  "a.png?raw=1#x",
  "<art/a b.png>",
  "/work/app/a.png",
  "/tmp/a.png",
  "https://example.test/a.png",
  "//example.test/a.png",
  "data:image/png;base64,AA==",
  "#a",
  "?a",
  "",
  "~/a.png",
  "mailto:a@example.test",
];

const links = [];
const pictures = [];
for (const file of FILES) {
  const base = baseDir(CWD, file);
  for (const href of LINKS) {
    links.push({ file, href, target: resolveMarkdownFileLinkTarget(href, CWD, base) });
  }
  for (const src of PICTURES) {
    const source = classifyMarkdownImageSource(src, base);
    pictures.push({ file, src, path: source._tag === "WorkspaceFile" ? source.path : null });
  }
}
const TASKS = ["- [ ] a\n- [x] b\n", "- [X] é [ ]\r\n  1. [ ] nested", "> - [ ] quoted", "- [] no", "é- [ ]"];
const tasks = [];
for (const text of TASKS) {
  for (let at = 0; at <= text.length; at++) {
    for (const checked of [true, false]) {
      const ticked = setMarkdownTaskChecked(text, at, checked);
      if (ticked !== text || text[at] === "[") tasks.push({ text, at, checked, ticked });
    }
  }
}
const answers = {
  masked: TEXTS.map((text) => ({ text, masked: maskMarkdownFrontmatter(text) })),
  links,
  pictures,
  tasks,
};
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/file_markdown.json", import.meta.url), `${JSON.stringify(answers, null, 1)}\n`);
