// A database and a repository as upstream's server leaves them: turns of the
// scripted `claude` of parity/ in a temporary project, a fork, and deletions.
// Then the same server cleans up, and what is left is recorded too.
// Started by record.sh; tests/it/recorded.rs cleans a copy up and compares.
import { execFileSync } from "node:child_process";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { gzipSync } from "node:zlib";

const [out] = process.argv.slice(2);
const parity = join(import.meta.dirname, "../../../../parity");
const { UPSTREAM: upstream } = await import(join(parity, "lib/upstream.mjs"));
const { createRoot, createSandbox, removeRoot } = await import(join(parity, "lib/run/sandbox.mjs"));
const { killEverything } = await import(join(parity, "lib/run/server.mjs"));
const { runSide } = await import(join(parity, "lib/run/side.mjs"));
const { createProject, eventOf, sendMessage, turnEnds, watchThread } = await import(
  join(parity, "scenarios/shared/flows.mjs"),
);
const command = "node {upstream}/apps/server/src/bin.ts serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}";

/** Two turns that write a file, and the capture after each. */
async function converse(t, projectId, name, workspaceStrategy) {
  const threadId = t.id(name);
  await t.call(`launch ${name}`, "orchestration.launchThread", {
    commandId: t.id(`launch-${name}`), creationSource: "web", threadId, projectId,
    title: `Thread ${name}`, modelSelection: t.model, runtimeMode: "full-access",
    interactionMode: "default", workspaceStrategy,
    initialMessage: { messageId: t.id(`first-${name}`), text: "PARITY WRITE a file", attachments: [] },
  });
  const stream = await watchThread(t, threadId, name);
  const captured = (ordinal) => (item) =>
    eventOf("checkpoint.captured")(item) && item.event.runId?.endsWith(`:ordinal:${ordinal}`);
  const first = await turnEnds(stream, "completed", 1);
  await stream.waitFor(captured(1), "the first capture");
  await t.settle();
  await sendMessage(t, threadId, `second-${name}`, "PARITY WRITE it again");
  await turnEnds(stream, "completed", 2);
  await stream.waitFor(captured(2), "the second capture");
  await t.settle();
  await stream.close();
  return { threadId, first };
}

const play = {
  async run(t) {
    await t.connect();
    const projectId = await createProject(t);
    const root = { type: "root" };
    const worktree = (branch) => ({ type: "worktree", baseRef: "main", branch });
    await converse(t, projectId, "stays", root);
    await converse(t, projectId, "stays-in-worktree", worktree("stays"));
    const source = await converse(t, projectId, "forked", root);
    await converse(t, projectId, "goes", root);
    await converse(t, projectId, "goes-in-worktree", worktree("goes"));

    const fork = t.id("fork");
    await t.dispatch("fork", {
      type: "thread.fork", commandId: t.id("fork-it"), createdBy: "user", creationSource: "web",
      sourceThreadId: source.threadId, targetThreadId: fork,
      sourcePoint: { type: "run", runId: source.first.id },
    });
    const stream = await watchThread(t, fork, "fork");
    await sendMessage(t, fork, "in-the-fork", "PARITY WRITE in the fork");
    await turnEnds(stream, "completed", 1);
    await t.settle();
    await stream.close();
    for (const name of ["forked", "goes", "goes-in-worktree"]) {
      await t.dispatch(`delete ${name}`, { type: "thread.delete", commandId: t.id(`delete-${name}`), threadId: t.id(name) });
    }
    await t.settle();
  },
};
const clean = {
  async run(t) {
    await t.connect();
    const report = await t.call("clean up", "server.runStorageCleanup", {});
    if (!report.ok) throw new Error(`no cleanup: ${JSON.stringify(report.exit)}`);
  },
};

/** The database with `$PROJECT`, `$BASE` and `$HOME` for the folders, and no sign-in. */
function withoutPlaces(file, { project, base, home }) {
  const db = new DatabaseSync(file);
  const text = (name) => `"${name}"`;
  const tables = db.prepare("SELECT name, sql FROM sqlite_schema WHERE type = 'table'").all();
  const indexes = tables.filter(({ sql }) => /^create virtual/i.test(sql ?? "")).map(({ name }) => name);
  for (const { name } of tables) {
    if (indexes.some((index) => name.startsWith(index)) || name.startsWith("sqlite_")) continue;
    if (name.startsWith("auth_")) db.exec(`DELETE FROM ${text(name)}`);
    for (const column of db.prepare(`PRAGMA table_info(${text(name)})`).all().map((column) => text(column.name))) {
      for (const [folder, known] of [[project, "$PROJECT"], [base, "$BASE"], [home, "$HOME"]]) {
        const change = `UPDATE ${text(name)} SET ${column} = replace(${column}, ?1, ?2)`;
        db.prepare(`${change} WHERE typeof(${column}) = 'text' AND instr(${column}, ?1)`).run(folder, known);
      }
    }
  }
  db.exec("VACUUM");
  db.close();
  const bytes = readFileSync(file);
  if (bytes.includes(join(project, ".."))) throw new Error("the database still names the sandbox");
  return bytes;
}

const root = createRoot();
try {
  const sandbox = createSandbox(root, "a");
  const git = (...args) => execFileSync("git", args, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" });
  const file = join(sandbox.base, "userdata/statev2.sqlite");
  const step = async (scenario) => {
    const { error } = await runSide({ scenario, sandbox, command, upstream });
    if (error) throw new Error(`${error.stack}\n${readFileSync(sandbox.serverLog, "utf8").slice(-3000)}`);
  };
  const left = () => {
    const db = new DatabaseSync(file, { readOnly: true });
    const ids = (sql) => db.prepare(sql).all().map((row) => Object.values(row)[0]);
    const all = {
      refs: git("for-each-ref", "--format=%(refname)", "refs/t3").split("\n").filter(Boolean),
      scopes: ids("SELECT scope_id FROM orchestration_v2_projection_checkpoint_scopes ORDER BY 1"),
      checkpoints: ids("SELECT checkpoint_id FROM orchestration_v2_projection_checkpoints ORDER BY 1"),
    };
    db.close();
    return all;
  };

  await step(play);
  const before = left();
  const copy = join(root, "copy.sqlite");
  const db = new DatabaseSync(file);
  db.prepare("VACUUM INTO ?").run(copy);
  db.close();
  writeFileSync(`${out}.sqlite.gz`, gzipSync(withoutPlaces(copy, sandbox), { level: 9 }));
  rmSync(`${out}.bundle`, { force: true });
  git("bundle", "create", "-q", `${out}.bundle`, "--all");
  await step(clean);
  writeFileSync(`${out}.json`, `${JSON.stringify({ before, after: left() }, null, 1)}\n`);
} finally {
  killEverything();
  removeRoot(root);
}
