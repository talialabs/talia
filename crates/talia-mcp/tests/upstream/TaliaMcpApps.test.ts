// Records what upstream's `McpAppRequests` answers, what it asks the agent's
// session, and which notes its apps leave for the model, for each scenario of
// `apps-scenarios.json`. `record.sh` copies this beside upstream's sources and
// runs it.
// oxlint-disable effecttsgo/node-builtin-import
import * as NodeFS from "node:fs";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import { it } from "@effect/vitest";
import {
  McpAppRequestError,
  OrchestrationV2DomainEvent,
  ProviderDriverKind,
  ProviderInstanceId,
  ProviderSessionId,
  ThreadId,
} from "@t3tools/contracts";
import * as ProviderAdapter from "@t3tools/provider-core/server/ProviderAdapter";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";

import * as ProviderReplayHarness from "../../testkit/ProviderReplayHarness.ts";
import * as McpAppModelContext from "../mcpApps/McpAppModelContext.ts";
import * as McpAppRequests from "../mcpApps/McpAppRequests.ts";
import { CodexProviderCapabilities } from "../orchestration-v2/Adapters/CodexAdapterSupport.ts";
import * as CommandReceiptStore from "../orchestration-v2/CommandReceiptStore.ts";
import * as LegacyV1ThreadImporter from "../orchestration-v2/legacy/LegacyV1ThreadImporter.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as ProviderAdapterRegistry from "../orchestration-v2/ProviderAdapterRegistry.ts";
import * as ProviderSessionManager from "../orchestration-v2/ProviderSessionManager.ts";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as ServerSettings from "../serverSettings.ts";

const script = JSON.parse(
  NodeFS.readFileSync(`${process.env.TALIA_MCP_HERE}/apps-scenarios.json`, "utf8"),
) as { tools: Array<any>; scenarios: Array<any> };
const recorded: Record<string, unknown> = {};

const instanceId = ProviderInstanceId.make("codex");
const driver = ProviderDriverKind.make("codex");
const decodeEvent = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationV2DomainEvent));
const encodeError = Schema.encodeUnknownSync(Schema.toCodecJson(McpAppRequestError));

// What the fake session does for the step being run, and what it was asked.
let fail: string | undefined;
let asked: Array<unknown> = [];

const answered = <A>(kind: "list" | "call" | "read", input: any, value: A) =>
  Effect.suspend(() => {
    const { providerThread, ...rest } = input;
    asked.push({ kind, providerThread: providerThread.id, ...rest });
    const failing = kind === "call" ? fail?.replace(/^call-/, "") : fail?.startsWith("call-") ? undefined : fail;
    if (failing === "stopped") {
      return Effect.fail(
        new ProviderAdapter.ProviderAdapterSessionStoppedError({
          driver,
          providerSessionId: ProviderSessionId.make("ps-app"),
        }),
      );
    }
    if (failing === "protocol") {
      return Effect.fail(
        new ProviderAdapter.ProviderAdapterProtocolError({ driver, detail: "It broke." }),
      );
    }
    return Effect.succeed(value);
  });

const mcpApps: ProviderAdapter.ProviderAdapterMcpApps = {
  listTools: (input) => answered("list", input, script.tools),
  callTool: (input) => answered("call", input, { content: [{ type: "text", text: "ok" }] }),
  readResource: (input) => answered("read", input, { contents: [{ uri: input.uri, text: "data" }] }),
};

const makeAdapter = (apps: boolean): ProviderAdapter.ProviderAdapter["Service"] => ({
  instanceId,
  driver,
  getCapabilities: () => Effect.succeed(CodexProviderCapabilities),
  planSelectionTransition: () => Effect.succeed({ type: "apply_on_next_turn" }),
  openSession: (input) => {
    const unsupported = () => Effect.die("unused in TaliaMcpApps");
    const runtime: ProviderAdapter.ProviderAdapterSessionRuntime = {
      instanceId,
      driver,
      providerSessionId: input.providerSessionId,
      providerSession: {
        id: input.providerSessionId,
        driver,
        providerInstanceId: instanceId,
        status: "ready",
        cwd: input.runtimePolicy.cwd ?? process.cwd(),
        model: input.modelSelection.model,
        capabilities: CodexProviderCapabilities,
        createdAt: DateTime.makeUnsafe(0),
        updatedAt: DateTime.makeUnsafe(0),
        lastError: null,
      },
      events: Stream.never,
      ensureThread: unsupported,
      resumeThread: unsupported,
      startTurn: unsupported,
      steerTurn: unsupported,
      interruptTurn: unsupported,
      respondToRuntimeRequest: unsupported,
      readThreadSnapshot: unsupported,
      rollbackThread: unsupported,
      forkThread: unsupported,
      ...(apps ? { mcpApps } : {}),
    };
    return Effect.succeed(runtime);
  },
});

const makeLayer = (apps: boolean) => {
  const layerDb = SqlitePersistence.layerMemory;
  const layerSettings = ServerSettings.layerTest();
  const layerProjection = ProjectionStore.layer.pipe(
    Layer.provide(NodeCrypto.layerDigest),
    Layer.provide(layerDb),
  );
  const layerCore = ProviderReplayHarness.layerWithRegistry(
    { name: "talia-mcp-apps" },
    ProviderAdapterRegistry.layerFromAdapters([makeAdapter(apps)]),
    { databaseLayer: layerDb, runEffectWorker: false },
  );
  const layerThreads = ThreadManagementService.layer.pipe(
    Layer.provideMerge(layerCore),
    Layer.provide(
      LegacyV1ThreadImporter.layer.pipe(Layer.provide(layerCore), Layer.provide(layerDb)),
    ),
    Layer.provide(CommandReceiptStore.layer.pipe(Layer.provide(layerDb))),
    Layer.provideMerge(layerSettings),
  );
  const layerModelContext = McpAppModelContext.layer.pipe(Layer.provide(layerDb));
  const layerRequests = McpAppRequests.layer.pipe(
    Layer.provide(Layer.mergeAll(layerCore, layerThreads, layerModelContext)),
  );
  return Layer.mergeAll(layerCore, layerProjection, layerThreads, layerModelContext, layerRequests);
};

for (const scenario of script.scenarios) {
  it.effect(scenario.name, () =>
    Effect.gen(function* () {
      const projections = yield* ProjectionStore.ProjectionStoreV2;
      const providerSessions = yield* ProviderSessionManager.ProviderSessionManagerV2;
      const requests = yield* McpAppRequests.McpAppRequests;
      const modelContext = yield* McpAppModelContext.McpAppModelContext;
      for (const event of scenario.events) yield* projections.apply(decodeEvent(event));
      if (scenario.open) {
        yield* providerSessions.open({
          threadId: ThreadId.make("thread-app"),
          providerSessionId: ProviderSessionId.make("ps-app"),
          modelSelection: { instanceId, model: "gpt-5.4" },
          runtimePolicy: {
            cwd: process.cwd(),
            runtimeMode: "full-access",
            interactionMode: "default",
          },
        });
      }
      const results: Array<unknown> = [];
      for (const step of scenario.steps) {
        yield* TestClock.adjust("1 second");
        if (step.event !== undefined) {
          yield* projections.apply(decodeEvent(step.event));
          continue;
        }
        if (step.entries !== undefined) {
          results.push({ entries: yield* modelContext.forThread(ThreadId.make(step.entries)) });
          continue;
        }
        fail = step.fail;
        asked = [];
        const call = (requests as any)[step.call](step.input) as Effect.Effect<
          unknown,
          McpAppRequestError
        >;
        const result = yield* call.pipe(
          Effect.match({
            onFailure: (error) => ({ error: encodeError(error) }),
            onSuccess: (value) => ({ ok: value ?? null }),
          }),
        );
        results.push({ ...result, asked });
      }
      recorded[scenario.name] = results;
    }).pipe(Effect.provide(makeLayer(scenario.mcpApps))),
  );
}

it("writes what was recorded", () => {
  NodeFS.writeFileSync(
    `${process.env.TALIA_DUMP_DIR}/wire/apps.json`,
    `${JSON.stringify(recorded, null, 1)}\n`,
  );
});
