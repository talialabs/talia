// Which undo snapshots of which threads upstream's storage cleanup removes
// (`cleanCheckpointRefs` in storageCleanup.ts): real refs in real repositories,
// and rows made up here in a database that upstream's migrations made. Started
// by record.sh with upstream's server package as the working directory.
// tests/it/snapshots.rs builds the same and compares what is left.
import { execFileSync } from "node:child_process";
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { DEFAULT_SERVER_SETTINGS } from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Base64Url from "effect/encoding/Base64Url";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import * as SqlClient from "effect/sql/SqlClient";

import * as ServerConfig from "./src/config.ts";
import * as GitManager from "./src/git/GitManager.ts";
import * as GitWorkflowService from "./src/git/GitWorkflowService.ts";
import { checkpointRefForScopeOrdinal } from "./src/orchestration-v2/CheckpointService.ts";
import * as Orchestrator from "./src/orchestration-v2/Orchestrator.ts";
import * as PendingSettleScripts from "./src/orchestration-v2/PendingSettleScripts.ts";
import * as ProjectionStore from "./src/orchestration-v2/ProjectionStore.ts";
import * as ProjectStore from "./src/orchestration-v2/ProjectStore.ts";
import * as ProviderSessionManager from "./src/orchestration-v2/ProviderSessionManager.ts";
import * as ThreadCommandExecutor from "./src/orchestration-v2/ThreadCommandExecutor.ts";
import * as ThreadManagement from "./src/orchestration-v2/ThreadManagementService.ts";
import * as Sqlite from "./src/persistence/Sqlite.ts";
import { ServerActivation } from "./src/serverActivation.ts";
import * as Settings from "./src/serverSettings.ts";
import * as StorageCleanup from "./src/storageCleanup.ts";
import * as TerminalManager from "./src/terminal/Manager.ts";
import * as GitVcsDriver from "./src/vcs/GitVcsDriver.ts";
import * as TaskFolders from "./src/workspace/TaskFolders.ts";

const out = process.argv[2];
const AT = "2026-12-01T00:00:00.000Z";
const root = realpathSync(mkdtempSync(join(tmpdir(), "snapshots-")));
const json = JSON.stringify;

// `$ROOT` stands for the temporary folder in rows and commands.
const rows = [];
const row = (table, values) => rows.push([table, values]);
const refs = [];

const oldRef = (thread, turn) => `refs/t3/checkpoints/${Base64Url.encode(thread)}/turn/${turn}`;
const scopeRef = (scope, ordinal) =>
  Effect.runSync(
    checkpointRefForScopeOrdinal({ scopeId: scope, ordinalWithinScope: ordinal }).pipe(
      Effect.provide(NodeCrypto.layer),
    ),
  );

function project(id, folder, deleted = false) {
  row("projection_projects", {
    project_id: id, title: id, workspace_root: `$ROOT/${folder}`, scripts_json: "[]",
    created_at: AT, updated_at: AT, deleted_at: deleted ? AT : null,
  });
}

/** A thread with a scope at `cwd`, and refs in `repo`. */
function thread(id, options = {}) {
  const {
    deleted = true, archived = false, source, forkType = "run", project = "project",
    repo = "repo", worktree = `$ROOT/worktrees/${id}`, cwd = worktree, further, scope = `scope:${id}`,
    ordinals = [0, 1, "2-start"], old = [0], effect, extra = [],
  } = options;
  row("orchestration_v2_projection_threads", {
    thread_id: id, project_id: project, title: id, default_provider: "codex",
    runtime_mode: "full-access", interaction_mode: "default", created_at: AT, updated_at: AT,
    archived_at: archived ? AT : null, deleted_at: deleted ? AT : null,
    payload_json: json({
      worktreePath: worktree,
      forkedFrom: source ? { type: forkType, threadId: source } : null,
      lineage: { parentThreadId: null },
    }),
  });
  if (scope) {
    row("orchestration_v2_projection_checkpoint_scopes", {
      scope_id: scope, thread_id: id, node_id: `node:${id}`, kind: "root_run",
      ordinal_within_parent: 0, advances_app_run_count: 1, created_at: AT,
      payload_json: json({ cwd, ...(further ? { repositoryPath: further } : {}) }),
    });
    row("orchestration_v2_projection_checkpoints", {
      checkpoint_id: `checkpoint:${id}`, thread_id: id, scope_id: scope, node_id: `node:${id}`,
      ordinal_within_scope: 0, status: "ready", captured_at: AT, payload_json: "{}",
    });
  }
  if (effect) {
    row("orchestration_v2_effect_outbox", {
      effect_id: `effect:${id}`, command_id: `command:${id}`, thread_id: id,
      effect_type: "checkpoint.capture", status: effect, payload_json: "{}",
      attempt_count: 0, available_at: AT, created_at: AT, updated_at: AT,
    });
  }
  const base = scope && scopeRef(scope, 0).slice(0, -1);
  if (scope) for (const ordinal of ordinals) refs.push([repo, base + ordinal]);
  for (const turn of old) refs.push([repo, oldRef(id, turn)]);
  for (const name of extra) {
    const [kind, rest] = [name.slice(0, name.indexOf(":")), name.slice(name.indexOf(":") + 1)];
    const folder = kind === "old" ? oldRef(id, 0).slice(0, -"turn/0".length) : base.slice(0, -"ordinal/".length);
    refs.push([repo, folder + rest]);
  }
}

project("project", "repo");
project("gone", "no-such-folder");
project("deleted-project", "repo", true);
project("many", "many");
project("plain", "plain");

thread("deleted");
thread("deleted-in-its-worktree", { worktree: "$ROOT/worktrees/there" });
thread("in-the-project", { worktree: null, cwd: "$ROOT/repo" });
thread("active", { deleted: false });
thread("archived", { deleted: false, archived: true });
thread("of-a-deleted-project", { project: "deleted-project" });
thread("before-scopes", { scope: null, old: [0, 1, 20] });

thread("source-of-source");
thread("source", { source: "source-of-source" });
thread("fork", { deleted: false, archived: true, source: "source" });
thread("not-by-run");
thread("other-fork", { deleted: false, source: "not-by-run", forkType: "provider_thread" });
thread("source-of-deleted");
thread("deleted-fork", { source: "source-of-deleted" });

for (const effect of ["pending", "running", "succeeded", "failed", "cancelled"]) {
  thread(`effect-${effect}`, { effect });
}

// Nothing says whose repository it was.
thread("nowhere", { project: "gone", ordinals: [0] });
// Its project is no repository.
thread("no-repository", { project: "plain" });
// The scope was somewhere else than the thread's worktree is.
thread("elsewhere-without-refs", { cwd: "$ROOT/worktrees/somewhere", ordinals: [] });
thread("elsewhere-with-refs", { cwd: "$ROOT/worktrees/somewhere", ordinals: [3] });
// Git answers from the repository around it.
thread("below-the-top", { worktree: null, cwd: "$ROOT/repo/below", further: "$ROOT/repo/below", ordinals: [] });
thread("further-worktree", { further: "$ROOT/worktrees/further-worktree", ordinals: [] });
thread("worktree-without-refs", { ordinals: [], old: [] });
thread("other-worktree-there", { worktree: "$ROOT/worktrees/there", ordinals: [], old: [] });
// Its refs are where only another thread's folder leads.
thread("refs-in-another", { repo: "many" });

// Names that no capture gives.
thread("strange", {
  extra: ["scope:ordinal/01", "scope:ordinal/x", "scope:ordinal/0-start", "scope:ordinal/3-starts",
    "scope:ordinal/4/5", "old:turn/1-start", "old:turn/01"],
});
thread("unfinished-undo", { extra: ["scope:pre-rewind"] });

// More than upstream asks git for by name.
for (let index = 0; index < 40; index++) {
  thread(`many-${index}`, { project: "many", repo: "many", ordinals: [0, 1] });
}
thread("many-active", { project: "many", repo: "many", deleted: false });

// What only talia keeps: other threads wait for these.
thread("merge-back-source");
row("orchestration_v2_projection_context_transfers", {
  transfer_id: "transfer", type: "merge_back", status: "pending", source_thread_id: "merge-back-source",
  target_thread_id: "active", source_json: "{}", created_at: AT, updated_at: AT, payload_json: "{}",
});
thread("task-of-a-live-parent");
row("orchestration_v2_projection_subagents", {
  subagent_id: "task", thread_id: "active", child_thread_id: "task-of-a-live-parent", status: "running",
  payload_json: "{}",
});

refs.push(["repo", oldRef("unknown-owner", 0)], ["repo", scopeRef("scope:unknown-owner", 0)]);
refs.push(["repo", "refs/t3/other/thing"]);

const symbolic = `${scopeRef("scope:deleted", 0).slice(0, -1)}7`;
const setup = [
  "for repo in repo many; do git init -q -b main $repo; (cd $repo; mkdir -p below; echo a > below/a; git add .; git -c user.name=a -c user.email=a@localhost commit -q -m one; git branch kept); done",
  "mkdir -p plain worktrees",
  "git -C repo worktree add -q -b there $ROOT/worktrees/there",
  ...["repo", "many"].map((repo) => {
    const names = refs.filter(([at]) => at === repo).map(([, name]) => `create ${name} HEAD`);
    return `git -C ${repo} update-ref --stdin <<'END'\n${names.join("\n")}\nEND`;
  }),
  "git -C repo pack-refs --all",
  `git -C repo symbolic-ref ${symbolic} refs/heads/kept`,
].join("\n");

process.on("exit", () => rmSync(root, { recursive: true, force: true }));
const git = (repo, ...args) => execFileSync("git", ["-C", join(root, repo), ...args], { encoding: "utf8" });
execFileSync("bash", ["-euc", setup], { cwd: root, env: { ...process.env, ROOT: root } });

const STEPS = [
  { name: "first" },
  { name: "again" },
  {
    name: "the fork is deleted and the effects are over",
    sql: [
      "UPDATE orchestration_v2_projection_threads SET deleted_at = 'later' WHERE thread_id = 'fork'",
      "UPDATE orchestration_v2_effect_outbox SET status = 'succeeded'",
    ],
  },
];

const nothing = (service, own) => Effect.provideService(service, own);
const program = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const complete = [];
  for (const [table, values] of rows) {
    const full = Object.fromEntries(
      Object.entries(values).map(([name, value]) => [
        name,
        typeof value === "string" ? value.replaceAll("$ROOT", root) : value,
      ]),
    );
    const columns = yield* sql.unsafe(`PRAGMA table_info(${table})`);
    const given = { ...values };
    for (const column of columns) {
      if (column.notnull && column.dflt_value === null && !(column.name in full)) {
        given[column.name] = full[column.name] = column.type === "INTEGER" ? 0 : "";
      }
    }
    for (const name of Object.keys(full)) {
      if (!columns.some((column) => column.name === name)) delete full[name], delete given[name];
    }
    const names = Object.keys(full);
    yield* sql.unsafe(
      `INSERT INTO ${table} (${names.join(", ")}) VALUES (${names.map(() => "?").join(", ")})`,
      names.map((name) => full[name]),
    );
    complete.push([table, given]);
  }
  const threadCommands = yield* ThreadCommandExecutor.make;
  const context = yield* Layer.build(StorageCleanup.layer).pipe(
    nothing(Settings.ServerSettingsService, {
      getSettings: Effect.succeed(DEFAULT_SERVER_SETTINGS),
      subscribeChanges: Effect.succeed(Stream.empty),
    }),
    nothing(ProjectStore.ProjectStoreV2, {
      list: () => Effect.succeed([]),
      listShells: () => Effect.succeed([]),
    }),
    nothing(ProjectionStore.ProjectionStoreV2, {}),
    nothing(ThreadManagement.ThreadManagementService, {}),
    nothing(GitWorkflowService.GitWorkflowService, {}),
    nothing(ProviderSessionManager.ProviderSessionManagerV2, {}),
    nothing(Orchestrator.OrchestratorV2, { streamReactorEvents: () => Stream.empty }),
    nothing(GitManager.GitManager, {}),
    nothing(TerminalManager.TerminalManager, { listMetadata: Effect.succeed([]) }),
    nothing(PendingSettleScripts.PendingSettleScripts, {}),
    nothing(ThreadCommandExecutor.ThreadCommandExecutor, threadCommands),
    // Never active, so that it sweeps only when asked.
    nothing(ServerActivation, Effect.never),
    nothing(TaskFolders.TaskFolders, {}),
  );
  const service = Context.get(context, StorageCleanup.StorageCleanup);

  const dump = Effect.gen(function* () {
    const state = {};
    for (const repo of ["repo", "many"]) {
      state[repo] = git(repo, "for-each-ref", "--format=%(refname)").trim().split("\n");
    }
    for (const table of ["checkpoints", "checkpoint_scopes"]) {
      const found = yield* sql.unsafe(
        `SELECT DISTINCT scope_id FROM orchestration_v2_projection_${table} ORDER BY scope_id`,
      );
      state[table] = found.map((record) => record.scope_id);
    }
    return state;
  });
  const before = yield* dump;
  const steps = [];
  for (const step of STEPS) {
    for (const statement of step.sql ?? []) yield* sql.unsafe(statement);
    yield* service.runNow;
    steps.push({ ...step, left: yield* dump });
  }
  writeFileSync(out, `${JSON.stringify({ setup, rows: complete, before, steps }, null, 1)}\n`);
}).pipe(
  Effect.scoped,
  Effect.provide(
    Layer.mergeAll(GitVcsDriver.layer, Sqlite.layerMemory).pipe(
      Layer.provideMerge(ServerConfig.layerTest(root, { prefix: "storage-cleanup-" })),
      Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
    ),
  ),
);

await Effect.runPromise(program);
