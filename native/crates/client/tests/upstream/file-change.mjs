// Writes expected/file-change.json: what the redesigned web app's open file change names
// (`fileChangeInspectorPaths` and `labelNamesFile` of its `V2ItemInspector.logic.ts`, its own code),
// for made-up changes. Needs `. scripts/upstream-env.sh`, then `node file-change.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
  });

const logic = read("apps/web/src/components/chat/V2ItemInspector.logic.ts");
const part = logic.slice(
  logic.indexOf("function editPath"),
  logic.indexOf("export function inspectorRepeatsLabel"),
);

const change = (path, operation, more = {}) => ({ path, operation, ...more });
const CHANGES = [
  [undefined, "/w/src/lamp.rs", undefined],
  ["/w/", "src/lamp.rs", []],
  ["/w", "/elsewhere/lamp.rs", [change("/elsewhere/lamp.rs", "update")]],
  ["/w", "~/lamp.rs", [change("~/lamp.rs", "modify")]],
  ["/w", "lamp.rs", [change("lamp.rs", "add")]],
  ["/w", "lamp.rs", [change("lamp.rs", "update", { oldPath: "old/lamp.rs" })]],
  ["/w", "lamp.png", [change("lamp.png", "update", { fileType: "binary", mimeType: "image/png" })]],
  ["/w", "lamp.png", [change("lamp.png", "update", { mimeType: "image/png" })]],
  ["/w", "a.rs", [change("a.rs", "update"), change("b.rs", "delete")]],
  ["C:\\w\\", "src/lamp.rs", undefined],
  ["C:\\w", "D:/lamp.rs", undefined],
  ["\\\\host\\w", "src/lamp.rs", undefined],
  ["/w", "src\\lamp.rs", undefined],
];
const LABELS = [
  ["Edited w/src/lamp.rs", "/w/src/lamp.rs"],
  ["Edited lamp.rs", "/w/src/lamp.rs"],
  ["Edited src/lamp.rs today", "/w/src/lamp.rs"],
  ["Edited oldlamp.rs", "/w/src/lamp.rs"],
  ["Edited", "/w/src/lamp.rs"],
  ["  /w/src/lamp.rs ", "/w/src/lamp.rs"],
  ["Edited src\\lamp.rs", "C:\\w\\src\\lamp.rs"],
  ["Edited lamp.rs", ""],
];

const dir = mkdtempSync(join(tmpdir(), "file-change-"));
try {
  writeFileSync(join(dir, "path.ts"), read("packages/shared/src/path.ts"));
  writeFileSync(
    join(dir, "logic.ts"),
    `import { resolveWorkspaceFilePath } from "./path.ts";\n${part}`,
  );
  const web = await import(join(dir, "logic.ts"));
  const expected = {
    changes: CHANGES.map(([root, fileName, changes]) => {
      const shown = web.fileChangeInspectorPaths({ fileName, changes }, root);
      return {
        root: root ?? null,
        fileName,
        changes: changes ?? [],
        filePath: shown.filePath,
        lines: shown.lines.map((line) => line.text),
      };
    }),
    labels: LABELS.map(([label, path]) => ({
      label,
      path,
      names: web.labelNamesFile(label, path),
    })),
  };
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(
    new URL("expected/file-change.json", import.meta.url),
    `${JSON.stringify(expected, null, 1)}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}
