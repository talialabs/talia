// Upstream's own server and the scripted `claude` write a small home, from
// which `grow.mjs` makes a large one: its rows are what upstream writes.
//
//   node seed.mjs <folder>     <folder> gets origin/{base,project,home,bin} and origin/env.json
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";

import { UPSTREAM } from "../../../../../parity/lib/upstream.mjs";
import { createProject, createThread, sendMessage, turnEnds, watchThread } from "../../../../../parity/scenarios/shared/flows.mjs";

// These find upstream's packages only once the module above has run.
const run = (name) => import(`../../../../../parity/lib/run/${name}.mjs`);
const { createSandbox } = await run("sandbox");
const { killEverything } = await run("server");
const { runSide } = await run("side");

const folder = resolve(process.argv[2]);
mkdirSync(folder, { recursive: true });
process.on("exit", killEverything);
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(1));
const sandbox = createSandbox(folder, "origin");
sandbox.env.PARITY_BEAT_MS = "10";

const side = await runSide({
  sandbox,
  upstream: UPSTREAM,
  command: "node {upstream}/apps/server/src/bin.ts serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}",
  scenario: {
    title: "a seed",
    async run(t) {
      await t.connect();
      const projectId = await createProject(t);
      const threads = {
        talk: ["hello, what is here", "PARITY LOG please"],
        // `grow.mjs` repeats all but the first of these.
        long: ["hello, step 1", "PARITY LOG step 2", "hello, step 3", "PARITY WRITE step 4", "PARITY LOG step 5", "hello, step 6"],
      };
      for (const [name, messages] of Object.entries(threads)) {
        const threadId = await createThread(t, projectId, { name });
        const watched = await watchThread(t, threadId, name);
        let turn = 0;
        for (const text of messages) {
          turn += 1;
          await sendMessage(t, threadId, `${name}-${turn}`, text);
          await turnEnds(watched, "completed", turn);
          // The checkpoint after the turn.
          await t.settle(600);
        }
        await watched.close();
      }
    },
  },
});
if (side.error) throw side.error;
rmSync(sandbox.serverLog, { force: true });
writeFileSync(join(sandbox.dir, "env.json"), `${JSON.stringify(sandbox.env, null, 2)}\n`);
process.exit(0);
