// Runs upstream's `autoPullProjects` over the repositories that auto-pull.json
// makes and writes what became of each project's folder to
// auto-pull.expected.json, where tests/it/auto_pull.rs compares talia with it.
// Git is real; the projects and settings are given. Started by auto-pull.sh.

import { execFileSync } from "node:child_process";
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
const Contracts = await importFile("../../packages/contracts/src/index.ts");
const ServerConfig = await importFile("src/config.ts");
const VcsProcess = await importFile("src/vcs/VcsProcess.ts");
const VcsDriverRegistry = await importFile("src/vcs/VcsDriverRegistry.ts");
const GitVcsDriver = await importFile("src/vcs/GitVcsDriver.ts");
const Workflow = await importFile("src/git/GitWorkflowService.ts");
const Startup = await importFile("src/serverRuntimeStartup.ts");

const input = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "auto-pull.json"), "utf8"));
const root = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-auto-pull-")));
const at = (name) => NodePath.join(root, name);
const sh = (line) =>
  execFileSync("/bin/bash", ["-euc", line], { cwd: root, env: process.env, stdio: ["ignore", "pipe", "pipe"] })
    .toString();
input.setup.forEach(sh);

const settings = {
  ...Contracts.DEFAULT_SERVER_SETTINGS,
  defaultAutoPull: true,
  projectSettingsOverrides: Object.fromEntries(input.disabled.map((id) => [id, { defaultAutoPull: false }])),
};
const projects = input.projects.map((project) => ({ id: project.id, workspaceRoot: at(project.folder) }));

const platform = Layer.mergeAll(NodeServices.layer, NodeCrypto.layer);
const layer = Workflow.layerGitOnly.pipe(
  Layer.provide(VcsDriverRegistry.layer),
  Layer.provideMerge(GitVcsDriver.layer),
  Layer.provideMerge(VcsProcess.layer),
  Layer.provideMerge(
    ServerConfig.layerTest(root, { prefix: "talia-auto-pull-" }).pipe(Layer.provide(platform)),
  ),
  Layer.provideMerge(platform),
);

await Effect.runPromise(Effect.scoped(Effect.provide(Startup.autoPullProjects(projects, settings), layer)));

const state = (folder) => {
  if (!NodeFS.existsSync(at(folder))) return "missing";
  try {
    const head = sh(`git -C ${folder} log -1 --format=%s`).trim();
    const changes = sh(`git -C ${folder} status --porcelain --untracked-files=all`);
    return { head, changes };
  } catch {
    return "not a repository";
  }
};
const answers = Object.fromEntries(input.projects.map((project) => [project.id, state(project.folder)]));
NodeFS.writeFileSync(NodePath.join(here, "auto-pull.expected.json"), `${JSON.stringify(answers, null, 1)}\n`);
NodeFS.rmSync(root, { recursive: true, force: true });
