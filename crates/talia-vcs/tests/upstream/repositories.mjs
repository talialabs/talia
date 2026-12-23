// Asks upstream's WorkspaceFolders for the repositories of the threads that
// repositories.json names, as its checkpoints do (`repositoryScopes`), and
// writes the answers to repositories.expected.json, where
// tests/it/repositories.rs compares talia-vcs with them. Started by
// repositories.sh, which gives it a clean environment.

import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
const server = NodePath.join(upstream, "apps/server");
const importFile = (relative) => import(pathToFileURL(NodePath.join(upstream, relative)).href);
const requireFromServer = createRequire(NodePath.join(server, "package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const Effect = await importPackage("effect/Effect");
const Option = await importPackage("effect/Option");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");
const HostProcess = await importFile("packages/shared/src/HostProcess.ts");
const ProjectStore = await importFile("apps/server/src/orchestration-v2/ProjectStore.ts");
const TaskFolderStore = await importFile("apps/server/src/workspace/TaskFolderStore.ts");
const GitVcsDriver = await importFile("apps/server/src/vcs/GitVcsDriver.ts");
const Folders = await importFile("apps/server/src/workspace/WorkspaceFolders.ts");

const cases = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "repositories.json"), "utf8"));
const root = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-repos-")));
const at = (name) => NodePath.join(root, name);
try {
  const home = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-home-"));
  NodeFS.writeFileSync(
    NodePath.join(home, ".gitconfig"),
    "[user]\n\tname = Parity\n\temail = parity@localhost\n[init]\n\tdefaultBranch = main\n",
  );
  NodeChildProcess.execFileSync("bash", ["-ec", cases.setup.join("\n")], {
    cwd: root,
    env: { PATH: process.env.PATH, HOME: home, GIT_CONFIG_NOSYSTEM: "1", LANG: "C.UTF-8" },
    stdio: ["ignore", "inherit", "inherit"],
  });
  const projects = {
    get: (id) =>
      Effect.succeed(
        Option.map(Option.fromNullishOr(cases.projects[id]), (project) => ({
          projectId: id,
          workspaceRoot: at(project.root),
          trackedFolders: project.tracked.map((name) => ({ path: at(name), name })),
        })),
      ),
  };
  const { taskFolder } = cases;
  const task = {
    root: at(taskFolder.root),
    projectId: taskFolder.project,
    projectRoot: at(cases.projects[taskFolder.project].root),
    anchor: at(cases.projects[taskFolder.project].root),
    projectPath: at(taskFolder.root),
    projectIsWorktree: false,
    repositories: Object.entries(taskFolder.repositories).map(([name, source]) => ({
      name,
      repositoryPath: at(source),
      worktreePath: at(`${taskFolder.root}/${name}`),
    })),
  };
  const tasks = {
    findContaining: (target) =>
      Effect.succeed(`${target}/`.startsWith(`${task.root}/`) ? task : null),
  };
  const answers = {};
  for (const [name, [projectId, worktree]] of Object.entries(cases.asked)) {
    const input = { projectId, worktreePath: worktree === null ? null : at(worktree) };
    answers[name] = await Effect.runPromise(
      Effect.gen(function* () {
        const workspace = yield* Folders.WorkspaceFolders;
        const { folders } = yield* workspace.forThread(input);
        const submodules = yield* workspace.submodules({ ...input, folders });
        return [...folders.filter((folder) => folder.isGitRepository), ...submodules].map(
          (folder) => ({
            name: folder.name,
            path: folder.path,
            repositoryPath: folder.repositoryPath ?? folder.path,
          }),
        );
      }).pipe(
        Effect.provide(Folders.layer),
        Effect.provideService(ProjectStore.ProjectStoreV2, projects),
        Effect.provideService(TaskFolderStore.TaskFolderStore, tasks),
        // Only the list of folders asks it.
        Effect.provideService(GitVcsDriver.GitVcsDriver, {}),
        Effect.provideService(HostProcess.HomeDirectory, home),
        Effect.provide(NodeServices.layer),
      ),
    );
  }
  const text = JSON.stringify(answers, null, 1).replaceAll(root, "$ROOT");
  NodeFS.writeFileSync(NodePath.join(here, "repositories.expected.json"), `${text}\n`);
  NodeFS.rmSync(home, { recursive: true, force: true });
} finally {
  NodeFS.rmSync(root, { recursive: true, force: true });
}
