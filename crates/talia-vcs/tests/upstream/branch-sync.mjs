// Runs upstream's WorktreeBranchSync over the threads of branch-sync.json, on
// real folders and links, and writes the commands it sends for each branch the
// worktree is found on to branch-sync.expected.json, where
// tests/it/branch_sync.rs compares talia-vcs with it. Threads, the dispatcher and
// git are stand-ins. Started by branch-sync.sh.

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
const DateTime = await importPackage("effect/DateTime");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");
const ThreadManagement = await importFile("src/orchestration-v2/ThreadManagementService.ts");
const ProjectionStore = await importFile("src/orchestration-v2/ProjectionStore.ts");
const Orchestrator = await importFile("src/orchestration-v2/Orchestrator.ts");
const Workflow = await importFile("src/git/GitWorkflowService.ts");
const BranchSync = await importFile("src/orchestration-v2/WorktreeBranchSync.ts");

const input = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "branch-sync.json"), "utf8"));
const root = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-branch-sync-")));
const folder = (name) => (name === null ? null : NodePath.join(root, name));
for (const name of ["wt", "other"]) NodeFS.mkdirSync(folder(name));
for (const [link, target] of Object.entries(input.links)) NodeFS.symlinkSync(folder(target), folder(link));

const time = (text) => (text === undefined ? null : DateTime.makeUnsafe(text));
const threads = input.threads.map((thread) => ({
  id: thread.id,
  worktreePath: folder(thread.worktree),
  branch: thread.branch,
  updatedAt: time(thread.updatedAt),
  archivedAt: time(thread.archivedAt),
  deletedAt: time(thread.deletedAt),
}));

let checkedOut = null;
let sent = [];
const dispatch = (command) =>
  Effect.suspend(() => {
    const { commandId, ...rest } = command;
    sent.push(rest);
    if (input.rejected.includes(command.threadId)) {
      return Effect.fail(
        new Orchestrator.OrchestratorDispatchError({ commandId, commandType: command.type, cause: "moved" }),
      );
    }
    const thread = threads.find((thread) => thread.id === command.threadId);
    thread.branch = command.branch;
    return Effect.succeed({ sequence: 1, storedEvents: [] });
  });

const layer = Layer.mergeAll(
  NodeServices.layer,
  Layer.succeed(ThreadManagement.ThreadManagementService, { dispatch }),
  Layer.succeed(ProjectionStore.ProjectionStoreV2, {
    getThreadWorktreePaths: () =>
      Effect.succeed(
        threads
          .filter((thread) => thread.deletedAt === null && thread.worktreePath !== null)
          .map((thread) => ({ threadId: thread.id, worktreePath: thread.worktreePath })),
      ),
    findThread: (id) => Effect.succeed(threads.find((thread) => thread.id === id) ?? null),
  }),
  Layer.succeed(Workflow.GitWorkflowService, { currentBranch: () => Effect.sync(() => checkedOut) }),
);

const program = Effect.gen(function* () {
  const reconcile = yield* BranchSync.makeReconcile;
  const answers = [];
  for (const branch of input.steps) {
    checkedOut = branch;
    sent = [];
    yield* reconcile({ cwd: folder("wt"), refName: branch });
    answers.push(sent);
  }
  return answers;
});

const answers = await Effect.runPromise(Effect.provide(program, layer));
NodeFS.writeFileSync(
  NodePath.join(here, "branch-sync.expected.json"),
  `${JSON.stringify(answers, null, 1).replaceAll(root, "$ROOT")}\n`,
);
NodeFS.rmSync(root, { recursive: true, force: true });
