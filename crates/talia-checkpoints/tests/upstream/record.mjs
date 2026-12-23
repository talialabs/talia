// Runs the cases of cases.mjs through upstream's own CheckpointService,
// CheckpointCaptureService and CheckpointRollbackService, on real folders and an in-memory database. See
// record.sh.
import * as NodeChildProcess from "node:child_process";
import * as NodeCryptoModule from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as IdAllocator from "@t3tools/provider-core/server/IdAllocator";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";
import * as Schema from "effect/Schema";
import { TestClock } from "effect/testing";

import {
  OrchestrationGetFullThreadDiffError,
  OrchestrationGetTurnDiffError,
} from "@t3tools/contracts";
import * as CheckpointDiffQuery from "./src/checkpointing/CheckpointDiffQuery.ts";
import * as CheckpointStore from "./src/checkpointing/CheckpointStore.ts";
import * as ServerConfig from "./src/config.ts";
import * as CheckpointCaptureService from "./src/orchestration-v2/CheckpointCaptureService.ts";
import * as CheckpointRollbackService from "./src/orchestration-v2/CheckpointRollbackService.ts";
import * as CheckpointService from "./src/orchestration-v2/CheckpointService.ts";
import * as EventSink from "./src/orchestration-v2/EventSink.ts";
import { OrchestratorProjectionError } from "./src/orchestration-v2/Orchestrator.ts";
import * as ProjectStore from "./src/orchestration-v2/ProjectStore.ts";
import * as ProjectionStore from "./src/orchestration-v2/ProjectionStore.ts";
import * as ProviderSessionManager from "./src/orchestration-v2/ProviderSessionManager.ts";
import * as RuntimePolicy from "./src/orchestration-v2/RuntimePolicy.ts";
import * as ThreadCommandExecutor from "./src/orchestration-v2/ThreadCommandExecutor.ts";
import * as ThreadManagement from "./src/orchestration-v2/ThreadManagementService.ts";
import * as GitWorkflowService from "./src/git/GitWorkflowService.ts";
import * as ServerSettings from "./src/serverSettings.ts";
import * as TaskFolders from "./src/workspace/TaskFolders.ts";
import * as VcsDriverRegistry from "./src/vcs/VcsDriverRegistry.ts";
import * as VcsProcess from "./src/vcs/VcsProcess.ts";
import {
  checkpointScopeCreatedEvent,
  makeRootTurnNode,
  workspaceFoldersTestLayer,
} from "./testkit/CheckpointFixtures.ts";
import {
  makePersistenceLayers,
  makeProviderThread,
  makeRun,
  makeThread,
  nodeUpdatedEvent,
  providerThreadUpdatedEvent,
  runEvent,
  threadCreatedEvent,
  turnItemUpdatedEvent,
} from "./testkit/PersistenceFixtures.ts";

const [here, only = ""] = process.argv.slice(2);
const { cases } = await import(NodePath.join(here, "cases.mjs"));
const snapshot = NodeFS.readFileSync(
  NodePath.join(here, "../../../talia-git/tests/upstream/snapshot.sh"),
  "utf8",
);

const { PATH } = process.env;
const THREAD = "thread:t";
const PROVIDER_THREAD = "provider-thread:p";
const PROJECT = "project:p";

/** The environment of both sides: nothing of the user's, fixed dates. */
const environment = (root) => ({
  PATH,
  HOME: NodePath.join(root, "home"),
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_AUTHOR_DATE: "1700000000 +0000",
  GIT_COMMITTER_DATE: "1700000000 +0000",
});
const GITCONFIG = "[user]\nname = Test\nemail = test@example.com\n[init]\ndefaultBranch = main\n";

/** JSON as upstream stores it: dates as ISO text, no undefined keys. */
const plain = (value) => (value === undefined ? null : JSON.parse(JSON.stringify(value)));

const describe = (error) => {
  const chain = [];
  for (let at = error; at !== undefined && at !== null; at = at.cause) {
    chain.push(typeof at === "string" ? at : (at._tag ?? at.name));
    if (typeof at === "string") break;
  }
  return chain;
};

/** The messages from the error down to what is under it. */
const messages = (error) => {
  const chain = [];
  for (let at = error; at !== undefined && at !== null; at = at.cause) {
    chain.push(typeof at === "string" ? at : at.message);
  }
  return chain;
};

/** The text itself, or for a long one its length, its end and its hash. */
const short = (text) =>
  text.length <= 6000
    ? text
    : {
        bytes: Buffer.byteLength(text),
        end: text.slice(-60),
        sha256: NodeCryptoModule.createHash("sha256").update(text).digest("hex"),
      };

function record(test) {
  const root = NodeFS.realpathSync(
    NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-checkpoints-")),
  );
  for (const key of Object.keys(process.env)) delete process.env[key];
  Object.assign(process.env, environment(root));
  NodeFS.mkdirSync(NodePath.join(root, "home"));
  NodeFS.writeFileSync(NodePath.join(root, "home/.gitconfig"), GITCONFIG);
  const repo = NodePath.join(root, "repo");
  NodeFS.mkdirSync(repo);
  const sh = (lines, cwd) => {
    return NodeChildProcess.spawnSync("sh", ["-c", lines.join("\n")], {
      cwd,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    });
  };
  const must = (lines, cwd) => {
    const done = sh(["set -e", ...lines], cwd);
    if (done.status !== 0) throw new Error(`${test.name}: ${done.stderr}`);
  };
  if (test.git !== false) must(["git init -q ."], repo);
  must(test.setup, repo);
  const cwd = NodePath.join(root, test.cwd ?? "repo");
  const files = () => (NodeFS.existsSync(cwd) ? sh([snapshot], cwd).stdout : null);

  const layerNode = Layer.mergeAll(NodeServices.layer, NodeCrypto.layer);
  const layerVcsProcess = VcsProcess.layer.pipe(Layer.provide(layerNode));
  const layerStore = CheckpointStore.layer.pipe(
    Layer.provide(VcsDriverRegistry.layer.pipe(Layer.provide(layerVcsProcess))),
    Layer.provide(layerNode),
  );
  let reached = test.reaches ?? {};
  // `found` is the list as talia-vcs gives it: the folders, then the submodules.
  const found = (list = []) =>
    list.map((it) => ({
      name: it.name,
      path: NodePath.join(root, it.path),
      isGitRepository: true,
      ...(it.source === undefined ? {} : { repositoryPath: NodePath.join(root, it.source) }),
    }));
  const layerFolders = workspaceFoldersTestLayer({
    forThread: () =>
      reached === null
        ? Effect.fail(new Error("the folders cannot be read"))
        : Effect.succeed({ folders: found(reached.folders), extraRoots: [] }),
    submodules: () => Effect.succeed(found(reached.submodules)),
  });
  const scopeIds = new Map();
  // The ids and the refs of a repository's checkpoints depend on where it is.
  const sources = new Set(
    [test.reaches, ...test.steps.map((step) => step.reach)]
      .flatMap((it) => [...(it?.folders ?? []), ...(it?.submodules ?? [])])
      .map((it) => it.source ?? it.path),
  );
  const named = (text) => {
    for (const source of sources) {
      const id = scopeIds.get(source);
      const digest = NodeCryptoModule.createHash("sha256").update(id).digest("hex").slice(0, 32);
      text = text.replaceAll(Buffer.from(digest).toString("base64url"), `$KEY(${source})`);
    }
    const once = encodeURIComponent(root);
    return text
      .replaceAll(encodeURIComponent(once), "$TWICE")
      .replaceAll(once, "$ONCE")
      .replaceAll(root, "$ROOT");
  };
  /** Without the ids of checkpoint commits, which have the ref in their message. */
  const comparable = (text) => {
    const [head, ...sections] = `\n${named(text)}`.split("\n== ");
    const at = sections.findIndex((it) => it.startsWith("refs\n"));
    const refs = sections[at].split("\n").slice(1).toSorted();
    const isCommit = (it) => it.startsWith("commit ");
    let all = [
      head,
      ...sections.slice(0, at),
      ["refs", ...refs].join("\n"),
      ...sections.filter(isCommit).toSorted(),
      ...sections.slice(at + 1).filter((it) => !isCommit(it)),
    ].join("\n== ");
    for (const line of refs) {
      const [name, commit] = line.split(" ");
      if (name.startsWith("refs/t3/")) all = all.replaceAll(commit, `<${name}>`);
    }
    return all;
  };
  const neighbours = () =>
    test.reaches === undefined
      ? {}
      : {
          repositories: Object.fromEntries(
            [...found(reached?.folders), ...found(reached?.submodules)].map(({ path }) => [
              path,
              NodeFS.existsSync(path) ? comparable(sh([snapshot], path).stdout) : null,
            ]),
          ),
        };
  const layerCheckpoints = CheckpointService.layer.pipe(
    Layer.provide(Layer.mergeAll(IdAllocator.layer, layerStore, layerFolders)),
    Layer.provide(layerNode),
  );
  const layerPersistence = makePersistenceLayers().layerAll;
  let committed = null;
  const layerNotingSink = Layer.effect(
    EventSink.EventSinkV2,
    Effect.map(EventSink.EventSinkV2, (sink) => ({
      ...sink,
      commitCommand: (input) => {
        committed = plain(input);
        return sink.commitCommand(input);
      },
    })),
  ).pipe(Layer.provide(layerPersistence));
  const layerCapture = CheckpointCaptureService.layer.pipe(
    Layer.provide(
      Layer.mergeAll(layerCheckpoints, IdAllocator.layer, layerPersistence, layerNotingSink),
    ),
    Layer.provide(ThreadCommandExecutor.layer),
    Layer.provide(layerNode),
  );

  const layerDiffs = CheckpointDiffQuery.layer.pipe(
    Layer.provide(
      Layer.effect(
        ThreadManagement.ThreadManagementService,
        Effect.map(ProjectionStore.ProjectionStoreV2, (store) => ({
          // As the thread service has it.
          getCheckpointContext: (threadId) =>
            store
              .getCheckpointContext(threadId)
              .pipe(
                Effect.mapError((cause) => new OrchestratorProjectionError({ threadId, cause })),
              ),
        })),
      ).pipe(Layer.provide(layerPersistence)),
    ),
    Layer.provide(layerStore),
    Layer.provide(layerNode),
  );

  // Everything of a rollback that is not files: a thread alone in its worktree,
  // whose agent forgets the turns after run `target` when asked to.
  let target = 0;
  let undone = null;
  const layerThread = Layer.effect(
    ProjectionStore.ProjectionStoreV2,
    Effect.map(ProjectionStore.ProjectionStoreV2, (store) => {
      const getThread = () =>
        store.getThread(THREAD).pipe(Effect.map((it) => ({ ...it, branch: null, worktreePath: cwd })));
      return {
        ...store,
        getThread,
        getRestoreIsolationThreads: () => Effect.succeed({ threads: [], peers: [] }),
        getCheckpointScopeCwds: () => Effect.succeed(new Map()),
        getLiveSessionCwds: () => Effect.succeed(new Map()),
        getProviderControlContext: () => Effect.succeed({}),
        getCheckpointRollbackContext: () =>
          Effect.gen(function* () {
            const thread = yield* getThread();
            const all = yield* store.getThreadProjection(THREAD);
            const scope = all.checkpointScopes.find((it) => it.repositoryPath === undefined);
            const checkpoints = all.checkpoints.filter((it) => it.scopeId === scope.id);
            return {
              thread,
              hasActiveRun: false,
              providerThread: {
                ...all.providerThreads[0],
                providerInstanceId: thread.modelSelection.instanceId,
                providerSessionId: "provider-session:s",
              },
              checkpoint: checkpoints.find((it) => it.ordinalWithinScope === target),
              scope,
              targetAttempt: { id: "attempt:kept", providerTurnId: "turn:kept" },
              providerTurns: [
                { id: "turn:kept", runAttemptId: "attempt:kept", providerThreadId: PROVIDER_THREAD },
              ],
              rolledBackAttemptIds: [],
              runsToRollback: all.runs.filter((it) => it.ordinal > target),
              staleCheckpoints: [],
              rootNodes: [],
            };
          }),
      };
    }),
  ).pipe(Layer.provide(layerPersistence));
  const layerRollback = CheckpointRollbackService.layer.pipe(
    Layer.provide(
      Layer.mergeAll(
        layerCheckpoints,
        layerThread,
        IdAllocator.layer,
        ThreadCommandExecutor.layer,
        ServerSettings.layerTest(),
        Layer.succeed(EventSink.EventSinkV2, {
          // Before the refs of the discarded turns go.
          write: ({ events: [first] }) =>
            Effect.sync(() => {
              undone = {
                unrestored: plain(first.payload.rollbackUnrestored),
                files: files(),
                ...neighbours(),
              };
            }),
        }),
        Layer.succeed(GitWorkflowService.GitWorkflowService, {}),
        Layer.succeed(ProjectStore.ProjectStoreV2, {}),
        Layer.succeed(RuntimePolicy.RuntimePolicyV2, { resolve: () => Effect.succeed({}) }),
        Layer.succeed(ProviderSessionManager.ProviderSessionManagerV2, {
          checkCompatible: () => Effect.void,
          open: () => Effect.succeed({ rollbackThread: ({ providerThread }) => Effect.succeed({ providerThread }) }),
        }),
        Layer.succeed(TaskFolders.TaskFolders, {
          find: () =>
            Effect.succeed({
              projectIsWorktree: test.task.projectIsWorktree,
              repositories: found(reached?.folders).map(({ path }) => ({ worktreePath: path })),
            }),
        }),
      ),
    ),
    Layer.provide(layerNode),
  );

  const program = Effect.gen(function* () {
    const allocator = yield* IdAllocator.IdAllocatorV2;
    for (const source of sources) {
      const name = `repository:${NodePath.join(root, source)}`;
      const id = yield* allocator.allocate.checkpointScope({ threadId: THREAD, name });
      scopeIds.set(source, id);
    }
    const diffs = yield* CheckpointDiffQuery.CheckpointDiffQuery;
    const projections = yield* ProjectionStore.ProjectionStoreV2;
    const checkpoints = yield* CheckpointService.CheckpointServiceV2;
    const captures = yield* CheckpointCaptureService.CheckpointCaptureServiceV2;
    const rollbacks = yield* CheckpointRollbackService.CheckpointRollbackServiceV2;
    let events = 0;
    const id = () => `event:${(events += 1)}`;
    let tick = 0;
    const now = Effect.suspend(() => TestClock.setTime((tick += 1000))).pipe(
      Effect.andThen(DateTime.now),
    );
    const created = yield* now;
    const thread = makeThread(THREAD, created, {
      projectId: PROJECT,
      activeProviderThreadId: PROVIDER_THREAD,
      lineage: {
        parentThreadId: null,
        relationshipToParent: null,
        rootThreadId: THREAD,
        ...(test.sideChat ? { sideChat: true } : {}),
      },
    });
    yield* projections.apply(threadCreatedEvent(id(), thread));
    yield* projections.apply(
      providerThreadUpdatedEvent(id(), makeProviderThread(THREAD, PROVIDER_THREAD, created)),
    );

    const runs = new Map();
    let scope;
    /** Stores run n; a later call replaces it. */
    const store = Effect.fnUntraced(function* (ordinal, status, at) {
      const runId = `run:${ordinal}`;
      const nodeId = `node:${ordinal}`;
      const known = runs.get(ordinal);
      if (known === undefined || known.scoped !== true) {
        scope = yield* checkpoints.prepareRootRunScope({
          threadId: THREAD,
          runId,
          rootNodeId: nodeId,
          providerThreadId: PROVIDER_THREAD,
          cwd,
          createdAt: at,
        });
        yield* projections.apply(checkpointScopeCreatedEvent(id(), scope, at));
      }
      const ended = !["running", "waiting"].includes(status);
      const run = makeRun(THREAD, runId, known?.requestedAt ?? at, {
        ordinal,
        providerThreadId: PROVIDER_THREAD,
        rootNodeId: nodeId,
        activeAttemptId: `attempt:${ordinal}`,
        status,
        completedAt: ended ? at : null,
        delegatedCompletion: { disposition: "open", nextGeneration: 1, delivery: null },
      });
      runs.set(ordinal, { requestedAt: run.requestedAt, scoped: true });
      const nodeStatus = status === "rolled_back" ? "completed" : status;
      const node = makeRootTurnNode(THREAD, runId, nodeId, scope.id, PROVIDER_THREAD, run.requestedAt, {
        status: nodeStatus,
        completedAt: ended ? at : null,
      });
      yield* projections.apply(
        runEvent(id(), known === undefined ? "run.created" : "run.updated", run, at),
      );
      yield* projections.apply(nodeUpdatedEvent(id(), { ...node, providerTurnId: "turn:p" }, at));
    });

    const records = Effect.gen(function* () {
      const { visibleTurnItems: _items, updatedAt: _at, ...lists } =
        yield* projections.getThreadProjection(THREAD);
      return Object.fromEntries(
        Object.entries(plain(lists)).filter(
          ([, value]) => !Array.isArray(value) || value.length > 0,
        ),
      );
    });
    /** One call as the client sees it answered (`ws.ts`). */
    const diff = Effect.fnUntraced(function* (input) {
      const full = input.fromTurnCount === undefined;
      const [call, Failure, what] = full
        ? [diffs.getFullThreadDiff, OrchestrationGetFullThreadDiffError, "full thread diff"]
        : [diffs.getTurnDiff, OrchestrationGetTurnDiffError, "turn diff"];
      return yield* call(input).pipe(
        Effect.map((success) => {
          const { repositories: others } = success;
          const repositories = others?.map((it) => ({ ...it, diff: short(it.diff) }));
          return {
            input,
            success: {
              ...success,
              diff: short(success.diff),
              ...(others === undefined ? {} : { repositories }),
            },
          };
        }),
        Effect.catch((cause) =>
          Schema.encodeUnknownEffect(Schema.toCodecJson(Failure))(
            new Failure({ message: `Failed to load ${what}`, cause }),
          ).pipe(Effect.map((failure) => ({ input, failure }))),
        ),
      );
    });

    // Git is tried again after a locked file; the test clock has to move for that.
    const ticking = Effect.forever(
      Effect.promise(() => new Promise((done) => setTimeout(done, 20))).pipe(
        Effect.andThen(TestClock.adjust(20)),
      ),
    );

    const answers = [];
    for (const step of test.steps) {
      if (step.sh !== undefined) {
        must(step.sh, cwd);
      } else if (step.reach !== undefined) {
        reached = step.reach;
      } else if (step.remove !== undefined) {
        NodeFS.rmSync(NodePath.join(root, step.remove), { recursive: true });
      } else if (step.start !== undefined) {
        yield* store(step.start, "running", yield* now);
        const input = {
          scope,
          ordinalWithinScope: step.start - 1,
          sourceOrdinalWithinScope: step.source,
          thread,
        };
        const error = yield* checkpoints
          .captureBaseline(input)
          .pipe(Effect.match({ onFailure: describe, onSuccess: () => null }));
        answers.push({ start: step.start, input: plain({ ...input, thread: undefined }), error, files: files(), ...neighbours() });
      } else if (step.end !== undefined) {
        const at = yield* now;
        yield* store(step.end, step.status ?? "completed", at);
        if (step.stop === undefined) continue;
        const item = (signal, type, status, more) => ({
          id: `turn-item:${signal}`,
          threadId: THREAD,
          runId: `run:${step.end}`,
          nodeId: `node:${step.end}`,
          providerThreadId: PROVIDER_THREAD,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: step.end * 100 + 97,
          status,
          title: null,
          startedAt: at,
          completedAt: at,
          updatedAt: at,
          type,
          ...more,
        });
        const { message, answered } = step.stop;
        yield* projections.apply(
          turnItemUpdatedEvent(
            id(),
            item("request", "run_interrupt_request", "completed", { message }),
            at,
          ),
        );
        if (answered) {
          yield* projections.apply(
            turnItemUpdatedEvent(
              id(),
              item("result", "run_interrupt_result", "interrupted", { message }),
              at,
            ),
          );
        }
      } else if (step.capture !== undefined) {
        const at = yield* now;
        const stored = yield* records;
        committed = null;
        const error = yield* captures
          .execute({ threadId: THREAD, runId: `run:${step.capture}`, scopeId: scope.id })
          .pipe(
            Effect.match({ onFailure: describe, onSuccess: () => null }),
            test.waits ? Effect.raceFirst(ticking) : (it) => it,
          );
        for (const event of committed?.events ?? []) delete event.id;
        answers.push({
          capture: step.capture,
          now: DateTime.formatIso(at),
          scopeId: scope.id,
          records: stored,
          error,
          committed,
          files: files(),
          ...neighbours(),
        });
      } else if (step.restore !== undefined || step.deleteStale !== undefined) {
        const stored = yield* records;
        const ordinals = step.deleteStale ?? [step.restore];
        const chosen = ordinals.map((ordinal) =>
          stored.checkpoints.find((checkpoint) => checkpoint.ordinalWithinScope === ordinal),
        );
        const work =
          step.restore === undefined
            ? checkpoints.deleteStaleRefs({ scope, checkpoints: chosen })
            : checkpoints.restore({ targets: [{ scope, checkpoint: chosen[0] }], scopes: [scope] });
        const error = yield* work.pipe(
          Effect.match({ onFailure: messages, onSuccess: () => null }),
          test.waits ? Effect.raceFirst(ticking) : (it) => it,
        );
        answers.push({ scope: plain(scope), checkpoints: chosen, error, files: files(), ...neighbours() });
      } else if (step.undo !== undefined) {
        target = step.undo;
        undone = null;
        const stored = yield* records;
        const error = yield* rollbacks
          .execute({
            threadId: THREAD,
            providerThreadId: PROVIDER_THREAD,
            checkpointId: "checkpoint:named-by-the-target",
            scopeId: scope.id,
            requestId: "command:undo",
          })
          .pipe(
            Effect.match({
              onFailure: ({ reason, cause }) => ({ reason, causes: messages(cause) }),
              onSuccess: () => null,
            }),
            test.waits ? Effect.raceFirst(ticking) : (it) => it,
          );
        const left = undone ?? { unrestored: null, files: files(), ...neighbours() };
        answers.push({ undo: target, scopeId: scope.id, records: stored, error, ...left });
      } else if (step.diffs !== undefined) {
        const answered = [];
        for (const input of step.diffs) {
          answered.push(yield* diff({ threadId: THREAD, ...input }));
        }
        answers.push({ diffs: answered, records: yield* records });
      }
    }
    return answers;
  });

  return Effect.runPromise(
    program.pipe(
      Effect.provide(Layer.mergeAll(layerCapture, layerCheckpoints, layerDiffs, layerRollback, layerPersistence, IdAllocator.layer)),
      Effect.provide(
        ServerConfig.layerTest(repo, NodePath.join(root, "state")).pipe(Layer.provide(layerNode)),
      ),
      Effect.provide(TestClock.layer()),
      Effect.provide(Logger.layer([])),
      Effect.scoped,
    ),
  ).then((answers) => {
    NodeFS.rmSync(root, { recursive: true, force: true });
    return JSON.parse(named(JSON.stringify(answers)));
  });
}

const lines = [];
for (const test of cases) {
  if (!test.name.includes(only)) continue;
  const answers = await record(test);
  const file = NodePath.join(here, "expected", `${test.name}.json`);
  NodeFS.writeFileSync(file, `${JSON.stringify({ ...test, answers }, null, 1)}\n`);
  lines.push(test.name);
}
console.log(`recorded ${lines.length}: ${lines.join(", ")}`);
process.exit(0);
