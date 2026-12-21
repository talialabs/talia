// Runs `scenario.mjs` through upstream's project service and its `projects.mutate`
// answer, and records each answer and the rows it leaves.
//
//   . scripts/upstream-env.sh
//   node crates/talia-projects/upstream/make-fixtures.mjs
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeSqlite from "node:sqlite";
import { load } from "./lib.mjs";
import { steps, tree } from "./scenario.mjs";

const scratch = NodeFS.realpathSync(
  NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-projects-fixtures-")),
);
const root = NodePath.join(scratch, "root");
const home = NodePath.join(scratch, "home");
NodeFS.mkdirSync(root);
NodeFS.mkdirSync(home);
process.env.HOME = home;
delete process.env.XDG_RUNTIME_DIR;

const Effect = await load("node_modules/effect/dist/Effect.js");
const Layer = await load("node_modules/effect/dist/Layer.js");
const Schema = await load("node_modules/effect/dist/Schema.js");
const Exit = await load("node_modules/effect/dist/Exit.js");
const Cause = await load("node_modules/effect/dist/Cause.js");
const DateTime = await load("node_modules/effect/dist/DateTime.js");
const References = await load("node_modules/effect/dist/References.js");
const { TestClock } = await load("node_modules/effect/dist/testing/index.js");
const NodeServices = await load("node_modules/@effect/platform-node/dist/NodeServices.js");
const NodeCrypto = await load("node_modules/@effect/platform-node/dist/NodeCrypto.js");
const Contracts = await load("node_modules/@t3tools/contracts/src/index.ts");

const RuntimeLayer = await load("src/orchestration-v2/runtimeLayer.ts");
const Fixtures = await load("testkit/PersistenceFixtures.ts");
const EventSink = await load("src/orchestration-v2/EventSink.ts");
const SqlitePersistence = await load("src/persistence/Sqlite.ts");
const ServerSettings = await load("src/serverSettings.ts");
const ServerConfig = await load("src/config.ts");
const WorkspacePaths = await load("src/workspace/WorkspacePaths.ts");
const ProjectEnrichmentService = await load("src/project/ProjectEnrichmentService.ts");
const ProjectFaviconResolver = await load("src/project/ProjectFaviconResolver.ts");
const RepositoryIdentityResolver = await load("src/project/RepositoryIdentityResolver.ts");
const ProjectService = await load("src/project/ProjectService.ts");
const ProjectMutation = await load("src/project/ProjectMutation.ts");

const run = (program, argv, cwd) =>
  NodeChildProcess.execFileSync(program, argv, { cwd, stdio: "pipe" });
for (const [kind, path, argument] of tree) {
  const target = NodePath.join(root, path);
  if (kind === "mkdir") NodeFS.mkdirSync(target, { recursive: true });
  else if (kind === "write") NodeFS.writeFileSync(target, argument);
  else if (kind === "symlink") NodeFS.symlinkSync(NodePath.join(root, path), NodePath.join(root, argument));
  else run("git", argument, target);
}

const database = NodePath.join(scratch, "state.sqlite");
// Upstream resolves no repository identity and no favicon here: talia has no
// enrichment yet.
const metadata = Layer.merge(
  Layer.succeed(RepositoryIdentityResolver.RepositoryIdentityResolver, {
    resolve: () => Effect.succeed(null),
  }),
  Layer.succeed(ProjectFaviconResolver.ProjectFaviconResolver, {
    invalidate: () => Effect.void,
    resolvePath: () => Effect.succeed(null),
  }),
);
const layer = Layer.mergeAll(RuntimeLayer.layerProjectService, RuntimeLayer.layerEventSink).pipe(
  Layer.provideMerge(ProjectEnrichmentService.layer),
  Layer.provideMerge(WorkspacePaths.layer),
  Layer.provideMerge(metadata),
  Layer.provideMerge(SqlitePersistence.layerFromPath(database)),
  Layer.provideMerge(ServerSettings.layerTest()),
  Layer.provide(ServerConfig.layerTest(home, { prefix: "talia-projects-" })),
  Layer.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
);

const withRoot = (value) => JSON.parse(JSON.stringify(value).replaceAll("{root}", root));
const start = Date.UTC(2026, 0, 2);
const encode = (schema, value) => Schema.encodeSync(Schema.toCodecJson(schema))(value);
const decodeMutation = Schema.decodeUnknownSync(Schema.toCodecJson(Contracts.ProjectMutation));

/** What `ws.ts` answers `projects.mutate` with. */
const answer = (projects, mutation) =>
  ProjectMutation.projectMutationOperation(projects, mutation).pipe(
    Effect.mapError(
      (cause) =>
        new Contracts.ProjectMutationError({
          commandId: mutation.commandId,
          message:
            cause._tag === "ProjectNotEmptyError" || cause._tag === "ProjectInvalidError"
              ? cause.message
              : "Failed to mutate project.",
          cause,
        }),
    ),
    Effect.exit,
    Effect.map((exit) => {
      if (Exit.isSuccess(exit)) return { success: encode(Contracts.Project, exit.value) };
      const failure = Cause.findErrorOption(exit.cause);
      if (failure._tag === "None") return { die: String(Cause.squash(exit.cause)) };
      return { failure: encode(Contracts.ProjectMutationError, failure.value) };
    }),
  );

const program = Effect.gen(function* () {
  const projects = yield* ProjectService.ProjectService;
  const sink = yield* EventSink.EventSinkV2;
  const settings = yield* ServerSettings.ServerSettingsService;
  const recorded = [];
  let eventNumber = 0;
  for (const [index, step] of steps.entries()) {
    const at = start + index * 1000;
    yield* TestClock.setTime(at);
    if (step.threads !== undefined) {
      const events = step.threads.map((thread) => {
        const when = DateTime.makeUnsafe(start + thread.minute * 60_000);
        const value = Fixtures.makeThread(thread.id, when, {
          projectId: thread.projectId,
          title: thread.id,
          ...(thread.archived ? { archivedAt: when } : {}),
          ...(thread.deleted ? { deletedAt: when } : {}),
          lineage: {
            parentThreadId: thread.sideChat ? "thread:one" : null,
            relationshipToParent: thread.sideChat ? "fork" : null,
            rootThreadId: thread.sideChat ? "thread:one" : thread.id,
            ...(thread.sideChat ? { sideChat: true } : {}),
          },
        });
        return Fixtures.threadCreatedEvent(`event:seed:${++eventNumber}`, value);
      });
      yield* sink.write({ events });
      recorded.push({ at, threads: step.threads });
      continue;
    }
    if (step.bootstrap !== undefined) {
      const input = withRoot(step.bootstrap);
      const result = yield* projects.bootstrap(input);
      recorded.push({
        at,
        bootstrap: step.bootstrap,
        result: { project: encode(Contracts.Project, result.project), created: result.created },
      });
      continue;
    }
    const mutation = decodeMutation(withRoot(step.call));
    recorded.push({ at, call: step.call, result: yield* answer(projects, mutation) });
  }
  const current = yield* settings.getSettings;
  return { recorded, overrides: current.projectSettingsOverrides };
});

const uuid = /event:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g;
const rows = () => {
  const db = new NodeSqlite.DatabaseSync(database, { readOnly: true });
  const all = (sql) => db.prepare(sql).all().map((row) => ({ ...row }));
  const tables = {
    projects: all("SELECT * FROM projection_projects ORDER BY project_id"),
    events: all(
      `SELECT * FROM orchestration_events WHERE aggregate_kind = 'project' ORDER BY sequence`,
    ),
    receipts: all("SELECT * FROM orchestration_command_receipts ORDER BY command_id"),
  };
  db.close();
  return tables;
};

try {
  const { recorded, overrides } = await Effect.runPromise(
    program.pipe(
      Effect.provide(layer),
      Effect.provide(TestClock.layer()),
      Effect.provideService(References.MinimumLogLevel, "Error"),
      Effect.scoped,
    ),
  );
  // Event ids are random; only that they are there matters.
  const text = JSON.stringify({ tree, steps: recorded, rows: rows(), overrides }, null, 1)
    .replaceAll(root, "{root}")
    .replaceAll(uuid, "event:{uuid}");
  const out = NodePath.join(import.meta.dirname, "../tests/fixtures/projects.json");
  NodeFS.writeFileSync(out, `${text}\n`);
  console.log(`${recorded.length} steps, ${NodeFS.statSync(out).size} bytes`);
} finally {
  NodeFS.rmSync(scratch, { recursive: true, force: true });
}
