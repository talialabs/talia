// Runs upstream's RunFinalizationService with its observer over the cases of
// after-run.json and writes what each asks of the file index, git, the projects
// and the forge to after-run.expected.json, where tests/it/refresh.rs compares
// talia-checkpoints with it. Everything it asks is a stand-in. Started by
// after-run.sh.

import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const server = NodePath.join(process.env.TALIA_UPSTREAM, "apps/server");
const importFile = (relative) => import(pathToFileURL(NodePath.join(server, relative)).href);
const requireFromServer = createRequire(NodePath.join(server, "package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const Effect = await importPackage("effect/Effect");
const Layer = await importPackage("effect/Layer");
const Option = await importPackage("effect/Option");
const Finalization = await importFile("src/orchestration-v2/RunFinalizationService.ts");
const Capture = await importFile("src/orchestration-v2/CheckpointCaptureService.ts");
const ProjectionStore = await importFile("src/orchestration-v2/ProjectionStore.ts");
const Broadcaster = await importFile("src/vcs/VcsStatusBroadcaster.ts");
const Entries = await importFile("src/workspace/WorkspaceEntries.ts");
const PullRequests = await importFile("src/pullRequest/PullRequestService.ts");
const Projects = await importFile("src/project/ProjectService.ts");
const Enrichment = await importFile("src/project/ProjectEnrichmentService.ts");

const cases = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "after-run.json"), "utf8"));

const run = (one) => {
  const calls = [];
  const note = (call) => Effect.sync(() => void calls.push(call));
  const { refName = "feature", isDefaultRef = false, threadBranch = "feature" } = one;
  const scopes = [
    { id: "scope:root", cwd: "$CWD", hasCheckpointForRun: false },
    ...(one.tracked ?? []).map((repository) => ({
      id: `scope:${repository.path}`,
      cwd: `$CWD/${repository.path}`,
      hasCheckpointForRun: repository.checkpoint,
    })),
  ];
  const fakes = Layer.mergeAll(
    Layer.succeed(Capture.CheckpointCaptureServiceV2, { execute: () => Effect.void }),
    Layer.succeed(ProjectionStore.ProjectionStoreV2, {
      getCheckpointRefresh: () => Effect.succeed({ scopes }),
      getThreadShell: () =>
        Effect.succeed(
          one.noThread
            ? null
            : { projectId: "project:p", branch: threadBranch, activeRunId: one.activeRun ?? null },
        ),
    }),
    Layer.succeed(Entries.WorkspaceEntries, {
      refresh: (cwd, mode) => note(`files ${cwd} ${mode}`),
    }),
    Layer.succeed(Broadcaster.VcsStatusBroadcaster, {
      refreshLocalStatus: (cwd) =>
        note(`local ${cwd}`).pipe(
          Effect.andThen(
            one.localFails && cwd === "$CWD"
              ? Effect.fail(new Error("git cannot be read"))
              : Effect.succeed({ refName, isDefaultRef }),
          ),
        ),
      refreshPullRequestStatus: (cwd) => note(`pull request ${cwd}`),
    }),
    Layer.succeed(PullRequests.PullRequestService, { refreshAfterTurn: () => Effect.void }),
    Layer.succeed(Projects.ProjectService, {
      getById: (id) =>
        note(`repository of ${id}`).pipe(
          Effect.andThen(Effect.succeed(Option.some({ workspaceRoot: "$CWD" }))),
        ),
    }),
    Layer.succeed(Enrichment.ProjectEnrichmentService, {
      readRepositoryIdentity: () => Effect.succeed(null),
      refreshRepositoryIdentity: () => Effect.void,
    }),
  );
  const layer = Finalization.layer.pipe(
    Layer.provide(Finalization.layerObserver),
    Layer.provide(fakes),
  );
  const program = Effect.gen(function* () {
    const finalization = yield* Finalization.RunFinalizationService;
    yield* finalization.finalize({ threadId: "thread:t", runId: "run:1", scopeId: "scope:root" });
    // Everything behind it answers at once.
    yield* Effect.sleep("50 millis");
    return { name: one.name, calls: calls.toSorted() };
  });
  return Effect.runPromise(Effect.scoped(program.pipe(Effect.provide(layer))));
};

const answers = [];
for (const one of cases) answers.push(await run(one));
NodeFS.writeFileSync(
  NodePath.join(here, "after-run.expected.json"),
  `${JSON.stringify(answers, null, 2)}\n`,
);
