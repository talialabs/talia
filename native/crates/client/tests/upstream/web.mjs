// The redesigned web app's own code, for the scripts here: its `packages` as they are at its commit,
// with the dependencies of the checkout. Needs `. scripts/upstream-env.sh`.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, symlinkSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

export const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;

/** One file of the web app's commit, as text. */
export const source = (path) =>
  execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { encoding: "utf8", maxBuffer: 1 << 26 });

/** Calls `use` with a folder that holds `packages/`, and takes the folder away after. */
export async function withPackages(use) {
  const dir = mkdtempSync(join(tmpdir(), "web-"));
  try {
    execFileSync("tar", ["-x", "-C", dir], {
      input: execFileSync("git", ["-C", upstream, "archive", WEB, "packages"], { maxBuffer: 1 << 29 }),
    });
    mkdirSync(join(dir, "node_modules/@t3tools"), { recursive: true });
    for (const name of readdirSync(join(dir, "packages"))) {
      symlinkSync(join(dir, "packages", name), join(dir, "node_modules/@t3tools", name));
      const installed = join(upstream, "packages", name, "node_modules");
      if (!existsSync(installed)) continue;
      mkdirSync(join(dir, "packages", name, "node_modules"));
      for (const dependency of readdirSync(installed)) {
        if (dependency === "@t3tools") continue;
        symlinkSync(join(installed, dependency), join(dir, "packages", name, "node_modules", dependency));
      }
    }
    await use(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
