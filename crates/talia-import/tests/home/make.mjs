// Makes a home as somebody has it who used the installed app for a while:
// upstream's own server and the scripted `claude` of parity/ write it.
//
//   scripts/heavy crates/talia-import/tests/home/make <folder> [--turns 60] [--threads 3000]
//
// `<folder>` must not exist. Afterwards it has, in `<folder>/origin`:
//
//   base/     the home; import it with `talia import --from <folder>/origin/base --to <new>`
//   project/  the project's repository
//   home/     the HOME, with Claude's transcripts
//   bin/      `node`, `git` and the scripted `claude`
//   env.json  the environment to start a server in (`PARITY_CLAUDE_LOG` in it
//             names the file with what each `claude` was asked)
//
// and in <folder>/threads.json the ids. The paths are in the rows, so the
// folder cannot be moved. The threads:
//
//   long    `--turns` turns, some of which wrote a file; its first message says
//           "The password is heron", which `PARITY RECALL` asks for
//   talk    a turn was running and a message queued when the app stopped
//   tree    works in a worktree
//   gone    works in a worktree whose folder was deleted
//   asking  waited for an answer when the app stopped
//
// --threads adds that many copies of `talk`, of about a megabyte each, for
// a large list and a large database. A message to one goes on from the session of
// `talk`.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";

import { UPSTREAM } from "../../../../parity/lib/upstream.mjs";
import { createThread, sendMessage, turnEnds, watchThread } from "../../../../parity/scenarios/shared/flows.mjs";
import { busy, calm, worktreeThread } from "../../upstream/home.mjs";
import { multiply } from "./multiply.mjs";

const PASSWORD = "The password is heron";

// These find upstream's packages only once the module above has run.
const run = (name) => import(`../../../../parity/lib/run/${name}.mjs`);
const { createSandbox } = await run("sandbox");
const { killEverything } = await run("server");
const { runSide } = await run("side");

const { positionals, values } = parseArgs({
  allowPositionals: true,
  options: { turns: { type: "string", default: "60" }, threads: { type: "string", default: "0" } },
});
const [turns, copies] = [Number(values.turns), Number(values.threads)];
if (positionals.length !== 1 || !(turns > 0) || !(copies >= 0)) {
  console.error("usage: make <folder> [--turns <number>] [--threads <number>]");
  process.exit(2);
}
const folder = resolve(positionals[0]);
if (existsSync(folder)) {
  console.error(`${folder} exists`);
  process.exit(2);
}
process.on("exit", killEverything);
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(1));

mkdirSync(folder, { recursive: true });
const sandbox = createSandbox(folder, "origin");
sandbox.env.PARITY_BEAT_MS = "10";
const command = `node {upstream}/apps/server/src/bin.ts serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}`;
const play = async (scenario) => {
  const side = await runSide({ scenario, sandbox, command, upstream: UPSTREAM });
  if (side.error) throw side.error;
};

const threads = Object.fromEntries(
  ["long", "talk", "tree", "gone", "asking"].map((name) => [name, `parity-${name}`]),
);
await play(calm(sandbox));
await play({
  title: "a long thread",
  async run(t) {
    await t.connect("connect once more");
    const projectId = t.id("project");
    const long = await createThread(t, projectId, { name: "long" });
    const watched = await watchThread(t, long, "long");
    for (let turn = 1; turn <= turns; turn += 1) {
      const told = turn === 1 ? `. ${PASSWORD}` : "";
      const text = turn % 5 === 1 ? `PARITY WRITE a file, step ${turn}` : `PARITY hello, step ${turn}`;
      await sendMessage(t, long, `long-${turn}`, text + told);
      await turnEnds(watched, "completed", turn);
      if (turn % 10 === 0) console.log(`${turn} of ${turns} turns`);
    }
    await watched.close();
    const gone = await worktreeThread(t, sandbox, projectId, "gone");
    await t.settle(1500);
    execFileSync("rm", ["-rf", gone]);
  },
});
await play(busy(async () => {}));

if (copies > 0) multiply(join(sandbox.base, "userdata", "statev2.sqlite"), copies);
rmSync(sandbox.serverLog, { force: true });
writeFileSync(join(sandbox.dir, "env.json"), `${JSON.stringify(sandbox.env, null, 2)}\n`);
writeFileSync(join(folder, "threads.json"), `${JSON.stringify(threads, null, 2)}\n`);
console.log(`made ${sandbox.base}`);
process.exit(0);
