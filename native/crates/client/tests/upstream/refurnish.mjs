// The `refurnish` fork of the web app at one commit, for the scripts here that run its code: from its
// git repository (`REFURNISH`), with the packages of a built copy of it (`REFURNISH_BUILT`).
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, symlinkSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";

export const COMMIT = "121103fdb09f1065995f0f7fc9e53e7369c20656";
const REPOSITORY = process.env.REFURNISH ?? join(homedir(), "code/refurnish");
export const BUILT = process.env.REFURNISH_BUILT ?? join(homedir(), "code/t3code-wt/refurnish-build");

const git = (...args) => execFileSync("git", ["-C", REPOSITORY, ...args], { maxBuffer: 1 << 29 });
export const read = (path) => git("show", `${COMMIT}:${path}`).toString("utf8");

/** Puts `path` of the fork into the folder `dir`. */
export const unpack = (dir, path) => execFileSync("tar", ["-x", "-C", dir], { input: git("archive", COMMIT, path) });

/** Calls `use` with a folder that has the fork's `packages`, ready to be imported from. */
export async function withPackages(use) {
  const dir = mkdtempSync(join(tmpdir(), "refurnish-"));
  try {
    unpack(dir, "packages");
    mkdirSync(join(dir, "node_modules/@t3tools"), { recursive: true });
    for (const name of readdirSync(join(dir, "packages"))) {
      symlinkSync(join(dir, "packages", name), join(dir, "node_modules/@t3tools", name));
      const installed = join(BUILT, "packages", name, "node_modules");
      if (!existsSync(installed)) continue;
      mkdirSync(join(dir, "packages", name, "node_modules"));
      for (const dependency of readdirSync(installed)) {
        if (dependency === "@t3tools") continue;
        symlinkSync(join(installed, dependency), join(dir, "packages", name, "node_modules", dependency));
      }
    }
    return await use(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
