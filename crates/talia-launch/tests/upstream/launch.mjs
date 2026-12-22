// Runs `orchestration.launchThread` through upstream's own ThreadLaunchService
// and writes down, per launch, the commands it dispatched, what each returned,
// the records of the thread afterwards and the answer to the client. Run by
// regenerate.sh, on stdin, in upstream's apps/server.
//
//   node --input-type=module - <out.json> <scenario>... < launch.mjs
//
// The services are those of upstream's own launch test (`McpToolkitSupport`,
// real stores on an in-memory database) with a stub agent. The `ws.ts` handler
// cannot be run alone, so the few lines around the service (3770-3934) are
// copied here: the strategy checks, the call of `ThreadMessageIntake`, the wire
// form of the answer and the mapping of errors.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeOS from "node:os";
import * as NodeChildProcess from "node:child_process";

import {
  OrchestrationV2ThreadLaunchError,
  OrchestrationV2ThreadLaunchInput,
  OrchestrationV2ThreadLaunchResult,
  ServerSettings as ServerSettingsSchema,
  ProjectId,
} from "@t3tools/contracts";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Cause from "effect/Cause";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";
import * as Schema from "effect/Schema";
import * as SqlClient from "effect/sql/SqlClient";
import { TestClock } from "effect/testing";

import * as McpToolkitSupport from "./testkit/McpToolkitSupport.ts";
import { ClaudeProviderCapabilities } from "./src/orchestration-v2/Adapters/ClaudeAdapterSupport.ts";
import * as ProviderAdapterRegistry from "./src/orchestration-v2/ProviderAdapterRegistry.ts";
import * as ThreadLaunch from "./src/orchestration-v2/ThreadLaunchService.ts";
import * as ThreadManagement from "./src/orchestration-v2/ThreadManagementService.ts";
import * as ThreadMessageIntake from "./src/orchestration-v2/ThreadMessageIntake.ts";
import { projectThreadProjectionForWire } from "./src/orchestration-v2/WireProjection.ts";
import * as ServerConfig from "./src/config.ts";
import * as ServerSettings from "./src/serverSettings.ts";
import * as DocumentText from "./src/provider/DocumentText.ts";
import { provideDeterministicTestRuntime } from "./testkit/DeterministicRuntime.ts";
import * as StubAdapter from "./testkit/story/StubAdapter.ts";
import { turnScopedSelectionTransition } from "@t3tools/provider-core/server/selectionTransition";

const [out, scenariosPath] = process.argv.slice(2);

let seed = 0;
const reseed = () => (seed = 0x1234_5678);
globalThis.crypto.getRandomValues = (array) => {
  const bytes = new Uint8Array(array.buffer, array.byteOffset, array.byteLength);
  for (let i = 0; i < bytes.length; i += 1) {
    seed = (seed + 0x6d2b_79f5) | 0; // mulberry32
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    bytes[i] = (t ^ (t >>> 14)) >>> 24;
  }
  return array;
};

const logger = Logger.make(({ logLevel, message }) => {
  if (logLevel === "Error" || logLevel === "Fatal") {
    console.error(`[${logLevel}]`, ...(Array.isArray(message) ? message : [message]));
  }
});

/** JSON as upstream stores it. */
const plain = (value) =>
  value === undefined ? null : JSON.parse(JSON.stringify(value));

const encode = (schema) => Schema.encodeUnknownSync(Schema.toCodecJson(schema));
const encodeResult = encode(OrchestrationV2ThreadLaunchResult);
const encodeError = encode(OrchestrationV2ThreadLaunchError);
const encodeSettings = encode(ServerSettingsSchema);
const decodeInput = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationV2ThreadLaunchInput));

/** `ws.ts:3862-3932`. */
const mapLaunchError = (input, error) => {
  const made = (message, extra = {}) =>
    new OrchestrationV2ThreadLaunchError({
      commandId: input.commandId,
      projectId: input.projectId,
      message,
      cause: error,
      ...extra,
    });
  if (error._tag === "ThreadLaunchError") {
    return made("Failed to launch thread", {
      ...(error.cause?._tag === "OrchestratorThreadAlreadyExistsError"
        ? { threadIdTaken: true }
        : {}),
    });
  }
  return made(error.message);
};

const runScenario = Effect.fn("runScenario")(function* (scenario) {
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "launch-"));
  const workspaces = {
    plain: NodePath.join(root, "plain"),
    git: NodePath.join(root, "git"),
    missing: NodePath.join(root, "missing"),
  };
  NodeFS.mkdirSync(workspaces.plain);
  NodeFS.mkdirSync(workspaces.git);
  NodeChildProcess.execFileSync("git", ["init", "-q", "-b", "trunk", workspaces.git]);

  const stub = StubAdapter.make({
    key: "claudeAgent",
    config: {
      driver: "claudeAgent",
      capabilities: ClaudeProviderCapabilities,
      planSelectionTransition: () => Effect.succeed(turnScopedSelectionTransition()),
    },
    calls: { suspend: () => Effect.succeed(undefined) },
    turns: new Map(),
  });
  const adapter = { ...stub, getCapabilities: () => Effect.succeed(ClaudeProviderCapabilities) };
  const settings = {
    providerInstances: { claudeAgent: { driver: "claudeAgent", enabled: true } },
    ...scenario.settings,
  };

  // Commands dispatched by the launch, in order. The release of the run waits
  // until the answer is written down, so that answer is the same in every run.
  let log;
  let latch;
  let pending = 0;
  const base = McpToolkitSupport.makeMcpTestBaseLayer({
    prefix: "talia-launch-",
    name: "talia-launch",
    baseDir: root,
    adapterRegistry: ProviderAdapterRegistry.layerFromAdapters([adapter]),
    settings,
  });
  const overrides = Layer.effect(
    ThreadManagement.ThreadManagementService,
    Effect.map(ThreadManagement.ThreadManagementService, (service) =>
      ThreadManagement.ThreadManagementService.of({
        ...service,
        dispatch: (command) =>
          Effect.gen(function* () {
            if (command.type.startsWith("prepared-run.")) {
              pending += 1;
              yield* Deferred.await(latch);
            }
            const entry = { command: plain(command) };
            log?.push(entry);
            return yield* service.dispatch(command).pipe(
              Effect.tap((done) =>
                Effect.gen(function* () {
                  entry.ok = {
                    sequence: done.sequence,
                    replayed: done.replayed === true,
                    events: plain(done.storedEvents),
                  };
                  entry.records = yield* records(command.threadId);
                }),
              ),
              Effect.tapError((error) =>
                Effect.sync(() => {
                  entry.error = { tag: error._tag, message: error.message };
                }),
              ),
              Effect.ensuring(
                Effect.sync(() => {
                  if (command.type.startsWith("prepared-run.")) pending -= 1;
                }),
              ),
            );
          }),
      }),
    ),
  ).pipe(Layer.provideMerge(base));
  const layer = Layer.mergeAll(Layer.fresh(ThreadLaunch.layer), DocumentText.layer).pipe(
    Layer.provideMerge(overrides),
    Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
  );
  const runtime = yield* Layer.build(layer);
  const threads = Context.get(runtime, ThreadManagement.ThreadManagementService);
  const launches = Context.get(runtime, ThreadLaunch.ThreadLaunchService);
  const config = Context.get(runtime, ServerConfig.ServerConfig);
  const serverSettings = Context.get(runtime, ServerSettings.ServerSettingsService);
  const sql = Context.get(runtime, SqlClient.SqlClient);

  const records = (threadId) =>
    threads.getThreadProjection(threadId).pipe(
      Effect.map(({ visibleTurnItems: _v, updatedAt: _u, ...rest }) => plain(rest)),
      Effect.orElseSucceed(() => null),
    );

  const launch = (wire) =>
    Effect.gen(function* () {
      const input = decodeInput(wire);
      return yield* Effect.gen(function* () {
        const workspaceStrategy = yield* launches.resolveClientWorkspaceStrategy(input);
        yield* launches.checkWorktreeBase({
          commandId: input.commandId,
          projectId: input.projectId,
          workspaceStrategy,
        });
        return yield* ThreadMessageIntake.launchThread({
          commandId: input.commandId,
          ...(input.threadId === undefined ? {} : { threadId: input.threadId }),
          ...(input.reuseExistingThread === undefined
            ? {}
            : { reuseExistingThread: input.reuseExistingThread }),
          projectId: input.projectId,
          title: input.title,
          ...(input.generateTitle === undefined ? {} : { generateTitle: input.generateTitle }),
          modelSelection: input.modelSelection,
          runtimeMode: input.runtimeMode,
          interactionMode: input.interactionMode,
          workspaceStrategy,
          ...(input.group === undefined ? {} : { group: input.group }),
          ...(input.initialMessage === undefined
            ? {}
            : {
                initialMessage: {
                  ...(input.initialMessage.messageId === undefined
                    ? {}
                    : { messageId: input.initialMessage.messageId }),
                  text: input.initialMessage.text,
                  attachments: input.initialMessage.attachments,
                  ...(input.initialMessage.context === undefined
                    ? {}
                    : { context: input.initialMessage.context }),
                },
              }),
          createdBy: "user",
          creationSource: input.creationSource ?? "web",
        });
      }).pipe(
        Effect.map((result) => ({
          ok: encodeResult({
            ...result,
            projection: projectThreadProjectionForWire(result.projection),
          }),
        })),
        Effect.catch((error) =>
          Effect.succeed({ error: encodeError(mapLaunchError(input, error)) }),
        ),
      );
    });

  const listing = () =>
    NodeFS.existsSync(config.attachmentsDir)
      ? NodeFS.readdirSync(config.attachmentsDir).toSorted()
      : [];

  const steps = [];
  const now = "1970-01-01T00:00:00.000Z";
  for (const step of scenario.steps) {
    if (step.project !== undefined) {
      const folder = workspaces[step.workspace ?? "plain"];
      yield* sql`
        INSERT INTO projection_projects
          (project_id, title, workspace_root, scripts_json, created_at, updated_at)
        VALUES (${step.project}, ${step.project}, ${folder}, '[]', ${now}, ${now})
      `;
      steps.push({ project: step.project, workspace: step.workspace ?? "plain" });
    } else if (step.upload !== undefined) {
      NodeFS.writeFileSync(NodePath.join(config.attachmentsDir, step.upload.file), step.upload.text);
      steps.push(step);
    } else if (step.setup !== undefined) {
      latch = yield* Deferred.make();
      yield* Deferred.succeed(latch, undefined);
      log = [];
      yield* Context.get(runtime, ThreadManagement.ThreadManagementService)
        .dispatch(step.setup)
        .pipe(Effect.ignore);
      steps.push({ setup: log });
      log = undefined;
    } else {
      latch = yield* Deferred.make();
      log = [];
      const answer = yield* launch(step.launch).pipe(Effect.provide(runtime));
      const before = log.length;
      yield* Deferred.succeed(latch, undefined);
      // The preparation runs in the background; wait until it has nothing left.
      let seen = -1;
      while (pending > 0 || seen !== log.length) {
        seen = log.length;
        yield* TestClock.withLive(Effect.sleep("200 millis"));
      }
      const dispatches = log;
      log = undefined;
      steps.push({
        launch: step.launch,
        answer,
        dispatches,
        answeredBeforeRelease: before,
        attachments: listing(),
      });
    }
  }
  const current = encodeSettings(yield* serverSettings.getSettings);
  const text = numbered({ name: scenario.name, settings: current, steps });
  NodeFS.rmSync(root, { recursive: true, force: true });
  return text
    .replaceAll(NodeFS.realpathSync(NodeOS.tmpdir()) + "/" + NodePath.basename(root), "/workspaces")
    .replaceAll(root, "/workspaces")
    // The harness's own folder, which its runtime policy gives every thread.
    .replace(/[^"]*\/t3-orchestrator-v2-[^"/]*/g, "/workspace");
});

// Upstream draws the ids of claimed attachments from the system's randomness.
// They are numbered, so that a second recording is the same as the first.
const drawn = new Map();
function numbered(recording) {
  const text = JSON.stringify(recording).replace(
    /(?<=thread-web-)[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/g,
    (id) => {
      if (!drawn.has(id)) {
        drawn.set(id, `00000000-0000-4000-8000-${String(drawn.size + 1).padStart(12, "0")}`);
      }
      return drawn.get(id);
    },
  );
  const renamed = JSON.parse(text);
  for (const step of renamed.steps) step.attachments?.sort();
  return JSON.stringify(renamed, null, 1);
}

const all = (await import(scenariosPath)).default;
const results = [];
for (const scenario of all) {
  reseed();
  results.push(
    await Effect.runPromise(
      runScenario(scenario).pipe(
        Effect.scoped,
        Effect.provide(Logger.layer([logger])),
        provideDeterministicTestRuntime,
      ),
    ),
  );
  console.error(`${scenario.name}: done`);
}
NodeFS.writeFileSync(out, `[\n${results.join(",\n")}\n]\n`);
