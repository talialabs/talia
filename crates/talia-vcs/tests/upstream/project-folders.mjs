// Asks upstream's WorkspaceFolders for the folders of the projects that
// project-folders.json names: `discoverFolders`, what is found inside each, and
// `projectFolders`, that and what someone added, which is what a move checks
// for uncommitted work. The answers go to project-folders.expected.json, where
// tests/it/project_folders.rs compares talia-vcs with them. Started by
// project-folders.sh, which gives it a clean environment.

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
const NodeServices = await importPackage("@effect/platform-node/NodeServices");
const HostProcess = await importFile("packages/shared/src/HostProcess.ts");
const Folders = await importFile("apps/server/src/workspace/WorkspaceFolders.ts");

const cases = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "project-folders.json"), "utf8"));
const temporary = (name) =>
  NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), name)));
const root = temporary("talia-folders-");
const home = temporary("talia-home-");
const at = (name) => NodePath.join(root, name);
try {
  NodeFS.writeFileSync(
    NodePath.join(home, ".gitconfig"),
    "[user]\n\tname = Parity\n\temail = parity@localhost\n[init]\n\tdefaultBranch = main\n",
  );
  NodeChildProcess.execFileSync("bash", ["-ec", cases.setup.join("\n")], {
    cwd: root,
    env: { PATH: process.env.PATH, HOME: home, GIT_CONFIG_NOSYSTEM: "1", LANG: "C.UTF-8" },
    stdio: ["ignore", "inherit", "inherit"],
  });
  const run = (effect) =>
    Effect.runPromise(
      effect.pipe(
        Effect.provideService(HostProcess.HomeDirectory, home),
        Effect.provide(NodeServices.layer),
      ),
    );
  const answers = {};
  for (const [name, project] of Object.entries(cases.projects)) {
    const workspaceRoot = at(project.root);
    const trackedFolders = project.stored.map((folder) => ({ ...folder, path: at(folder.path) }));
    answers[name] = {
      found: await run(Folders.discoverFolders(workspaceRoot)),
      all: await run(Folders.projectFolders({ workspaceRoot, trackedFolders })),
    };
  }
  const text = JSON.stringify(answers, null, 1).replaceAll(root, "$ROOT");
  NodeFS.writeFileSync(NodePath.join(here, "project-folders.expected.json"), `${text}\n`);
} finally {
  NodeFS.rmSync(home, { recursive: true, force: true });
  NodeFS.rmSync(root, { recursive: true, force: true });
}
