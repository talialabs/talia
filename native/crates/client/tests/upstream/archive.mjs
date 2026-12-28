// Writes expected/archive.json: made-up entries and the rows upstream's own `listArchiveFolderRows`
// makes of them. Needs `. scripts/upstream-env.sh`, then `node archive.mjs`.
import { writeFileSync } from "node:fs";
import { registerHooks } from "node:module";

// Upstream's web sources leave the ending off their imports.
registerHooks({
  resolve(specifier, context, next) {
    try {
      return next(specifier, context);
    } catch (error) {
      if (!specifier.startsWith(".")) throw error;
      return next(`${specifier}.ts`, context);
    }
  },
});

const { listArchiveFolderRows } = await import(
  `${process.env.TALIA_UPSTREAM}/apps/web/src/components/files/binaryPreviewProtocol.ts`
);

const file = (path, size = 1) => ({ path, size, modified: "2026-03-04", directory: false });
const folder = (path) => ({ path, size: 0, modified: "2026-01-02", directory: true });
const entries = [
  file("notes/10.txt", 3),
  file("notes/2.txt", 4),
  folder("notes"),
  file("notes/deep/tide.log", 5),
  file("./lamp.md", 6),
  file("/lamp.md", 7),
  file("Zebra.txt"),
  file("apple.txt"),
  folder("empty"),
  folder("."),
  file("wick"),
];
const rows = (at) =>
  listArchiveFolderRows(entries, at).map((row) => ({
    path: row.path,
    directory: row.directory,
    size: row.size,
    modified: row.modified,
  }));
const folders = ["", "notes/", "notes/deep/", "empty/"];
writeFileSync(
  new URL("./expected/archive.json", import.meta.url),
  `${JSON.stringify({ entries, folders: folders.map((at) => ({ at, rows: rows(at) })) }, null, 1)}\n`,
);
