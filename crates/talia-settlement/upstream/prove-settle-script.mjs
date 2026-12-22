// A project's settle script on upstream's server and on talia: when it runs,
// in which worktree, and when it waits for another thread there.
//
//   scripts/heavy crates/talia-settlement/upstream/prove-settle-script target/debug/talia
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { isDeepStrictEqual } from "node:util";

import { UPSTREAM } from "../../../parity/lib/upstream.mjs";
import { createProject } from "../../../parity/scenarios/shared/flows.mjs";

// These find upstream's packages only once the module above has run.
const run = (name) => import(`../../../parity/lib/run/${name}.mjs`);
const { createRoot, createSandbox, removeRoot } = await run("sandbox");
const { killEverything } = await run("server");
const { runSide } = await run("side");

const talia = resolve(process.argv[2]);
const serve = "serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}";
const SERVERS = {
  upstream: `node {upstream}/apps/server/src/bin.ts ${serve}`,
  talia: `${talia} ${serve}`,
};

const root = createRoot();
process.on("exit", () => {
  killEverything();
  removeRoot(root);
});
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(1));

/** Writes which worktree it ran in, and that it saw the project. */
const TEARDOWN = 'echo "$(basename "$T3CODE_WORKTREE_PATH")" >> "$T3CODE_PROJECT_ROOT/settled.log"';

const scenario = (sandbox, seen) => ({
  title: "settle scripts",
  async run(t) {
    await t.connect();
    const script = { id: "teardown", name: "Teardown", command: TEARDOWN, icon: "test" };
    const projectId = await createProject(t, "project", {
      scripts: [{ ...script, runOnWorktreeCreate: false, runOnSettle: true }],
    });
    const worktree = (name) => {
      const path = join(sandbox.base, "worktrees", "project", name);
      execFileSync("git", ["worktree", "add", "-q", "-b", `t3/${name}`, path], {
        cwd: sandbox.project,
        env: sandbox.env,
      });
      return path;
    };
    const thread = async (name, folder) => {
      const threadId = t.id(name);
      await t.dispatch(`create ${name}`, {
        type: "thread.create",
        commandId: t.id(`create-${name}`),
        createdBy: "user",
        creationSource: "web",
        threadId,
        projectId,
        title: `Thread ${name}`,
        modelSelection: t.model,
        runtimeMode: "full-access",
        interactionMode: "default",
        branch: folder === null ? null : `t3/${folder.name}`,
        worktreePath: folder === null ? null : folder.path,
      });
      return threadId;
    };
    let commands = 0;
    const command = (type, threadId) =>
      t.dispatch(`${type} ${(commands += 1)}`, { type, commandId: t.id(`command-${commands}`), threadId, ...(type === "thread.unsettle" ? { reason: "user" } : {}) });
    const log = join(sandbox.project, "settled.log");
    const after = async (step, expected) => {
      // A shell has to start before the script is typed.
      const until = Date.now() + 20_000;
      const lines = () => (existsSync(log) ? readFileSync(log, "utf8").trim().split("\n") : []);
      while (lines().length < expected && Date.now() < until) await t.settle(200);
      await t.settle(2500);
      seen[step] = lines();
    };

    const alone = await thread("alone", { name: "alone", path: worktree("alone") });
    await command("thread.settle", alone);
    await after("a thread alone in its worktree", 1);
    await command("thread.settle", alone);
    await after("settled again", 1);
    await command("thread.unsettle", alone);
    await command("thread.settle", alone);
    await after("unsettled and settled", 2);

    const shared = { name: "shared", path: worktree("shared") };
    const first = await thread("first", shared);
    const second = await thread("second", shared);
    await command("thread.settle", first);
    await after("one of two in a worktree", 2);
    await command("thread.settle", second);
    await after("the other one too", 3);

    const gone = { name: "gone", path: worktree("gone") };
    const lost = await thread("lost", gone);
    execFileSync("rm", ["-rf", gone.path]);
    await command("thread.settle", lost);
    await after("a worktree that is gone", 3);

    const plain = await thread("plain", null);
    await command("thread.settle", plain);
    await after("a thread without a worktree", 3);

    const held = { name: "held", path: worktree("held") };
    const kept = await thread("kept", held);
    const leaving = await thread("leaving", held);
    await command("thread.settle", kept);
    await command("thread.archive", leaving);
    await after("the other one is archived", 4);
  },
});

const sides = {};
for (const [name, serverCommand] of Object.entries(SERVERS)) {
  const sandbox = createSandbox(root, name);
  execFileSync("git", ["init", "-q"], { cwd: sandbox.project, env: sandbox.env });
  execFileSync("git", ["commit", "-q", "--allow-empty", "-m", "start"], { cwd: sandbox.project, env: sandbox.env });
  const seen = {};
  const side = await runSide({ scenario: scenario(sandbox, seen), sandbox, command: serverCommand, upstream: UPSTREAM });
  if (side.error) {
    console.error(readFileSync(sandbox.serverLog, "utf8").slice(-3000));
    seen["the end"] = side.error.message;
  }
  sides[name] = seen;
}

const steps = [...new Set([...Object.keys(sides.upstream), ...Object.keys(sides.talia)])];
let differences = 0;
for (const step of steps) {
  const same = isDeepStrictEqual(sides.upstream[step], sides.talia[step]);
  differences += same ? 0 : 1;
  console.log(`${same ? "ok   " : "DIFFERS"} ${step}: ${JSON.stringify(sides.upstream[step])}${same ? "" : ` / talia ${JSON.stringify(sides.talia[step])}`}`);
}
console.log(differences === 0 ? "the settle script runs as upstream's does" : `FAILED: ${differences} steps differ`);
process.exit(differences === 0 ? 0 : 1);
