// Records what upstream's `ThreadWorkspaceService.moveWorkspace` answers and
// sends, for tests/it/moves.rs. The threads, the projects, git and the
// scheduled tasks are stand-ins; the folders are real.
//
//   . scripts/upstream-env.sh
//   node crates/talia-projects/upstream/make-move.mjs
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { load } from "./lib.mjs";

const temp = NodeFS.realpathSync(
  NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-move-fixtures-")),
);
// One home for all cases: upstream reads it once.
const home = NodePath.join(temp, "home");
process.env.HOME = home;
delete process.env.XDG_RUNTIME_DIR;

const Effect = await load("node_modules/effect/dist/Effect.js");
const Layer = await load("node_modules/effect/dist/Layer.js");
const Schema = await load("node_modules/effect/dist/Schema.js");
const Option = await load("node_modules/effect/dist/Option.js");
const DateTime = await load("node_modules/effect/dist/DateTime.js");
const References = await load("node_modules/effect/dist/References.js");
const { TestClock } = await load("node_modules/effect/dist/testing/index.js");
const NodeServices = await load("node_modules/@effect/platform-node/dist/NodeServices.js");
const NodeCrypto = await load("node_modules/@effect/platform-node/dist/NodeCrypto.js");
const Contracts = await load("node_modules/@t3tools/contracts/src/index.ts");
const Fixtures = await load("testkit/PersistenceFixtures.ts");
const ServerConfig = await load("src/config.ts");
const Git = await load("src/vcs/GitVcsDriver.ts");
const Workflow = await load("src/git/GitWorkflowService.ts");
const Projects = await load("src/project/ProjectService.ts");
const Managed = await load("src/project/ManagedProjectFolders.ts");
const Workspace = await load("src/project/ThreadWorkspaceService.ts");
const Threads = await load("src/orchestration-v2/ThreadManagementService.ts");
const Orchestrator = await load("src/orchestration-v2/Orchestrator.ts");
const Schedules = await load("src/scheduledTasks/ScheduledTaskService.ts");

const NOW = Date.UTC(2026, 8, 28, 23, 30);
const encode = (schema, value) => Schema.encodeSync(Schema.toCodecJson(schema))(value);
/** What `ws.ts` answers for a failed call. */
const refused = (cause) =>
  encode(
    Contracts.OrchestrationDispatchCommandError,
    new Contracts.OrchestrationDispatchCommandError({ message: cause.message, cause }),
  );

const thread = (id, overrides = {}) =>
  Fixtures.makeThread(id, DateTime.makeUnsafe(NOW - 60_000), {
    projectId: "project-one",
    title: `Title of ${id}`,
    worktreePath: null,
    ...overrides,
  });
const lineage = (relationshipToParent, sideChat) => ({
  lineage: {
    parentThreadId: "thread-parent",
    relationshipToParent,
    rootThreadId: "thread-parent",
    ...(sideChat ? { sideChat: true } : {}),
  },
});
const handoff = (state) => ({
  handoff: {
    state,
    handoffId: "handoff-1",
    environmentId: "environment-other",
    label: "the laptop",
    ...(state === "departed" ? { threadId: "thread-there" } : {}),
    ...(state === "failed" ? { lastError: "no" } : {}),
  },
});
const running = (id) => [
  Fixtures.makeRun(id, `run:${id}`, DateTime.makeUnsafe(NOW), { status: "running" }),
];

const projectsOf = () => [
  { id: "project-one", workspaceRoot: "{base}/one" },
  { id: "project-two", workspaceRoot: "{base}/two" },
  { id: "project-archived", workspaceRoot: "{base}/archived", archivedAt: new Date(NOW) },
];
const scratch = { id: "project-scratch", workspaceRoot: "{base}/scratch" };

const to = {
  project: (projectId) => ({ type: "project", projectId }),
  scratch: { type: "scratch" },
  directory: (path) => ({ type: "directory", path }),
  repair: (path) => ({ type: "project-directory", path }),
};

const inTree = () => thread("thread-main", { worktreePath: "{base}/tree", branch: "feature" });
const cases = [
  { why: "no such thread", threads: [], target: to.project("project-one") },
  { why: "a deleted thread", threads: [thread("thread-main", { deletedAt: DateTime.makeUnsafe(NOW) })], target: to.project("project-one") },
  { why: "an archived thread", threads: [thread("thread-main", { archivedAt: DateTime.makeUnsafe(NOW) })], target: to.project("project-one") },
  { why: "a subagent", threads: [thread("thread-main", lineage("subagent"))], target: to.project("project-two") },
  { why: "a thread on its way to another machine", threads: [thread("thread-main", handoff("pending"))], target: to.project("project-two") },
  { why: "a thread that left", threads: [thread("thread-main", handoff("departed"))], target: to.project("project-two") },
  { why: "a move that failed", threads: [thread("thread-main", handoff("failed"))], target: to.project("project-two") },
  { why: "a side chat to another project", threads: [thread("thread-main", lineage("fork", true))], target: to.project("project-two") },
  { why: "a side chat to No project", threads: [thread("thread-main", lineage("fork", true))], target: to.scratch },
  { why: "a side chat to a folder", threads: [thread("thread-main", lineage("fork", true))], folders: ["{base}/tree"], target: to.directory("{base}/tree") },
  { why: "a busy thread", threads: [inTree()], runs: { "thread-main": running("thread-main") }, target: to.project("project-one") },
  { why: "a checkpoint being saved", threads: [inTree()], capture: ["thread-main"], target: to.project("project-one") },
  { why: "no such project", threads: [inTree()], target: to.project("project-none") },
  { why: "an archived project", threads: [inTree()], target: to.project("project-archived") },
  { why: "a relative folder", threads: [inTree()], target: to.directory("tree") },
  { why: "a folder that is not there", threads: [inTree()], target: to.directory("{base}/missing") },
  { why: "another folder", threads: [thread("thread-main")], folders: ["{base}/tree"], target: to.directory("{base}/tree") },
  { why: "a folder under the home", threads: [thread("thread-main")], folders: ["{home}/work"], target: to.directory("~/work") },
  { why: "a folder through a link", threads: [thread("thread-main")], folders: ["{base}/tree"], link: ["{base}/tree", "{base}/link"], target: to.directory("{base}/link") },
  { why: "back to the project", threads: [inTree()], target: to.project("project-one") },
  { why: "to another project", threads: [inTree()], target: to.project("project-two") },
  { why: "to No project", threads: [thread("thread-main")], target: to.scratch },
  { why: "No project with its folder", threads: [thread("thread-main", { projectId: "project-scratch", worktreePath: "{base}/scratch/work" })], folders: ["{base}/scratch/work"], target: to.scratch },
  { why: "No project with its folder gone", threads: [thread("thread-main", { projectId: "project-scratch", worktreePath: "{base}/scratch/gone" })], target: to.scratch },
  { why: "a refusal of the orchestrator", threads: [inTree()], dispatch: "The thread's workspace changed. Try again.", target: to.project("project-one") },
  { why: "another failure of the orchestrator", threads: [inTree()], dispatch: {}, target: to.project("project-one") },
  { why: "tasks that do not move", threads: [inTree()], tasksFail: true, target: to.project("project-two") },
  { why: "a repair of a worktree", threads: [inTree()], target: to.repair("{base}/two-moved"), folders: ["{base}/two-moved"] },
  { why: "a repair of No project", threads: [thread("thread-main", { projectId: "project-scratch" })], target: to.repair("{base}/moved"), folders: ["{base}/moved"] },
  {
    why: "a repair beside a busy thread",
    threads: [thread("thread-main"), thread("thread-busy")],
    runs: { "thread-busy": running("thread-busy") },
    folders: ["{base}/moved"],
    gone: ["{base}/one"],
    target: to.repair("{base}/moved"),
  },
  {
    why: "a repair beside an archived thread that is saved",
    threads: [thread("thread-main"), thread("thread-old", { archivedAt: DateTime.makeUnsafe(NOW) })],
    capture: ["thread-old"],
    folders: ["{base}/moved"],
    gone: ["{base}/one"],
    target: to.repair("{base}/moved"),
  },
  {
    why: "a repair",
    threads: [
      thread("thread-main"),
      thread("thread-old", { archivedAt: DateTime.makeUnsafe(NOW) }),
      thread("thread-other"),
      thread("thread-sub", lineage("subagent")),
      thread("thread-tree", { worktreePath: "{base}/tree" }),
    ],
    runs: { "thread-sub": running("thread-sub"), "thread-tree": running("thread-tree") },
    folders: ["{base}/moved", "{base}/tree"],
    gone: ["{base}/one"],
    target: to.repair("{base}/moved"),
  },
];

let count = 0;
const run = async (world) => {
  const base = NodePath.join(temp, `case-${++count}`, "t3");
  NodeFS.mkdirSync(base, { recursive: true });
  NodeFS.mkdirSync(home, { recursive: true });
  const at = (path) =>
    path === null
      ? null
      : NodePath.normalize(path.replace("{base}", base).replace("{home}", home));
  const calls = [];
  const rows = [...projectsOf(), { ...scratch }].map((row) => ({
    ...row,
    workspaceRoot: at(row.workspaceRoot),
  }));
  for (const row of rows) {
    if (!(world.gone ?? []).some((gone) => at(gone) === row.workspaceRoot)) {
      NodeFS.mkdirSync(row.workspaceRoot, { recursive: true });
    }
  }
  for (const folder of world.folders ?? []) NodeFS.mkdirSync(at(folder), { recursive: true });
  if (world.link) NodeFS.symlinkSync(at(world.link[0]), at(world.link[1]));
  // The threads as the database holds them, before the home gets its name.
  const given = world.threads.map((value) => encode(Contracts.OrchestrationV2AppThread, value));
  for (const value of world.threads) value.worktreePath = at(value.worktreePath);
  const runsOf = (id) => world.runs?.[id] ?? [];
  const threads = Layer.mock(Threads.ThreadManagementService)({
    getThreadShell: (id) =>
      Effect.succeed(world.threads.find((value) => value.id === id) ?? null),
    getThreadRecords: (id) =>
      Effect.succeed({
        thread: world.threads.find((value) => value.id === id),
        runs: runsOf(id),
        runtimeRequests: [],
      }),
    getWorkspaceMoveBlocker: (records) =>
      Effect.succeed(
        Orchestrator.threadHasUnfinishedWork(records)
          ? "unfinished-work"
          : (world.capture ?? []).includes(records.thread.id)
            ? "checkpoint-capture"
            : null,
      ),
    hasUnsettledCheckpointCapture: (id) =>
      Effect.succeed((world.capture ?? []).includes(id)),
    getShellSnapshot: ({ projectId }) => {
      const here = world.threads.filter(
        (value) => value.projectId === projectId && value.deletedAt === null,
      );
      return Effect.succeed({
        threads: here.filter((value) => value.archivedAt === null),
        archivedThreads: here.filter((value) => value.archivedAt !== null),
      });
    },
    dispatch: (command) => {
      calls.push({ dispatch: command });
      return world.dispatch === undefined
        ? Effect.succeed({ sequence: 1, storedEvents: [] })
        : Effect.fail(
            new Orchestrator.OrchestratorDispatchError({
              commandId: command.commandId,
              commandType: command.type,
              cause: world.dispatch,
            }),
          );
    },
  });
  const projects = Layer.mock(Projects.ProjectService)({
    getById: (id) => Effect.succeed(Option.fromUndefinedOr(rows.find((row) => row.id === id))),
    getByWorkspaceRoot: (root) =>
      Effect.succeed(Option.fromUndefinedOr(rows.find((row) => row.workspaceRoot === root))),
    bootstrap: (input) =>
      Effect.succeed({
        project:
          rows.find((row) => row.workspaceRoot === input.workspaceRoot) ??
          { id: input.projectId, workspaceRoot: input.workspaceRoot },
        created: false,
      }),
    // The guard of `expectedMissingWorkspaceRoot` is in `ProjectService.update`
    // itself, which is not run here: only that it is asked for.
    update: (input) => {
      calls.push({ update: input });
      return Effect.succeed({ id: input.projectId, workspaceRoot: input.workspaceRoot });
    },
  });
  const schedules = Layer.mock(Schedules.ScheduledTaskService)({
    moveThreadTasks: (input) => {
      calls.push({ moveThreadTasks: input });
      return world.tasksFail
        ? Effect.fail(new Contracts.ScheduledTaskError({ message: "no" }))
        : Effect.void;
    },
  });
  const git = Layer.mock(Git.GitVcsDriver)({
    readConfigValue: () => Effect.succeed(null),
    execute: () => Effect.succeed({ exitCode: 0, stdout: "", stderr: "" }),
  });
  const gitWorkflow = Layer.mock(Workflow.GitWorkflowService)({
    repositoryRoot: () => Effect.succeed(null),
  });
  const layer = Workspace.layer.pipe(
    Layer.provideMerge(Managed.layer),
    Layer.provide(Layer.mergeAll(gitWorkflow, git, projects, threads, schedules)),
    Layer.provide(ServerConfig.layerTest(temp, base)),
    Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
  );
  const result = await Effect.gen(function* () {
    yield* TestClock.setTime(NOW);
    const workspace = yield* Workspace.ThreadWorkspaceService;
    const input = {
      threadId: "thread-main",
      target: world.target.path === undefined
        ? world.target
        : { ...world.target, path: world.target.path.replace("{base}", base) },
    };
    return yield* workspace.moveWorkspace(input).pipe(
      Effect.map((success) => ({ success })),
      Effect.catch((error) => Effect.succeed({ failure: refused(error) })),
    );
  }).pipe(
    Effect.provide(Layer.merge(layer, TestClock.layer())),
    Effect.provideService(References.MinimumLogLevel, "None"),
    Effect.runPromise,
  );
  const anonymous = (value) =>
    JSON.parse(
      JSON.stringify(value)
        .replaceAll(base, "{base}")
        .replaceAll(home, "{home}")
        .replace(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}/g, "{id}"),
    );
  return {
    why: world.why,
    threads: given,
    runs: Object.fromEntries(
      Object.entries(world.runs ?? {}).map(([id, runs]) => [
        id,
        runs.map((value) => encode(Contracts.OrchestrationV2Run, value)),
      ]),
    ),
    capture: world.capture ?? [],
    folders: world.folders ?? [],
    gone: world.gone ?? [],
    link: world.link ?? null,
    dispatch: world.dispatch ?? null,
    tasksFail: world.tasksFail ?? false,
    target: world.target,
    calls: anonymous(calls),
    result: anonymous(result),
  };
};

const out = [];
for (const world of cases) out.push(await run(world));
const target = new URL("../tests/fixtures/move.json", import.meta.url);
NodeFS.writeFileSync(target, `${JSON.stringify(out, null, 1)}\n`);
NodeFS.rmSync(temp, { recursive: true, force: true });
process.stdout.write(`${out.length} moves\n`);
