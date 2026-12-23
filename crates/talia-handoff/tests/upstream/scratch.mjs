// Records what upstream's `HandoffScratch.pack` makes of a folder whose files
// have known dates into expected/scratch.tar:
//   . scripts/upstream-env.sh && node crates/talia-handoff/tests/upstream/scratch.mjs
// With `--unpack <tar>`, instead unpacks that archive with upstream's `unpack`
// and prints the date of everything in it.
import { copyFileSync, mkdirSync, mkdtempSync, readdirSync, rmSync, statSync } from "node:fs";
import { utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";

const server = path.join(process.env.TALIA_UPSTREAM, "apps/server");
const load = (file) => import(pathToFileURL(path.join(server, file)).href);
const need = (name) => load(`node_modules/${name}`);
const Effect = await need("effect/dist/Effect.js");
const NodeServices = await need("@effect/platform-node/dist/NodeServices.js");
const scratch = await load("src/peer/handoff/HandoffScratch.ts");
const run = (effect) => Effect.runPromise(effect.pipe(Effect.provide(NodeServices.layer)));

const work = mkdtempSync(path.join(tmpdir(), "scratch-"));
try {
  if (process.argv[2] === "--unpack") {
    const out = path.join(work, "out");
    mkdirSync(out);
    await run(scratch.unpack(process.argv[3], out));
    for (const name of readdirSync(out, { recursive: true }).sort()) {
      console.log(name, Math.floor(statSync(path.join(out, name)).mtimeMs / 1000));
    }
  } else {
    const folder = path.join(work, "thread");
    mkdirSync(path.join(folder, "sub"), { recursive: true });
    for (const [name, seconds] of [
      ["old", 1_000_000_000],
      ["sub/before-1970", -86_400],
      ["sub/ünï", 1_100_000_000],
    ]) {
      writeFileSync(path.join(folder, name), name);
      utimesSync(path.join(folder, name), new Date(seconds * 1000), new Date(seconds * 1000));
    }
    const { bundlePath } = await run(scratch.pack(work, folder, work));
    const expected = path.join(import.meta.dirname, "expected");
    mkdirSync(expected, { recursive: true });
    copyFileSync(bundlePath, path.join(expected, "scratch.tar"));
  }
} finally {
  rmSync(work, { recursive: true, force: true });
}
