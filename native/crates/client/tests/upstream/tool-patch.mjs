// Writes expected/tool-patch.json: the patch the redesigned web app's Diff tab shows for one file
// change of an agent (`toolCallDiff` of `lib/toolCallDiff.ts`, its own code), for made-up changes.
// Needs `. scripts/upstream-env.sh`, then `node tool-patch.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const read = (path) =>
  execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { encoding: "utf8" });
const found = (name) =>
  pathToFileURL(createRequire(join(upstream, "apps/web/package.json")).resolve(name)).href;

const CUT = "\n… output truncated for transport";
const HUNK = "@@ -1 +1 @@\n-lamp off\n+lamp on\n";
const headed = (path) => `--- ${path}\n+++ ${path}\n${HUNK}`;
const change = (path, operation, more = {}) => ({ path, operation, ...more });
const two =
  `diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n${HUNK}` +
  `diff --git a/b.txt b/b.txt\n--- a/b.txt\n+++ b/b.txt\n${HUNK}`;

const ITEMS = [
  // As Claude records them: a whole patch, its paths absolute.
  { fileName: "/w/lamp.txt", operation: "edit", diffStr: headed("/w/lamp.txt") },
  {
    fileName: "/w/new.txt",
    operation: "create",
    diffStr: "diff --git a//w/new.txt b//w/new.txt\nnew file mode 100644\n--- /dev/null\n+++ /w/new.txt\n@@ -0,0 +1 @@\n+a line\n",
  },
  // As Codex records them: the content of an added or deleted file, or bare hunks.
  { fileName: "new.txt", diffStr: "one\ntwo\n", changes: [change("new.txt", "add")] },
  { fileName: "old.txt", diffStr: "one\ntwo", changes: [change("old.txt", "delete")] },
  { fileName: "lamp.txt", diffStr: HUNK, changes: [change("lamp.txt", "update")] },
  {
    fileName: "new name.txt",
    diffStr: `\n${HUNK}`,
    changes: [change("new name.txt", "move", { oldPath: "old \"name\".txt" })],
  },
  { fileName: "lamp.txt", diffStr: HUNK },
  // Several files in one.
  { fileName: "a.txt", diffStr: two, changes: [change("a.txt", "update"), change("b.txt", "update")] },
  // Cut for transport, inside the second file's header and inside its lines.
  {
    fileName: "a.txt",
    diffStr: `${two.slice(0, two.indexOf("diff --git a/b.txt") + 30)}${CUT}`,
    changes: [change("a.txt", "update"), change("b.txt", "update")],
  },
  { fileName: "lamp.txt", diffStr: `${headed("lamp.txt")}${CUT}` },
  // An added file that is itself headed like a patch is still the file.
  { fileName: "notes.md", diffStr: "--- \ntitle\n", changes: [change("notes.md", "add")] },
  // Nothing to show.
  { fileName: "lamp.txt", diffStr: "" },
  { fileName: "lamp.txt" },
];

const dir = mkdtempSync(join(tmpdir(), "tool-patch-"));
try {
  const put = (name, text) => writeFileSync(join(dir, name), text);
  put(
    "logic.ts",
    read("apps/web/src/lib/toolCallDiff.ts")
      .replaceAll('from "diff"', `from "${found("diff")}"`)
      .replaceAll('"gt-react"', '"./gt.ts"')
      .replaceAll('"./diffRendering"', '"./rendering.ts"')
      .replaceAll(/^import (type )?[^;]*"(@t3tools\/contracts|\.\.\/i18n\/messages)";\n/gm, ""),
  );
  put("gt.ts", "export const msg = (text) => text;\nexport const mSource = (text) => text;\n");
  put(
    "rendering.ts",
    `import { parsePatchFiles } from "${pathToFileURL(join(upstream, "apps/web/node_modules/@pierre/diffs/dist/utils/parsePatchFiles.js")).href}";
export const getRenderablePatch = (patch) => ({ kind: "files", files: parsePatchFiles(patch).flatMap((part) => part.files) });
export const resolveFileDiffPath = (file) => (file.name ?? file.prevName ?? "").replace(/^[ab]\\//, "");
`,
  );
  const web = await import(join(dir, "logic.ts"));
  const cases = ITEMS.map((item) => {
    const item_ = { type: "file_change", status: "completed", ...item };
    const shown = web.toolCallDiff(item_);
    return { item: item_, patch: shown.patch ?? "", truncated: shown.truncated };
  });
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/tool-patch.json", import.meta.url), `${JSON.stringify(cases, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
