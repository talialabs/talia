// What upstream's storage cleanup says of worktrees and of the folders of
// threads without a project, and what it leaves (`cleanWorktrees` in
// storageCleanup.ts): real folders and repositories, threads made up here.
// Started by record.sh as snapshots.mjs is. tests/it/folders.rs builds the same
// and compares.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { DEFAULT_SERVER_SETTINGS } from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import * as SqlClient from "effect/sql/SqlClient";

import * as HostProcess from "@t3tools/shared/HostProcess";

import * as ServerConfig from "./src/config.ts";
import * as GitManager from "./src/git/GitManager.ts";
import * as GitWorkflowService from "./src/git/GitWorkflowService.ts";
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
const DAY = 86_400_000;

// `$ROOT`, `$BASE` and `$HOME` stand for the folder of the projects, of the
// server and of the user, in paths as in commands.
const worktree = (id, path, further = {}) => ({
  id, path, days: 9, branch: id,
  setup: `git -C repo worktree add -q -b ${id} ${path}`,
  ...further,
});
const scratch = (id, setup = "", further = {}) => ({
  id, path: `$BASE/scratch/${id}`, days: 9, branch: null,
  setup: `mkdir -p $BASE/scratch/${id}; cd $BASE/scratch/${id}; ${setup || ":"}`,
  ...further,
});
/** The same twice: the thread is there, and it is deleted. */
const both = (make, id, own = "", further = {}) => [
  make(id, own, further),
  make(`gone-${id}`, make === worktree ? own.replace(/[^/]+$/, (name) => `gone-${name}`) : own, { ...further, deleted: true }),
];
const FOLDERS = [
  ...both(scratch, "empty", ""),
  ...both(scratch, "modules", "mkdir -p node_modules/x; echo x > node_modules/x/index.js; ln -s $ROOT node_modules/linked"),
  ...both(scratch, "file", "echo x > notes.md"),
  ...both(scratch, "hidden", "echo x > .env"),
  ...both(scratch, "folder", "mkdir out"),
  ...both(scratch, "repository", "git init -q ."),
  ...both(scratch, "nested", "git init -q node_modules/x"),
  ...both(scratch, "scheduled", "", { schedule: true }),
  ...both(scratch, "paused", "", { schedule: false }),
  ...both(scratch, "named", "", { branch: "main" }),
  scratch("young", "", { days: 1 }),
  scratch("archived", "", { archived: true }),
  scratch("settled", "", { days: 90, settled: 50 }),
  { ...scratch("away"), setup: "mkdir -p elsewhere $BASE/scratch; ln -s $ROOT/elsewhere $BASE/scratch/away" },
  { ...scratch("deeper"), path: "$BASE/scratch/deeper/inner", setup: "mkdir -p $BASE/scratch/deeper/inner" },
];
// The names end as those that the server gives.
const CUSTOM = [
  ...both(worktree, "usual", "$BASE/worktrees/repo/usual-0123456789abcdef"),
  ...both(worktree, "now", "$HOME/now/repo/now-0123456789abcdef"),
  ...both(worktree, "before", "$HOME/before/repo/before-0123456789abcdef"),
  worktree("dirty", "$HOME/now/repo/dirty-0123456789abcdef", {
    setup: "git -C repo worktree add -q -b dirty $HOME/now/repo/dirty-0123456789abcdef; echo new > $HOME/now/repo/dirty-0123456789abcdef/new",
  }),
  ...both(worktree, "elsewhere", "$HOME/elsewhere/repo/elsewhere-0123456789abcdef"),
  worktree("flat", "$HOME/now/flat-0123456789abcdef"),
  worktree("deep", "$HOME/now/repo/some/deep-0123456789abcdef"),
  // It is in the folder, and no worktree of the thread's.
  { ...worktree("plain", "$HOME/now/repo/plain-0123456789abcdef"), setup: "mkdir -p $HOME/now/repo/plain-0123456789abcdef" },
  worktree("no-branch", "$HOME/now/repo/no-branch-0123456789abcdef", { branch: null }),
  worktree("gone-no-branch", "$HOME/now/repo/gone-no-branch-0123456789abcdef", { branch: null, deleted: true }),
  // One that somebody made by hand, with a file that git ignores.
  worktree("by-hand", "$HOME/now/repo/by-hand", {
    setup: "git -C repo worktree add -q -b by-hand $HOME/now/repo/by-hand; echo .env > $HOME/now/repo/by-hand/.gitignore; "
      + "git -C $HOME/now/repo/by-hand add .; git -C $HOME/now/repo/by-hand commit -qm ignore; echo x > $HOME/now/repo/by-hand/.env",
  }),
];

const GROUPS = [
  { name: "folders without a project, any local file keeps", rules: { worktreeKeepWhen: "any-local-files" }, threads: FOLDERS },
  { name: "folders without a project, tracked changes keep", rules: { worktreeKeepWhen: "tracked-changes" }, threads: FOLDERS },
  {
    name: "folders without a project, rules about commits",
    rules: { worktreeAfterDays: null, worktreeOnDelete: false, worktreeOnMerge: true, worktreeUnchanged: true },
    threads: FOLDERS,
  },
  {
    name: "folders for worktrees that the settings name",
    settings: { worktreesDirectory: "~/now", previousWorktreesDirectories: ["~/before"] },
    threads: CUSTOM,
  },
];

const run = (group) => {
  const top = realpathSync(mkdtempSync(join(tmpdir(), "folders-")));
  const [root, base, home] = ["root", "base", "home"].map((name) => join(top, name));
  for (const folder of [root, base, home]) mkdirSync(folder);
  const names = { ROOT: root, BASE: base, HOME: home };
  const real = (text) => text.replace(/\$(ROOT|BASE|HOME)/g, (_, name) => names[name]);
  const sh = (line) =>
    execFileSync("bash", ["-euc", line], { cwd: root, env: { ...process.env, ...names } });
  process.env.HOME = home;
  sh(`printf '[user]\n\tname = a\n\temail = a@localhost\n[init]\n\tdefaultBranch = main\n' > $HOME/.gitconfig
      git init -q repo; cd repo; echo a > a; git add .; git commit -q -m one`);
  for (const thread of group.threads) sh(thread.setup);

  const settings = {
    ...DEFAULT_SERVER_SETTINGS,
    ...group.settings,
    storageCleanup: {
      ...DEFAULT_SERVER_SETTINGS.storageCleanup, worktreeAfterDays: 7, worktreeOnDelete: true,
      ...group.rules,
    },
  };
  const now = Date.now();
  const at = (days) => new Date(now - days * DAY).toISOString();
  const payload = (thread) => ({
    id: thread.id, projectId: "repo", title: thread.id, providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5.4" }, runtimeMode: "full-access",
    interactionMode: "default", worktreePath: real(thread.path), activeProviderThreadId: null,
    lineage: { rootThreadId: thread.id, parentThreadId: null, relationshipToParent: null },
    forkedFrom: null, createdBy: "user", creationSource: "web", branch: thread.branch,
    linkedPullRequest: null, createdAt: at(thread.days), updatedAt: at(thread.days),
    archivedAt: thread.archived ? at(thread.days) : null,
    settledOverride: thread.settled ? "settled" : null,
    settledAt: thread.settled ? at(thread.settled) : null,
    snoozedUntil: null, snoozedAt: null, pinnedAt: null, lastVisitedAt: null, deletedAt: null,
  });
  const date = (text) => (text === null ? null : DateTime.makeUnsafe(text));
  const shell = (thread) => {
    const own = payload(thread);
    for (const name of ["createdAt", "updatedAt", "archivedAt", "settledAt"]) own[name] = date(own[name]);
    const used = date(at(thread.days));
    return {
      ...own, activeRunId: null, latestVisibleMessage: null, hasActionableProposedPlan: false,
      itemCount: 0, visibleItemCount: 0, status: "completed", activityRunStatus: null,
      pendingRuntimeRequest: null, pendingBackgroundTasks: [], latestRunId: "run",
      latestRunRequestedAt: used, latestRunStartedAt: used, latestRunCompletedAt: used,
      latestUserMessageAt: used,
    };
  };
  const live = group.threads.filter((thread) => !thread.deleted).map(shell);
  const project = { id: "repo", title: "repo", workspaceRoot: join(root, "repo"), trackedFolders: [] };
  const give = (service, own) => Effect.provideService(service, own);

  const program = Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    const insert = Effect.fnUntraced(function* (table, values) {
      const columns = yield* sql.unsafe(`PRAGMA table_info(${table})`);
      for (const column of columns) {
        if (column.notnull && column.dflt_value === null && !(column.name in values)) {
          values[column.name] = column.type === "INTEGER" ? 0 : "";
        }
      }
      const given = Object.keys(values);
      yield* sql.unsafe(
        `INSERT INTO ${table} (${given.join(", ")}) VALUES (${given.map(() => "?").join(", ")})`,
        given.map((name) => values[name]),
      );
    });
    yield* insert("projection_projects", {
      project_id: "repo", title: "repo", workspace_root: project.workspaceRoot, scripts_json: "[]",
      created_at: at(99), updated_at: at(99),
    });
    for (const thread of group.threads) {
      const own = payload(thread);
      if (thread.deleted) own.deletedAt = at(0);
      yield* insert("orchestration_v2_projection_threads", {
        thread_id: thread.id, project_id: "repo", title: thread.id, default_provider: "codex",
        runtime_mode: "full-access", interaction_mode: "default", created_at: own.createdAt,
        updated_at: own.updatedAt, archived_at: own.archivedAt, deleted_at: own.deletedAt,
        payload_json: JSON.stringify(own),
      });
      if (thread.schedule !== undefined) {
        yield* insert("scheduled_tasks", {
          task_id: thread.id, thread_id: thread.id, project_id: "repo", enabled: Number(thread.schedule),
        });
      }
    }
    const threadCommands = yield* ThreadCommandExecutor.make;
    const context = yield* Layer.build(StorageCleanup.layer).pipe(
      give(Settings.ServerSettingsService, {
        getSettings: Effect.succeed(settings),
        subscribeChanges: Effect.succeed(Stream.empty),
      }),
      give(ProjectStore.ProjectStoreV2, {
        list: () => Effect.succeed([project]),
        listShells: () => Effect.succeed([project]),
      }),
      give(ProjectionStore.ProjectionStoreV2, {
        getShellSnapshot: () => Effect.succeed({
          threads: live.filter((it) => it.archivedAt === null),
          archivedThreads: live.filter((it) => it.archivedAt !== null),
        }),
        getThreadWorktreePaths: () =>
          Effect.succeed(live.map((it) => ({ threadId: it.id, worktreePath: it.worktreePath }))),
        getThreadShell: (id) => Effect.succeed(live.find((it) => it.id === id) ?? null),
        findThread: (id) => Effect.succeed(live.find((it) => it.id === id) ?? null),
      }),
      give(ThreadManagement.ThreadManagementService, {
        getShellSnapshot: (input) => Effect.succeed({
          threads: live.filter((it) => input?.threadIds?.includes(it.id) ?? true), archivedThreads: [],
        }),
      }),
      give(GitWorkflowService.GitWorkflowService, {}),
      give(ProviderSessionManager.ProviderSessionManagerV2, { isLive: () => Effect.succeed(false) }),
      give(Orchestrator.OrchestratorV2, { streamReactorEvents: () => Stream.empty }),
      give(GitManager.GitManager, {
        invalidateStatus: () => Effect.void,
        branchPullRequest: () => Effect.succeed(null),
        commitPullRequest: () => Effect.succeed(null),
        checkedOutPullRequest: () => Effect.succeed(null),
      }),
      give(TerminalManager.TerminalManager, { listMetadata: Effect.succeed([]) }),
      give(PendingSettleScripts.PendingSettleScripts, { has: () => false }),
      give(ThreadCommandExecutor.ThreadCommandExecutor, threadCommands),
      // Never active, so that it sweeps only when asked.
      give(ServerActivation, Effect.never),
      give(TaskFolders.TaskFolders, { find: () => Effect.succeed(null) }),
    );
    const service = Context.get(context, StorageCleanup.StorageCleanup);
    const report = yield* service.runNow;
    const outcomes = {};
    for (const entry of report.entries) {
      const name = entry.threadId ?? entry.path.replaceAll(root, "$ROOT").replaceAll(base, "$BASE");
      outcomes[name] = `${entry.outcome}: ${entry.reason}`;
    }
    const left = group.threads.filter((thread) => existsSync(real(thread.path))).map((thread) => thread.id);
    if (existsSync(join(root, "repo/a")) !== true) throw new Error("the project is gone");
    return { ...group, outcomes, left };
  }).pipe(
    Effect.scoped,
    give(HostProcess.HomeDirectory, home),
    Effect.provide(
      Layer.mergeAll(GitVcsDriver.layer, Sqlite.layerMemory).pipe(
        Layer.provideMerge(ServerConfig.layerTest(root, base)),
        Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
      ),
    ),
  );
  return Effect.runPromise(program).finally(() => rmSync(top, { recursive: true, force: true }));
};

const groups = [];
for (const group of GROUPS) groups.push(await run(group));
writeFileSync(out, `${JSON.stringify(groups, null, 1)}\n`);
