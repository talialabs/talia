// Runs upstream's WorkspaceFolders.scan over the folders that scan.json makes
// and writes what it answers to scan.expected.json, where tests/it/scan.rs
// compares talia-vcs with it. Started by scan.sh, which gives it a clean
// environment.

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
const Exit = await importPackage("effect/Exit");
const Cause = await importPackage("effect/Cause");
const Schema = await importPackage("effect/Schema");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");
const Contracts = await importFile("packages/contracts/src/index.ts");
const HostProcess = await importFile("packages/shared/src/HostProcess.ts");
const ProjectStore = await importFile("apps/server/src/orchestration-v2/ProjectStore.ts");
const TaskFolderStore = await importFile("apps/server/src/workspace/TaskFolderStore.ts");
const GitVcsDriver = await importFile("apps/server/src/vcs/GitVcsDriver.ts");
const Folders = await importFile("apps/server/src/workspace/WorkspaceFolders.ts");

const { setup, scans } = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "scan.json"), "utf8"));
const root = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-scan-")));
try {
  const home = NodePath.join(root, "home");
  NodeFS.mkdirSync(home);
  NodeFS.writeFileSync(
    NodePath.join(home, ".gitconfig"),
    "[user]\n\tname = Parity\n\temail = parity@localhost\n[init]\n\tdefaultBranch = main\n",
  );
  NodeChildProcess.execFileSync("bash", ["-ec", setup.join("\n")], {
    cwd: root,
    env: { PATH: process.env.PATH, HOME: home, GIT_CONFIG_NOSYSTEM: "1", LANG: "C.UTF-8" },
    stdio: ["ignore", "inherit", "inherit"],
  });
  const answers = {};
  for (const [name, folder] of Object.entries(scans)) {
    const scan = Effect.gen(function* () {
      const input = yield* Schema.decodeUnknownEffect(Contracts.WorkspaceScanFoldersInput)({
        workspaceRoot: folder.replace("$ROOT", root),
      });
      const found = yield* Folders.WorkspaceFolders.pipe(
        Effect.flatMap((folders) => folders.scan(input)),
      );
      return yield* Schema.encodeEffect(Contracts.WorkspaceScanFoldersResult)(found);
    });
    const exit = await Effect.runPromiseExit(
      scan.pipe(
        Effect.provide(Folders.layer),
        // A scan asks none of them.
        Effect.provideService(ProjectStore.ProjectStoreV2, {}),
        Effect.provideService(TaskFolderStore.TaskFolderStore, {}),
        Effect.provideService(GitVcsDriver.GitVcsDriver, {}),
        Effect.provideService(HostProcess.HomeDirectory, home),
        Effect.provide(NodeServices.layer),
      ),
    );
    answers[name] = Exit.isSuccess(exit) ? exit.value : { error: Cause.squash(exit.cause) };
  }
  const text = JSON.stringify(answers, null, 1).replaceAll(root, "$ROOT");
  NodeFS.writeFileSync(NodePath.join(here, "scan.expected.json"), `${text}\n`);
} finally {
  NodeFS.rmSync(root, { recursive: true, force: true });
}
