// A home of `tests/home/make` used for a day (`daily.mjs`): by upstream's
// server as it is, and by talia after an import. A person must see the same.
//
//   scripts/heavy crates/talia-import/upstream/prove-daily target/debug/talia [--turns 30]
//
// --home <folder> takes a home that is there already, and leaves it as it was.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, renameSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { isDeepStrictEqual, parseArgs } from "node:util";

import { UPSTREAM } from "../../../parity/lib/upstream.mjs";
import { daily } from "./daily.mjs";

const run = (name) => import(`../../../parity/lib/run/${name}.mjs`);
const { createRoot, removeRoot } = await run("sandbox");
const { killEverything } = await run("server");
const { runSide } = await run("side");

const { positionals, values } = parseArgs({
  allowPositionals: true,
  options: { turns: { type: "string", default: "30" }, home: { type: "string" } },
});
const talia = resolve(positionals[0]);
const serve = "serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}";

const root = createRoot();
const folder = values.home ? resolve(values.home) : join(root, "made");
const origin = join(folder, "origin");
const kept = join(folder, "origin.kept");
const restore = () => {
  if (!existsSync(kept)) return;
  rmSync(origin, { recursive: true, force: true, maxRetries: 3 });
  renameSync(kept, origin);
};
process.on("exit", () => {
  killEverything();
  restore();
  removeRoot(root);
});
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(1));

if (!values.home) {
  const make = join(import.meta.dirname, "../tests/home/make");
  execFileSync(make, [folder, "--turns", values.turns], { stdio: "inherit" });
}

/** The rows name the paths, so each server gets the whole folder in its place. */
async function use(name, command, prepare) {
  execFileSync("cp", ["-a", origin, kept]);
  try {
    const base = prepare();
    const env = JSON.parse(readFileSync(join(origin, "env.json"), "utf8"));
    const at = (path) => join(origin, path);
    const head = execFileSync("git", ["rev-parse", "HEAD"], { cwd: at("project"), env, encoding: "utf8" }).trim();
    const sandbox = {
      dir: origin, home: at("home"), base, project: at("project"), bin: at("bin"), tmp: at("tmp"),
      claudeLog: env.PARITY_CLAUDE_LOG, serverLog: join(root, `${name}.log`), env, head,
    };
    const seen = {};
    const side = await runSide({ scenario: daily(sandbox, seen), sandbox, command, upstream: UPSTREAM });
    if (side.error) {
      console.error(readFileSync(sandbox.serverLog, "utf8").slice(-3000));
      seen["the end"] = side.error.message;
    }
    return seen;
  } finally {
    restore();
  }
}

const theirs = await use("upstream", `node {upstream}/apps/server/src/bin.ts ${serve}`, () => join(origin, "base"));
const ours = await use("talia", `'${talia}' ${serve}`, () => {
  const base = join(root, "imported");
  console.log(execFileSync(talia, ["import", "--from", join(origin, "base"), "--to", base], { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] }));
  return base;
});

let failed = 0;
for (const step of new Set([...Object.keys(theirs), ...Object.keys(ours)])) {
  const same = isDeepStrictEqual(theirs[step], ours[step]);
  console.log(`${same ? "ok  " : "FAIL"}  ${step}`);
  if (same) continue;
  failed += 1;
  console.log(`      upstream: ${JSON.stringify(theirs[step])?.slice(0, 1500)}\n      talia:    ${JSON.stringify(ours[step])?.slice(0, 1500)}`);
}
console.log(failed === 0 ? "\na person sees the same" : `\n${failed} differ`);
process.exit(failed === 0 ? 0 : 1);
