// The same scenario on both servers: on upstream's with a home of
// `tests/home/make` as it is, and on talia with an import of it. The arguments
// are the binary, `--turns <n>` for the home, or `--home <folder>` to take one
// that is there, which is left as it was.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, renameSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { isDeepStrictEqual, parseArgs } from "node:util";

import { UPSTREAM } from "../../../parity/lib/upstream.mjs";

const run = (name) => import(`../../../parity/lib/run/${name}.mjs`);
const { createRoot, removeRoot } = await run("sandbox");
const { killEverything } = await run("server");
const { runSide } = await run("side");

/**
 * Prints, step by step, whether what `scenario(sandbox, seen)` put into `seen`
 * is the same. `prepare(base)` may change the home before either starts;
 * `instead(step, theirs, ours)` says of a difference that it is meant.
 */
export async function onBoth({ scenario, prepare = () => {}, instead = () => false, same }) {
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
  async function use(name, command, home) {
    execFileSync("cp", ["-a", origin, kept]);
    try {
      prepare(join(origin, "base"));
      const base = home();
      const env = JSON.parse(readFileSync(join(origin, "env.json"), "utf8"));
      const at = (path) => join(origin, path);
      const head = execFileSync("git", ["rev-parse", "HEAD"], { cwd: at("project"), env, encoding: "utf8" }).trim();
      const sandbox = {
        dir: origin, home: at("home"), base, project: at("project"), bin: at("bin"), tmp: at("tmp"),
        claudeLog: env.PARITY_CLAUDE_LOG, serverLog: join(root, `${name}.log`), env, head,
      };
      const seen = {};
      const side = await runSide({ scenario: scenario(sandbox, seen), sandbox, command, upstream: UPSTREAM });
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
    // A scenario that broke off the same way on both has compared too little.
    const equal = step !== "the end" && isDeepStrictEqual(theirs[step], ours[step]);
    const short = JSON.stringify(theirs[step]) ?? "";
    console.log(`${equal ? "ok  " : "DIFF"}  ${step}${equal && short.length < 400 ? `  ${short}` : ""}`);
    if (equal) continue;
    if (instead(step, theirs[step], ours[step])) {
      console.log("      as it is meant to");
    } else failed += 1;
    console.log(`      upstream: ${JSON.stringify(theirs[step])?.slice(0, 1500)}\n      talia:    ${JSON.stringify(ours[step])?.slice(0, 1500)}`);
  }
  console.log(failed === 0 ? `\n${same}` : `\n${failed} differ`);
  process.exit(failed === 0 ? 0 : 1);
}
