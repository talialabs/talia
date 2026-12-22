// talia: records what upstream answers for t3_pending_request, the tool that reads and
// answers the questions a thread waits on. Not upstream code. See record.sh.
//
// The orchestrator, the projections and the MCP server are upstream's, over an in-memory
// database. The questions are made-up rows, and no provider runs.
//
// Writes wire/pending-tools.json: the events it started from and each call with its result.
import { NodeHttpServer } from "@effect/platform-node";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import { it } from "@effect/vitest";
import {
  EventId,
  MessageId,
  NodeId,
  OrchestrationV2DomainEvent,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  ProviderSessionId,
  RunAttemptId,
  RunId,
  RuntimeRequestId,
  ThreadId,
  TurnItemId,
} from "@t3tools/contracts";
import type * as ProviderAdapter from "@t3tools/provider-core/server/ProviderAdapter";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { HttpBody, HttpClient, HttpRouter } from "effect/http";

import { HistoryReads } from "../diagnostics/HistoryReads.ts";
import { PeerLinks } from "../peer/PeerLinks.ts";
import * as ProviderReplayHarness from "../../testkit/ProviderReplayHarness.ts";
import { CodexProviderCapabilities } from "../orchestration-v2/Adapters/CodexAdapterSupport.ts";
import * as CommandReceiptStore from "../orchestration-v2/CommandReceiptStore.ts";
import * as LegacyV1ThreadImporter from "../orchestration-v2/legacy/LegacyV1ThreadImporter.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as ProviderAdapterRegistry from "../orchestration-v2/ProviderAdapterRegistry.ts";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as McpHttpServer from "./McpHttpServer.ts";
import type * as McpInvocationContext from "./McpInvocationContext.ts";
import * as McpSessionRegistry from "./McpSessionRegistry.ts";
import { header, parseBody, writeJson } from "./TaliaMcpDump.ts";
import { environmentId, layerOutsideClients, toolHandlerServices } from "./TaliaMcpServices.ts";

const instanceId = ProviderInstanceId.make("codex");
const driver = ProviderDriverKind.make("codex");
const modelSelection = { instanceId, model: "gpt-5.4" };
const at = (minutes: number) =>
  DateTime.makeUnsafe(`2026-01-01T00:${String(minutes).padStart(2, "0")}:00.000Z`);

// Who calls: the thread its token stands for.
const callers: Record<string, { thread: string }> = {
  full: { thread: "t-full" },
  limited: { thread: "t-limited" },
  plan: { thread: "t-plan" },
  idle: { thread: "t-idle" },
};
const scopeOf = (name: string): McpInvocationContext.McpThreadInvocationScope | undefined => {
  const caller = callers[name];
  return caller === undefined
    ? undefined
    : {
        environmentId,
        requestNamespace: "namespace-talia",
        thread: {
          threadId: ThreadId.make(caller.thread),
          providerSessionId: "namespace-talia",
          providerInstanceId: instanceId,
        },
        client: undefined,
        capabilities: new Set(["orchestration"]),
        issuedAt: 1,
      };
};

const stubAdapter: ProviderAdapter.ProviderAdapter["Service"] = {
  instanceId,
  driver,
  getCapabilities: () => Effect.succeed(CodexProviderCapabilities),
  planSelectionTransition: () => Effect.succeed({ type: "apply_on_next_turn" }),
  openSession: () => Effect.die("the recorder opens no provider session"),
};

const seed: Array<OrchestrationV2DomainEvent> = [];
let events = 0;
const event = (type: string, threadId: string, payload: unknown, minutes = 0) => {
  seed.push({
    id: EventId.make(`seed:${++events}`),
    type,
    threadId: ThreadId.make(threadId),
    occurredAt: at(minutes),
    payload,
  } as OrchestrationV2DomainEvent);
};
const thread = (id: string, over: Record<string, unknown> = {}) =>
  event("thread.created", id, {
    id: ThreadId.make(id),
    projectId: ProjectId.make("project:one"),
    title: `Thread ${id}`,
    providerInstanceId: instanceId,
    modelSelection,
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    createdBy: "user",
    creationSource: "web",
    activeProviderThreadId: null,
    lineage: { rootThreadId: ThreadId.make(id), parentThreadId: null, relationshipToParent: null },
    forkedFrom: null,
    createdAt: at(0),
    updatedAt: at(0),
    archivedAt: null,
    settledOverride: null,
    settledAt: null,
    lastVisitedAt: null,
    deletedAt: null,
    ...over,
  });
const run = (threadId: string) =>
  event("run.created", threadId, {
    id: RunId.make(`run:${threadId}:1`),
    threadId: ThreadId.make(threadId),
    ordinal: 1,
    providerInstanceId: instanceId,
    modelSelection,
    providerThreadId: null,
    userMessageId: MessageId.make(`message:${threadId}:1`),
    rootNodeId: NodeId.make(`node:${threadId}:1`),
    activeAttemptId: RunAttemptId.make(`attempt:${threadId}:1`),
    status: "running",
    requestedAt: at(1),
    startedAt: at(1),
    completedAt: null,
    checkpointId: null,
    contextHandoffId: null,
  });
const session = (threadId: string) =>
  event("provider-session.attached", threadId, {
    id: ProviderSessionId.make(`session:${threadId}`),
    driver,
    providerInstanceId: instanceId,
    status: "waiting",
    cwd: "/work/one",
    model: "gpt-5.4",
    capabilities: CodexProviderCapabilities,
    extensionStatuses: [],
    createdAt: at(1),
    updatedAt: at(1),
    lastError: null,
  });

const questions = [
  {
    id: "Which color?",
    header: "Color",
    question: "Which color?",
    options: [
      { label: "Red", description: "Like a rose" },
      { label: "Blue", description: "Like the sky", value: "blue" },
    ],
    multiSelect: false,
  },
  { id: "0", header: "Count", question: "How many?", options: [] },
];
// One request of a thread, with the card that shows it.
let cards = 0;
const request = (threadId: string, id: string, kind: string, status: string) => {
  const ordinal = ++cards;
  const node = NodeId.make(`node:${id}`);
  const runId = RunId.make(`run:${threadId}:1`);
  const open = status === "pending";
  event("node.updated", threadId, {
    id: node,
    threadId: ThreadId.make(threadId),
    runId,
    parentNodeId: null,
    rootNodeId: NodeId.make(`node:${threadId}:1`),
    kind: kind === "user_input" ? "user_input_request" : "approval_request",
    status: open ? "waiting" : "completed",
    countsForRun: false,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    runtimeRequestId: RuntimeRequestId.make(id),
    checkpointScopeId: null,
    startedAt: at(1),
    completedAt: open ? null : at(2),
  });
  event("runtime-request.updated", threadId, {
    id: RuntimeRequestId.make(id),
    nodeId: node,
    providerTurnId: null,
    nativeRequestRef: null,
    kind,
    status,
    responseCapability: {
      type: "live",
      providerSessionId: ProviderSessionId.make(`session:${threadId}`),
    },
    createdAt: at(1),
    resolvedAt: open ? null : at(2),
  });
  const base = {
    id: TurnItemId.make(`item:${id}`),
    threadId: ThreadId.make(threadId),
    runId,
    nodeId: node,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal,
    status: open ? "waiting" : "completed",
    title: null,
    startedAt: at(1),
    completedAt: open ? null : at(2),
    updatedAt: at(1),
    requestId: RuntimeRequestId.make(id),
  };
  event(
    "turn-item.updated",
    threadId,
    kind === "user_input"
      ? { ...base, type: "user_input_request", questions }
      : { ...base, type: "approval_request", requestKind: "command", options: [] },
  );
};

for (const id of ["t-full", "t-limited", "t-plan"]) {
  thread(id, {
    ...(id === "t-limited" ? { runtimeMode: "approval-required" } : {}),
    ...(id === "t-plan" ? { interactionMode: "plan" } : {}),
  });
  run(id);
}
thread("t-idle");
thread("t-asker", {
  createdBy: "agent",
  lineage: {
    rootThreadId: ThreadId.make("t-full"),
    parentThreadId: ThreadId.make("t-full"),
    relationshipToParent: "subagent",
  },
});
run("t-asker");
session("t-asker");
request("t-asker", "request:done", "user_input", "resolved");
request("t-asker", "request:dropped", "user_input", "cancelled");
request("t-asker", "request:allow", "command", "pending");
request("t-asker", "request:one", "user_input", "pending");
request("t-asker", "request:two", "user_input", "pending");

interface Call {
  readonly label: string;
  readonly caller: string;
  readonly tool: string;
  readonly arguments: Record<string, unknown>;
}
const ask = (label: string, args: Record<string, unknown>, caller = "full"): Call => ({
  label,
  caller,
  tool: "t3_pending_request",
  arguments: args,
});
const asker = "t-asker";
const read = (label: string, requestId: string, caller = "full") =>
  ask(label, { action: "read", threadId: asker, requestId }, caller);
const respond = (
  label: string,
  requestId: string,
  answers: Record<string, unknown>,
  caller = "full",
) => ask(label, { action: "respond", threadId: asker, requestId, answers }, caller);
const red = { "Which color?": "Red" };

const calls: ReadonlyArray<Call> = [
  ask("list", { action: "list", threadId: asker }),
  ask("list its own", { action: "list" }),
  ask("list by a limited caller", { action: "list", threadId: asker }, "limited"),
  ask("list after the run", { action: "list", threadId: asker }, "idle"),
  ask("list a thread that is not there", { action: "list", threadId: "t-none" }),
  ask("no action", {}),
  ask("an action nobody knows", { action: "answer" }),
  read("read", "request:one"),
  ask("read without an id", { action: "read", threadId: asker }),
  read("read one that was answered", "request:done"),
  read("read one that was cancelled", "request:dropped"),
  read("read a permission", "request:allow"),
  read("read one that is not there", "request:none"),
  ask("answer without an id", { action: "respond", threadId: asker, answers: red }),
  ask("answer without answers", { action: "respond", threadId: asker, requestId: "request:one" }),
  ask("answers as text", {
    action: "respond",
    threadId: asker,
    requestId: "request:one",
    answers: JSON.stringify(red),
  }),
  respond("answer a permission", "request:allow", red),
  respond("answer one that was answered", "request:done", red),
  respond("answer one that is not there", "request:none", red),
  respond("answer a question nobody asked", "request:one", { colour: "Red" }),
  respond("answer above the caller", "request:one", red, "limited"),
  respond("answer while planning", "request:one", red, "plan"),
  respond("answer after the run", "request:one", red, "idle"),
  respond("answer", "request:one", red),
  respond("answer again", "request:one", red),
  respond("answer with quoted ids", "request:two", { '"Which color?"': "Blue", '"0"': "3" }),
  ask("list after answering", { action: "list", threadId: asker }),
  ask("list in this environment", { action: "list", threadId: asker, environmentId }),
  ask("read a thread that is not there", {
    action: "read",
    threadId: "t-none",
    requestId: "request:one",
  }),
];

const services = () => {
  const layerDb = SqlitePersistence.layerMemory;
  const layerProjection = ProjectionStore.layer.pipe(
    Layer.provide(NodeCrypto.layerDigest),
    Layer.provide(layerDb),
  );
  const layerCore = ProviderReplayHarness.layerWithRegistry(
    { name: "talia-pending" },
    ProviderAdapterRegistry.layerFromAdapters([stubAdapter]),
    { databaseLayer: layerDb, runEffectWorker: false },
  );
  const layerThreads = ThreadManagementService.layer.pipe(
    Layer.provideMerge(layerCore),
    Layer.provide(
      LegacyV1ThreadImporter.layer.pipe(Layer.provide(layerCore), Layer.provide(layerDb)),
    ),
    Layer.provide(CommandReceiptStore.layer.pipe(Layer.provide(layerDb))),
    Layer.provideMerge(ServerSettings.layerTest()),
  );
  return Layer.mergeAll(
    layerDb,
    layerCore,
    layerProjection,
    layerThreads,
    Layer.succeed(HistoryReads, null),
    // No environment is linked.
    Layer.mock(PeerLinks)({ get: () => Effect.succeed(Option.none()) }),
  );
};

it.live(
  "talia: pending requests",
  () =>
    Effect.gen(function* () {
      const real = yield* Layer.build(services());
      const mocked = yield* Layer.build(toolHandlerServices);
      // The real services win over the mocks of the same kind.
      const context = Context.merge(mocked, real);
      const projections = Context.get(context, ProjectionStore.ProjectionStoreV2);
      for (const one of seed) yield* projections.apply(one);

      const registry = Layer.mock(McpSessionRegistry.McpSessionRegistry)({
        resolve: (presented) => Effect.succeed(scopeOf(presented)),
      });
      const server = McpHttpServer.layer.pipe(
        Layer.provide(registry),
        Layer.provide(layerOutsideClients),
        Layer.provide(Layer.succeedContext(context)),
      );
      yield* HttpRouter.serve(server, {
        disableListenLog: true,
        disableLogger: process.env.TALIA_MCP_LOG !== "1",
      }).pipe(Layer.build);

      const http = yield* HttpClient.HttpClient;
      let nextId = 1;
      const post = (token: string, body: unknown, session?: string) =>
        http.post("/mcp", {
          headers: {
            accept: "application/json, text/event-stream",
            authorization: `Bearer ${token}`,
            ...(session === undefined ? {} : { "mcp-session-id": session }),
          },
          body: HttpBody.text(JSON.stringify(body), "application/json"),
        });
      const recorded: Array<unknown> = [];
      for (const given of calls) {
        const opened = yield* post(given.caller, {
          jsonrpc: "2.0",
          id: nextId++,
          method: "initialize",
          params: {
            protocolVersion: "2025-06-18",
            capabilities: {},
            clientInfo: { name: "talia-recorder", version: "1.0.0" },
          },
        });
        const answer = yield* post(
          given.caller,
          {
            jsonrpc: "2.0",
            id: nextId++,
            method: "tools/call",
            params: { name: given.tool, arguments: given.arguments },
          },
          opened.headers["mcp-session-id"],
        );
        const parsed = parseBody(answer.headers["content-type"], yield* answer.text);
        const body = parsed.value as { readonly result?: unknown; readonly error?: unknown };
        recorded.push({
          ...given,
          ...(body.error === undefined ? { result: body.result } : { error: body.error }),
        });
      }
      const encode = Schema.encodeSync(Schema.toCodecJson(OrchestrationV2DomainEvent));
      writeJson("wire/pending-tools.json", {
        ...header(),
        environmentId,
        callers,
        seed: seed.map((one) => encode(one)),
        calls: recorded,
      });
    }).pipe(Effect.scoped, Effect.provide(NodeHttpServer.layerTest)),
  120_000,
);
