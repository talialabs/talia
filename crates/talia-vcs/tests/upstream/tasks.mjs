// Runs upstream's TaskFolders service, with its real Git driver and stores,
// over the scripted repositories of tasks.json and writes what it answers and
// what it leaves on disk to tasks.expected.json, where tests/it/tasks.rs
// compares talia-vcs with it. Started by tasks.sh, which gives it a clean
// environment.

import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const server = NodePath.join(process.env.TALIA_UPSTREAM, "apps/server");
const importFile = (relative) => import(pathToFileURL(NodePath.join(server, relative)).href);
const requireFromServer = createRequire(NodePath.join(server, "package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const Effect = await importPackage("effect/Effect");
const Layer = await importPackage("effect/Layer");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");
const NodeCrypto = await importPackage("@effect/platform-node/NodeCrypto");
const GitVcsDriver = await importFile("src/vcs/GitVcsDriver.ts");
const ServerConfig = await importFile("src/config.ts");
const TaskFolders = await importFile("src/workspace/TaskFolders.ts");
const Writes = await importFile("src/workspace/LayoutCommandApprovalWrites.ts");
const Kit = await importFile("src/workspace/TaskFolders.testkit.ts");

const { repository, cases } = JSON.parse(
  NodeFS.readFileSync(NodePath.join(here, "tasks.json"), "utf8"),
);

async function record(test) {
  const root = NodeFS.realpathSync(
    NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-tasks-record-")),
  );
  const home = NodePath.join(root, "home");
  NodeFS.mkdirSync(home);
  NodeFS.writeFileSync(
    NodePath.join(home, ".gitconfig"),
    "[user]\n\tname = Parity\n\temail = parity@localhost\n[init]\n\tdefaultBranch = main\n",
  );
  const environment = {
    PATH: process.env.PATH,
    HOME: home,
    GIT_CONFIG_GLOBAL: NodePath.join(home, ".gitconfig"),
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_AUTHOR_DATE: "2026-01-01T00:00:00Z",
    GIT_COMMITTER_DATE: "2026-01-01T00:00:00Z",
    LANG: "C.UTF-8",
    TZ: "UTC",
    ROOT: root,
  };
  // Upstream's Git processes read the process environment.
  for (const key of Object.keys(process.env)) {
    if (key !== "TALIA_UPSTREAM") delete process.env[key];
  }
  Object.assign(process.env, environment);
  const sh = (lines, extra = {}) => {
    const done = NodeChildProcess.spawnSync("sh", ["-c", [...repository, ...lines].join("\n")], {
      cwd: root,
      env: { ...environment, ...extra },
      encoding: "utf8",
    });
    if (done.status !== 0) throw new Error(`${test.name}: ${done.stderr}`);
    return done.stdout;
  };
  sh(test.setup);
  const project = NodePath.join(root, test.root);
  const tracked = (names) =>
    names.map((name) => ({ path: NodePath.join(root, name), name: NodePath.basename(name) }));
  const state = { workspaceRoot: project, trackedFolders: tracked(test.tracked), thread: null };

  const steps = [];
  const program = Effect.gen(function* () {
    const folders = yield* TaskFolders.TaskFolders;
    const git = yield* GitVcsDriver.GitVcsDriver;
    const writes = yield* Writes.LayoutCommandApprovalWrites;
    const config = yield* ServerConfig.ServerConfig;
    const projectId = Kit.taskFoldersTestProjectId;
    let made = null;
    const clean = (value) =>
      JSON.parse(
        JSON.stringify(value ?? null)
          .replaceAll(config.worktreesDir, "{worktrees}")
          .replaceAll(root, "{root}")
          .replace(/-[0-9a-f]{16}(?![0-9a-f])/g, "-{hash}"),
      );
    const tree = (folder, into) => {
      if (!NodeFS.existsSync(folder)) return into;
      for (const name of NodeFS.readdirSync(folder).sort()) {
        if (name === ".git") continue;
        const path = NodePath.join(folder, name);
        const found = NodeFS.lstatSync(path);
        if (found.isSymbolicLink()) into[path] = `-> ${NodeFS.readlinkSync(path)}`;
        else if (!found.isDirectory()) into[path] = "file";
        else {
          const dotGit = NodePath.join(path, ".git");
          const linked = NodeFS.existsSync(dotGit) && NodeFS.statSync(dotGit).isFile();
          into[path] = linked
            ? `worktree on ${sh([`git -C '${path}' rev-parse --abbrev-ref HEAD`]).trim()}`
            : "folder";
          tree(path, into);
        }
      }
      return into;
    };
    const branches = () => {
      const all = {};
      for (const folder of [project, ...state.trackedFolders.map((f) => f.path)].concat(
        NodeFS.readdirSync(project).map((name) => NodePath.join(project, name)),
      )) {
        const git = NodePath.join(folder, ".git");
        if (!NodeFS.existsSync(git) || !NodeFS.statSync(git).isDirectory()) continue;
        all[folder] = sh([`git -C '${folder}' for-each-ref --format='%(refname:short)' refs/heads`])
          .split("\n")
          .filter(Boolean);
      }
      return all;
    };

    for (const step of test.steps) {
      const run = Effect.gen(function* () {
        if (step.create) {
          const answer = yield* folders.createForProjectFolder(
            { cwd: project, path: null, ...step.create },
            { projectCommands: "permitted" },
          );
          if (answer !== null) {
            made = answer.worktree;
            state.thread = { worktreePath: made.path, branch: made.refName };
          }
          return answer;
        }
        if (step.add) {
          return yield* folders.addRepository({
            threadId: "thread:tasks",
            repositoryPath: NodePath.join(root, step.add),
          });
        }
        if (step.read) {
          return yield* folders.find(step.read === "project" ? made.path : project);
        }
        if (step.remove) {
          const taskFolder = yield* folders.find(made.path);
          return yield* folders.removeWorktree({
            cwd: project,
            path: step.remove.path === "root" ? taskFolder.root : made.path,
            force: step.remove.force,
            projectCommands: "permitted",
          });
        }
        if (step.undo) {
          // As CheckpointRollbackService.ts:307-325 calls it. The user reads only
          // that the undo failed.
          const taskFolder = yield* folders.find(made.path);
          return yield* folders
            .restore({
              taskFolder,
              branch: made.refName,
              projectCommands: "permitted",
              recreate: (checkout) =>
                git.pruneWorktrees({ cwd: checkout.repositoryPath }).pipe(
                  Effect.andThen(
                    git.createWorktree(
                      {
                        cwd: checkout.repositoryPath,
                        refName: made.refName,
                        path: checkout.worktreePath,
                      },
                      { refreshIndexBeforeReturning: true },
                    ),
                  ),
                ),
            })
            .pipe(Effect.as(null), Effect.mapError(() => ({ detail: "failed" })));
        }
        if (step.layoutCommands) return yield* folders.layoutCommands(projectId);
        if (step.approve) {
          const { commands } = yield* folders.layoutCommands(projectId);
          for (const { kind, command } of commands) {
            yield* writes.set({ projectId, kind, command });
          }
          return null;
        }
        if (step.track) {
          state.trackedFolders = tracked(step.track);
          return null;
        }
        return sh([step.sh], { WORKTREE: made?.path ?? "" });
      });
      const outcome = yield* run.pipe(
        Effect.match({
          onFailure: (error) => ({ error: error.detail ?? String(error.message) }),
          onSuccess: (answer) => ({ answer }),
        }),
      );
      steps.push(
        clean({ ...outcome, tree: tree(config.worktreesDir, {}), branches: branches() }),
      );
    }
  });
  const layer = Kit.layerTaskFoldersWithGit(state).pipe(
    Layer.provideMerge(
      GitVcsDriver.layer.pipe(
        Layer.provideMerge(ServerConfig.layerTest(process.cwd(), { prefix: "talia-tasks-" })),
        Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
      ),
    ),
  );
  try {
    await Effect.runPromise(program.pipe(Effect.provide(layer), Effect.scoped));
  } finally {
    NodeFS.rmSync(root, { recursive: true, force: true });
  }
  return steps;
}

const recorded = {};
for (const test of cases) {
  process.env.TALIA_UPSTREAM ??= "";
  recorded[test.name] = await record(test);
}
NodeFS.writeFileSync(
  NodePath.join(here, "tasks.expected.json"),
  `${JSON.stringify(recorded, null, 2)}\n`,
);
