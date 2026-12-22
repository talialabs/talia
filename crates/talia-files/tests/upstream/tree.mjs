// Makes the files of a trees/*.json under a folder. tests/it/tree.rs does the
// same for the tests.
import { execFileSync } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  symlinkSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";

export const readTree = (name) =>
  JSON.parse(readFileSync(new URL(`trees/${name}.json`, import.meta.url), "utf8"));

/** Gives back the permissions a tree took away, so that it can be removed. */
export function unlockTree(root, entries) {
  for (const entry of entries) {
    if (entry.mode !== undefined) chmodSync(join(root, entry.path), 0o755);
  }
}

/** git over the folders, with nothing of the machine's in what it writes. */
function git(root, cwd, args) {
  execFileSync("git", ["-C", cwd, ...args], {
    stdio: ["ignore", "ignore", "ignore"],
    env: {
      PATH: process.env.PATH,
      HOME: join(root, "home"),
      GIT_CONFIG_NOSYSTEM: "1",
      GIT_CONFIG_GLOBAL: "/dev/null",
      GIT_AUTHOR_NAME: "tester",
      GIT_AUTHOR_EMAIL: "tester@example.com",
      GIT_AUTHOR_DATE: "1600000000 +0000",
      GIT_COMMITTER_NAME: "tester",
      GIT_COMMITTER_EMAIL: "tester@example.com",
      GIT_COMMITTER_DATE: "1600000000 +0000",
    },
  });
}

/** Sets the time of every file below, outside `.git` and not through links. */
function touch(folder, time) {
  for (const child of readdirSync(folder, { withFileTypes: true })) {
    const path = join(folder, child.name);
    if (child.isDirectory() && child.name !== ".git") touch(path, time);
    else if (child.isFile()) utimesSync(path, time, time);
  }
}

export function makeTree(root, entries) {
  for (const entry of entries) {
    const path = join(root, entry.path);
    if (entry.touch !== undefined) {
      touch(path, entry.touch);
      continue;
    }
    if (entry.git !== undefined) {
      git(root, path, entry.git);
      continue;
    }
    if (entry.many !== undefined) {
      mkdirSync(dirname(path), { recursive: true });
      for (let index = 0; index < entry.many; index++) {
        const name = `${path}${String(index).padStart(4, "0")}${entry.ext}`;
        writeFileSync(name, "");
        if (entry.mtime !== undefined) utimesSync(name, entry.mtime, entry.mtime);
      }
      continue;
    }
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
