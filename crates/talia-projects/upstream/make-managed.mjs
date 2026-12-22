// Records what upstream's `ManagedProjectFolders` and the promotion of
// `ThreadWorkspaceService` do: the folders and files of a new project, the
// folders of No project threads, and every refusal as `ws.ts` answers it. Git,
// the project service and the threads are stand-ins; the folders are real.
//
//   . scripts/upstream-env.sh
//   node crates/talia-projects/upstream/make-managed.mjs
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { load } from "./lib.mjs";

const temp = NodeFS.realpathSync(
  NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-managed-fixtures-")),
);
process.env.HOME = temp;
delete process.env.XDG_RUNTIME_DIR;

const Effect = await load("node_modules/effect/dist/Effect.js");
const Layer = await load("node_modules/effect/dist/Layer.js");
const Schema = await load("node_modules/effect/dist/Schema.js");
const Option = await load("node_modules/effect/dist/Option.js");
const DateTime = await load("node_modules/effect/dist/DateTime.js");
const References = await load("node_modules/effect/dist/References.js");
const PlatformError = await load("node_modules/effect/dist/PlatformError.js");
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
const Schedules = await load("src/scheduledTasks/ScheduledTaskService.ts");

const NOW = Date.UTC(2026, 8, 28, 23, 30);
const encode = (schema, value) => Schema.encodeSync(Schema.toCodecJson(schema))(value);
/** What `ws.ts` answers for a failed call. */
const refused = (cause) =>
  encode(
    Contracts.OrchestrationDispatchCommandError,
    new Contracts.OrchestrationDispatchCommandError({ message: cause.message, cause }),
  );

let cases = 0;
/** Runs `program` over a T3 home of its own with these stand-ins. */
const inHome = (world, program) => {
  const base = NodePath.join(temp, `case-${++cases}`, "t3");
  NodeFS.mkdirSync(base, { recursive: true });
  const calls = [];
  const gitWorkflow = Layer.mock(Workflow.GitWorkflowService)({
    repositoryRoot: () =>
      world.probe === "missing"
        ? Effect.fail(
            new Contracts.GitManagerError({
              operation: "GitWorkflowService.repositoryRoot",
              cwd: base,
              detail: "Failed to detect a VCS repository for this Git workflow.",
              cause: new Contracts.VcsProcessSpawnError({
                operation: "GitVcsDriver.detectRepository",
                command: "git",
                cwd: base,
                cause: PlatformError.systemError({
                  _tag: "NotFound",
                  module: "ChildProcess",
                  method: "spawn",
                }),
              }),
            }),
          )
        : Effect.succeed(world.probe ? world.probe.replace("{base}", base) : null),
  });
  const git = Layer.mock(Git.GitVcsDriver)({
    readConfigValue: () => Effect.succeed(world.defaultBranch ?? null),
    execute: (input) => {
      calls.push({ git: input.args });
      if (world.gitMissing) {
        return Effect.fail(
          new Contracts.GitCommandError({
            operation: input.operation,
            command: "git",
            cwd: input.cwd,
            detail: "failed to spawn",
            cause: PlatformError.systemError({
              _tag: "NotFound",
              module: "ChildProcess",
              method: "spawn",
            }),
          }),
        );
      }
      if (input.args[0] === "commit" && world.commit !== undefined) {
        return Effect.succeed({ exitCode: 128, stdout: "", stderr: world.commit });
      }
      return Effect.succeed({ exitCode: 0, stdout: "", stderr: "" });
    },
  });
  const rows = (world.projects ?? []).map((row) => ({ ...row }));
  const projects = Layer.mock(Projects.ProjectService)({
    getById: (id) =>
      Effect.succeed(Option.fromUndefinedOr(rows.find((row) => row.id === id))),
    getByWorkspaceRoot: (root) =>
      Effect.succeed(Option.fromUndefinedOr(rows.find((row) => row.workspaceRoot === root))),
    bootstrap: (input) => {
      calls.push({ bootstrap: input });
      if (world.bootstrapFails) {
        return Effect.fail(
          new Projects.ProjectOperationError({
            operation: "dispatch-project-command",
            projectId: input.projectId,
            cause: "the store is gone",
          }),
        );
      }
      if (world.conflict) {
        return Effect.fail(
          new Projects.ProjectConflictError({
            projectId: input.projectId,
            workspaceRoot: input.workspaceRoot,
            conflictingProjectId: world.conflict,
          }),
        );
      }
      const owner = rows.find((row) => row.workspaceRoot === input.workspaceRoot);
      return Effect.succeed({
        project: owner ?? { id: input.projectId, workspaceRoot: input.workspaceRoot },
        created: owner === undefined,
      });
    },
    create: (input) => {
      calls.push({ create: input });
      if (world.createFails) {
        return Effect.fail(
          new Projects.ProjectInvalidError({
            projectId: input.projectId,
            detail: "No such folder is allowed.",
          }),
        );
      }
      return Effect.succeed({ id: input.projectId, workspaceRoot: input.workspaceRoot });
    },
    update: (input) => {
      calls.push({ update: input });
      return Effect.succeed({ id: input.projectId });
    },
  });
  const threads = Layer.mock(Threads.ThreadManagementService)({
    getThreadShell: (id) =>
      Effect.succeed((world.threads ?? []).find((thread) => thread.id === id) ?? null),
    readShellSnapshot: ({ worktreePath }) => {
      const here = (world.threads ?? [])
        .filter(
          (thread) =>
            thread.deletedAt === null &&
            thread.worktreePath === worktreePath.replace("{base}", base),
        )
        .toSorted(
          (left, right) =>
            DateTime.toEpochMillis(left.updatedAt) - DateTime.toEpochMillis(right.updatedAt) ||
            left.id.localeCompare(right.id),
        );
      return Effect.succeed(
        Effect.succeed({
          threads: here.filter((thread) => thread.archivedAt === null),
          archivedThreads: here.filter((thread) => thread.archivedAt !== null),
        }),
      );
    },
    getThreadRecords: (id) =>
      Effect.succeed({ runs: world.runs?.[id] ?? [], runtimeRequests: [] }),
    dispatch: (command) => {
      calls.push({ dispatch: command });
      return Effect.succeed({ sequence: 1, storedEvents: [] });
    },
  });
  const schedules = Layer.mock(Schedules.ScheduledTaskService)({
    moveThreadTasks: (input) => {
      calls.push({ moveThreadTasks: input });
      return Effect.void;
    },
  });
  const layer = Workspace.layer.pipe(
    Layer.provideMerge(Managed.layer),
    Layer.provide(Layer.mergeAll(gitWorkflow, git, projects, threads, schedules)),
    Layer.provide(ServerConfig.layerTest(temp, base)),
    Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
  );
  // Thread and row folders name the home that is only known now.
  for (const thread of world.threads ?? []) {
    if (thread.worktreePath !== null) {
      thread.worktreePath = thread.worktreePath.replace("{base}", base);
      NodeFS.mkdirSync(thread.worktreePath, { recursive: true });
    }
  }
  for (const row of rows) row.workspaceRoot = row.workspaceRoot.replace("{base}", base);
  return Effect.gen(function* () {
    yield* TestClock.setTime(NOW);
    const value = yield* program(base);
    return { base, calls, value };
  }).pipe(
    Effect.provide(Layer.merge(layer, TestClock.layer())),
    Effect.provideService(References.MinimumLogLevel, "None"),
    Effect.runPromise,
  );
};

/** The home as `{base}` and every new id as `{id}`. */
const anonymous = (record) => {
  const text = JSON.stringify(record.value === undefined ? record.calls : record);
  return JSON.parse(
    text
      .replaceAll(record.base, "{base}")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[0-9a-f]{4}-[0-9a-f]{12}/g, "{id}"),
  );
};
const record = async (world, program) => {
  const { base, calls, value } = await inHome(world, program);
  return anonymous({ base, calls, value });
};
const outcome = (effect) =>
  effect.pipe(
    Effect.map((success) => ({ success })),
    Effect.catch((error) => Effect.succeed({ failure: refused(error) })),
  );

const managed = Managed.ManagedProjectFolders;
const out = { named: [], probe: [], folders: [], promote: [] };

const names = [
  "My App",
  "Łódź Café",
  "---",
  "con",
  "LPT1",
  `${"a".repeat(63)} b`,
  "日本 語",
  `Hello, World! <x> & "y"`,
  "über-Tool 2.0",
  "🎉 party",
  "🎉",
  "!!!",
  "ǅ ß",
  "Ⅻ ½ ٣",
  "𝔘nicode 𝔉raktur",
];
const named = (name) =>
  Effect.gen(function* () {
    const folders = yield* managed;
    const result = yield* outcome(folders.createNamedProject({ name }));
    if (result.success === undefined) return result;
    const root = result.success.workspaceRoot;
    return {
      ...result,
      readme: NodeFS.readFileSync(NodePath.join(root, "README.md"), "utf8"),
      icon: NodeFS.readFileSync(NodePath.join(root, "assets/icon.svg"), "utf8"),
    };
  });
for (const name of names) {
  out.named.push({ name, ...(await record({}, () => named(name))) });
}
const failures = [
  { commit: "Author identity unknown\n\n*** Please tell me who you are.\n" },
  { commit: "fatal: no email was given and auto-detection is disabled\n" },
  { commit: "error: gpg failed to sign the data\n\n  fatal: failed to write commit object  \n\n" },
  { commit: "" },
  { defaultBranch: "trunk" },
  { gitMissing: true },
  { createFails: true },
];
for (const world of failures) {
  out.named.push({ name: "My App", world, ...(await record(world, () => named("My App"))) });
}
// The same name again: the folder is taken.
out.taken = await record({}, () =>
  Effect.gen(function* () {
    const folders = yield* managed;
    const roots = [];
    for (let index = 0; index < 3; index++) {
      roots.push((yield* folders.createNamedProject({ name: "My App" })).workspaceRoot);
    }
    return roots;
  }),
);

for (const world of [
  {},
  { probe: "{base}" },
  { probe: "/somewhere/above" },
  { probe: "missing" },
  { bootstrapFails: true },
  { conflict: "project-there-already" },
  { projects: [{ id: "project-scratch", workspaceRoot: "{base}/scratch" }] },
]) {
  const { calls, value, ...rest } = await record(world, (base) =>
    Effect.gen(function* () {
      const folders = yield* managed;
      const root = yield* folders.scratchRoot;
      const result = yield* outcome(folders.ensureScratchProject);
      return { root: Option.getOrNull(root), result, made: NodeFS.existsSync(`${base}/scratch`) };
    }),
  );
  out.probe.push({ world, calls, ...value });
}

const scratch = { id: "project-scratch", workspaceRoot: "{base}/scratch" };
const asks = [
  ["Fix the login bug please, now and then some more", "thread:project-scratch:1234abcd-90ef-4000"],
  ["Łódź ünïcode ß straße", "ABC"],
  ["", "thread:x"],
  ["!!!", "0123456789"],
  [`${"wordy".repeat(20)} next`, "thread-1"],
  ["one two three four five six", "thread-2"],
  ["abcdefghij klmnopqrst uvwxyzabcd efghijklmn op q", "thread-3"],
];
const folders = await record({ projects: [{ ...scratch }] }, () =>
  Effect.gen(function* () {
    const service = yield* managed;
    const made = [];
    for (const [text, threadId] of [...asks, asks[0], asks[0]]) {
      const folder = yield* service.folderForThread({
        projectId: "project-scratch",
        threadId,
        text,
      });
      made.push({ text, threadId, folder: NodePath.basename(Option.getOrThrow(folder)) });
    }
    const elsewhere = yield* service.folderForThread({
      projectId: "project-other",
      threadId: "thread-4",
      text: "no",
    });
    return { made, elsewhere: Option.getOrNull(elsewhere) };
  }),
);
out.folders = folders.value;

const thread = (id, overrides = {}) =>
  Fixtures.makeThread(id, DateTime.makeUnsafe(NOW - 60_000), {
    projectId: "project-scratch",
    title: `Title of ${id}`,
    worktreePath: "{base}/scratch/2026-09-28-work-1234",
    ...overrides,
  });
const sideChat = {
  lineage: {
    parentThreadId: "thread-main",
    relationshipToParent: "fork",
    rootThreadId: "thread-main",
    sideChat: true,
  },
};
const subagent = {
  lineage: {
    parentThreadId: "thread-main",
    relationshipToParent: "subagent",
    rootThreadId: "thread-main",
  },
};
const family = () => [
  thread("thread-main"),
  thread("thread-newer", { updatedAt: DateTime.makeUnsafe(NOW) }),
  thread("thread-older", { updatedAt: DateTime.makeUnsafe(NOW - 120_000) }),
  thread("thread-archived", { archivedAt: DateTime.makeUnsafe(NOW - 30_000) }),
  thread("thread-side", sideChat),
  thread("thread-sub", subagent),
  thread("thread-deleted", { deletedAt: DateTime.makeUnsafe(NOW) }),
  thread("thread-elsewhere", { worktreePath: "{base}/scratch/another" }),
  thread("thread-other-project", { projectId: "project-other" }),
];
const running = (id) => [
  Fixtures.makeRun(id, `run:${id}`, DateTime.makeUnsafe(NOW), { status: "running" }),
];
const others = [{ ...scratch }, { id: "project-other", workspaceRoot: "{base}/elsewhere" }];
const promotions = [
  { why: "no such thread", threads: [] },
  { why: "a side chat", threads: [thread("thread-main", sideChat)] },
  { why: "another project's thread", threads: [thread("thread-main", { projectId: "project-other" })] },
  { why: "a thread in the scratch folder itself", threads: [thread("thread-main", { worktreePath: null })] },
  { why: "a thread outside the scratch folder", threads: [thread("thread-main", { worktreePath: "{base}/outside" })] },
  { why: "a busy thread", threads: family(), runs: { "thread-main": running("thread-main") } },
  { why: "a busy neighbour", threads: family(), runs: { "thread-archived": running("thread-archived") } },
  { why: "a busy side chat", threads: family(), runs: { "thread-side": running("thread-side") } },
  { why: "a family", threads: family() },
  { why: "a folder that has a project", threads: family(), conflict: "project-winner" },
  { why: "no project is made", threads: family(), bootstrapFails: true },
  {
    why: "a second try",
    threads: [
      thread("thread-main", { projectId: "project-new" }),
      thread("thread-older"),
    ],
    extra: { id: "project-new", workspaceRoot: "{base}/scratch/2026-09-28-work-1234" },
  },
];
for (const { why, extra, ...world } of promotions) {
  const rows = [...others.map((row) => ({ ...row })), ...(extra ? [{ ...extra }] : [])];
  // The threads as the database holds them, before the home gets its name.
  const given = world.threads.map((value) => encode(Contracts.OrchestrationV2AppThread, value));
  const busy = Object.fromEntries(
    Object.entries(world.runs ?? {}).map(([id, runs]) => [
      id,
      runs.map((run) => encode(Contracts.OrchestrationV2Run, run)),
    ]),
  );
  const { calls, value } = await record({ ...world, projects: rows }, () =>
    Effect.gen(function* () {
      const workspace = yield* Workspace.ThreadWorkspaceService;
      return yield* outcome(workspace.promote({ threadId: "thread-main" }));
    }),
  );
  out.promote.push({
    why,
    threads: given,
    runs: busy,
    projects: [...others, ...(extra ? [extra] : [])],
    conflict: world.conflict ?? null,
    bootstrapFails: world.bootstrapFails ?? false,
    calls,
    result: value,
  });
}

const target = new URL("../tests/fixtures/managed.json", import.meta.url);
NodeFS.writeFileSync(target, `${JSON.stringify(out, null, 1)}\n`);
NodeFS.rmSync(temp, { recursive: true, force: true });
process.stdout.write(
  `${out.named.length} projects, ${out.probe.length} probes, ${out.folders.made.length} folders, ${out.promote.length} promotions\n`,
);
