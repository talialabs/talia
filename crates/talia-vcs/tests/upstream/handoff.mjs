// Runs upstream's WorktreeMcpService over the scripted repositories of
// handoff.json, with its real Git driver, and writes what it answers and what
// it leaves behind to handoff.expected.json, where tests/it/handoff.rs compares
// talia-vcs with it. Threads, projects and settings are stand-ins. Started by
// handoff.sh, which gives it a clean environment.

import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
const server = NodePath.join(upstream, "apps/server");
const importFile = (relative) => import(pathToFileURL(NodePath.join(server, relative)).href);
const requireFromServer = createRequire(NodePath.join(server, "package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const Effect = await importPackage("effect/Effect");
const Layer = await importPackage("effect/Layer");
const Option = await importPackage("effect/Option");
const DateTime = await importPackage("effect/DateTime");
const SecureRandom = await importPackage("effect/crypto/SecureRandom");
const ManagedRuntime = await importPackage("effect/ManagedRuntime");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");
const NodeCrypto = await importPackage("@effect/platform-node/NodeCrypto");
const Contracts = await import(
  pathToFileURL(NodePath.join(upstream, "packages/contracts/src/index.ts")).href
);
const GitVcsDriver = await importFile("src/vcs/GitVcsDriver.ts");
const ServerConfig = await importFile("src/config.ts");
const ServerSettings = await importFile("src/serverSettings.ts");
const ThreadManagement = await importFile("src/orchestration-v2/ThreadManagementService.ts");
const Projects = await importFile("src/project/ProjectService.ts");
const SetupScripts = await importFile("src/project/ProjectSetupScriptRunner.ts");
const Workflow = await importFile("src/git/GitWorkflowService.ts");
const Broadcaster = await importFile("src/vcs/VcsStatusBroadcaster.ts");
const TaskFolders = await importFile("src/workspace/TaskFolders.ts");
const Worktrees = await importFile("src/mcp/WorktreeMcpService.ts");
const HostProcess = await import(
  pathToFileURL(NodePath.join(upstream, "packages/shared/src/HostProcess.ts")).href
);

const { prelude, snapshot, cases } = JSON.parse(
  NodeFS.readFileSync(NodePath.join(here, "handoff.json"), "utf8"),
);

async function record(test) {
  const root = NodeFS.realpathSync(
    NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-handoff-record-")),
  );
  const home = NodePath.join(root, "home");
  const repo = NodePath.join(root, "project");
  NodeFS.mkdirSync(home);
  NodeFS.mkdirSync(repo);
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
  };
  // Upstream's Git processes read the process environment.
  for (const key of Object.keys(process.env)) {
    if (key !== "TALIA_UPSTREAM") delete process.env[key];
  }
  Object.assign(process.env, environment);
  const sh = (lines) =>
    NodeChildProcess.spawnSync("sh", ["-c", lines.join("\n")], {
      cwd: repo,
      env: environment,
      encoding: "utf8",
    }).stdout;
  sh(["set -e", ...prelude, ...(test.setup ?? [])]);

  const coreRuntime = ManagedRuntime.make(
    GitVcsDriver.layer.pipe(
      Layer.provideMerge(ServerConfig.layerTest(repo, NodePath.join(root, "t3"))),
      Layer.provideMerge(Layer.succeed(HostProcess.HomeDirectory, home)),
      Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
    ),
  );
  const core = await coreRuntime.runPromise(
    Effect.gen(function* () {
      return yield* GitVcsDriver.GitVcsDriver;
    }),
  );

  const threadId = "thread:handoff";
  let reads = 0;
  const thread = () => {
    const change = { ...test.thread, ...(reads++ > 1 ? test.meanwhile : {}) };
    return {
      id: threadId,
      projectId: "project:handoff",
      runtimeMode: test.runtimeMode ?? "full-access",
      interactionMode: "default",
      worktreePath: change.worktreePath ?? null,
      branch: null,
      archivedAt: change.archived ? DateTime.makeUnsafe(0) : null,
      deletedAt: null,
      linkOrigin: undefined,
    };
  };
  let command = null;
  const bound = Layer.succeed(ThreadManagement.ThreadManagementService, {
    getThreadRecords: () => Effect.sync(() => ({ thread: thread() })),
    dispatch: (sent) =>
      Effect.suspend(() => {
        command = sent;
        if (test.refuses !== undefined) {
          return Effect.fail({ _tag: "OrchestratorDispatchError", cause: test.refuses });
        }
        const message = sent.continuation?.messageId;
        const payload = { userMessageId: message, status: "queued" };
        return Effect.succeed({
          storedEvents: message === undefined ? [] : [{ event: { type: "run.created", payload } }],
        });
      }),
  });
  const project = { id: "project:handoff", workspaceRoot: repo, scripts: [] };
  const workflow = {
    localStatus: ({ cwd }) =>
      core
        .statusDetailsLocal(cwd)
        .pipe(Effect.map((status) => ({ isRepo: status.isRepo, refName: status.branch }))),
    listLocalBranchNames: (cwd) => core.listLocalBranchNames(cwd),
    listRefs: (input) => core.listRefs(input),
    fetchWorktreeBaseCommit: (input) => core.fetchWorktreeBaseCommit(input),
    createWorktree: (input) => core.createWorktree(input),
    removeWorktree: (input) => core.removeWorktree(input),
    deleteLocalBranch: (input) => core.deleteLocalBranch(input),
  };
  const settings = Contracts.DEFAULT_SERVER_SETTINGS;
  const dependencies = Layer.mergeAll(
    bound,
    Layer.succeed(Projects.ProjectService, { getById: () => Effect.succeed(Option.some(project)) }),
    Layer.succeed(ServerSettings.ServerSettingsService, {
      managedPolicy: undefined,
      getSettings: Effect.succeed({ ...settings, newWorktreesStartFromOrigin: false }),
    }),
    Layer.succeed(Workflow.GitWorkflowService, workflow),
    Layer.succeed(SetupScripts.ProjectSetupScriptRunner, {
      runForThread: () => Effect.succeed({ status: "no-script" }),
    }),
    Layer.succeed(Broadcaster.VcsStatusBroadcaster, { refreshStatus: () => Effect.void }),
    Layer.succeed(TaskFolders.TaskFolders, { plan: () => Effect.succeed(null) }),
    Layer.succeed(SecureRandom.SecureRandom, {
      uuidV4: () => Effect.succeed("00000000-0000-4000-8000-000000000000"),
    }),
    NodeServices.layer,
  );
  const runtime = ManagedRuntime.make(Worktrees.layer.pipe(Layer.provide(dependencies)));
  const scope = {
    thread: { threadId, providerSessionId: "session:1", providerInstanceId: "claudeAgent" },
    capabilities: new Set(["worktree"]),
  };
  const answer = await runtime.runPromise(
    Effect.gen(function* () {
      const service = yield* Worktrees.WorktreeMcpService;
      return yield* service.handoff(scope, test.input, test.run ?? null).pipe(
        Effect.match({
          onFailure: (error) => ({ error: { code: error.code, message: error.message } }),
          onSuccess: (value) => ({ ok: value }),
        }),
      );
    }),
  );
  const after = sh(snapshot);
  await runtime.dispose();
  await coreRuntime.dispose();
  const recorded = JSON.parse(
    JSON.stringify({ answer, command, after }).replaceAll(root, "{root}"),
  );
  NodeFS.rmSync(root, { recursive: true, force: true });
  return recorded;
}

const expected = {};
for (const test of cases) {
  expected[test.name] = await record(test);
  const { answer } = expected[test.name];
  console.log(`${test.name}: ${answer.ok ? "moved" : answer.error.message}`);
}
NodeFS.writeFileSync(
  NodePath.join(here, "handoff.expected.json"),
  `${JSON.stringify(expected, null, 1)}\n`,
);
