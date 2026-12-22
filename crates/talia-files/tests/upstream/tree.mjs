// Makes the files of a trees/*.json under a folder. tests/it/tree.rs does the
// same for the tests.
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, readFileSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

export const readTree = (name) =>
  JSON.parse(readFileSync(new URL(`trees/${name}.json`, import.meta.url), "utf8"));

/** Gives back the permissions a tree took away, so that it can be removed. */
export function unlockTree(root, entries) {
  for (const entry of entries) {
    if (entry.mode !== undefined) chmodSync(join(root, entry.path), 0o755);
  }
}

export function makeTree(root, entries) {
  for (const entry of entries) {
    const path = join(root, entry.path);
    if (entry.dir) {
      mkdirSync(path, { recursive: true });
      if (entry.mode !== undefined) chmodSync(path, entry.mode);
      continue;
    }
    mkdirSync(dirname(path), { recursive: true });
    if (entry.link !== undefined) {
      symlinkSync(entry.link, path);
      continue;
    }
    if (entry.fifo) {
      execFileSync("mkfifo", [path]);
      continue;
    }
    const contents =
      entry.base64 !== undefined
        ? Buffer.from(entry.base64, "base64")
        : (entry.text ?? "") + (entry.repeat ?? "").repeat(entry.times ?? 0) + (entry.suffix ?? "");
    writeFileSync(path, contents);
    if (entry.mtime !== undefined) utimesSync(path, entry.mtime, entry.mtime);
    if (entry.mode !== undefined) chmodSync(path, entry.mode);
  }
}
