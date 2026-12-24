// Every video again: our gallery records its frames, the web app's parts are recorded, and both
// are put side by side.
//
//   node make.mjs --gallery <parts-gallery program> --web <web app checkout> --out <directory>
//     [--look <refurnish checkout>] [--only threads,switch,messages] [--slow 10] [--keep <directory>]
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, rmSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const { values } = parseArgs({
  options: {
    gallery: { type: "string" },
    out: { type: "string" },
    web: { type: "string", default: process.env.PARTS_WEB },
    look: { type: "string", default: join(homedir(), "code", "refurnish") },
    only: { type: "string", default: "threads,switch,messages" },
    slow: { type: "string", default: "10" },
    keep: { type: "string" },
  },
});
if (!values.gallery || !values.web || !values.out)
  throw new Error("--gallery, --web and --out are needed");
const here = fileURLToPath(new URL(".", import.meta.url));
const work = values.keep ?? mkdtempSync(join(tmpdir(), "parts-video-"));
const run = (program, args, env) =>
  execFileSync(program, args, { stdio: "inherit", env: { ...process.env, ...env } });
const node = (script, args) => run(process.execPath, [join(here, script), ...args]);

/** The gallery's raw frames as PNG files. */
function pictures(folder) {
  for (const change of readdirSync(folder, { withFileTypes: true })) {
    if (!change.isDirectory()) continue;
    for (const name of readdirSync(join(folder, change.name))) {
      const found = /^(\d+)-(\d+x\d+)\.rgba$/.exec(name);
      if (!found) continue;
      const path = join(folder, change.name, name);
      run("ffmpeg", ["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", found[2], "-i", path, "-update", "1", join(folder, change.name, `${found[1]}.png`)]);
      rmSync(path);
    }
  }
}

try {
  // The gallery is given a home of its own: nothing of the person's is read or written.
  const home = join(work, "home");
  mkdirSync(home, { recursive: true });
  for (const scene of values.only.split(",")) {
    const ours = join(work, `ours-${scene}`);
    const file = join(here, "scenes", `${scene}.json`);
    run(values.gallery, ["record", file, ours], { HOME: home, XDG_RUNTIME_DIR: "" });
    pictures(ours);
    const web = join(work, `web-${scene}`);
    if (scene === "switch") node("web-switch.mjs", ["--component", values.look, "--packages", values.web, "--out", web]);
    else node(`web-${scene}.mjs`, ["--repo", values.web, "--out", web]);
    node("compose.mjs", ["--scene", scene, "--ours", ours, "--web", web, "--out", values.out, "--slow", values.slow]);
  }
} finally {
  if (!values.keep) rmSync(work, { recursive: true, force: true });
}
