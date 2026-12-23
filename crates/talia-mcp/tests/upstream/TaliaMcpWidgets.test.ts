// talia: records what upstream answers for t3_widget_set, t3_widget_list and t3_widget_delete,
// which its server only has with the `home_widgets` flag on. Not upstream code. See record.sh.
//
// The orchestrator, the projections, the widget service and the MCP server are upstream's, over
// an in-memory database. The threads are made-up rows, one with a run, and no provider runs.
//
// Writes widget-tools.json (the tools as they are listed, for the crate's data/) and
// wire/widget-tools.json: what it started from and each call with its result. A widget's id is
// random, so calls and answers name the n-th created widget `home-widget:$n`.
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
  RunAttemptId,
  RunId,
  ThreadId,
} from "@t3tools/contracts";
import type * as ProviderAdapter from "@t3tools/provider-core/server/ProviderAdapter";
import * as FeatureFlags from "@t3tools/shared/FeatureFlags";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { HttpBody, HttpClient, HttpRouter } from "effect/http";

import { HistoryReads } from "../diagnostics/HistoryReads.ts";
import * as HomeWidgets from "../homeWidgets.ts";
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
import { header, parseBody, writeJson, writeText } from "./TaliaMcpDump.ts";
import { clientScope } from "./TaliaMcpLinkedCalls.ts";
import { environmentId, layerOutsideClients, toolHandlerServices } from "./TaliaMcpServices.ts";

const instanceId = ProviderInstanceId.make("codex");
const driver = ProviderDriverKind.make("codex");
const modelSelection = { instanceId, model: "gpt-5.4" };
const at = DateTime.makeUnsafe("2026-01-01T00:00:00.000Z");
const names = ["t3_widget_set", "t3_widget_list", "t3_widget_delete"];

const thread: McpInvocationContext.McpThreadInvocationScope = {
  environmentId,
  requestNamespace: "namespace-talia",
  thread: {
    threadId: ThreadId.make("t-full"),
    providerSessionId: "namespace-talia",
    providerInstanceId: instanceId,
  },
  client: undefined,
  capabilities: new Set(["orchestration"]),
  issuedAt: 1,
};
const idle: McpInvocationContext.McpThreadInvocationScope = {
  ...thread,
  thread: { ...thread.thread, threadId: ThreadId.make("t-idle") },
};
const running = (threadId: string): McpInvocationContext.McpThreadInvocationScope => ({
  ...thread,
  thread: { ...thread.thread, threadId: ThreadId.make(threadId) },
});
const scopeOf = (token: string) => {
  if (token === "full") return thread;
  if (token === "idle") return idle;
  // Threads of this environment that a link started.
  if (token === "started-by-link") return running("t-linked");
  if (token === "adopted") return running("t-adopted");
  const level = /^link-(.*)$/.exec(token)?.[1];
  return level === undefined ? undefined : clientScope(environmentId, level as never);
};

const stubAdapter: ProviderAdapter.ProviderAdapter["Service"] = {
  instanceId,
  driver,
  getCapabilities: () => Effect.succeed(CodexProviderCapabilities),
  planSelectionTransition: () => Effect.succeed({ type: "apply_on_next_turn" }),
  openSession: () => Effect.die("the recorder opens no provider session"),
};

const seeded = (type: string, threadId: string, payload: unknown, id: number) =>
  ({
    id: EventId.make(`seed:${id}`),
    type,
    threadId: ThreadId.make(threadId),
    occurredAt: at,
    payload,
  }) as OrchestrationV2DomainEvent;
const created = (threadId: string, id: number, over: Record<string, unknown> = {}) =>
  seeded(
    "thread.created",
    threadId,
    {
      id: ThreadId.make(threadId),
      projectId: ProjectId.make("project:one"),
      title: `Thread ${threadId}`,
      providerInstanceId: instanceId,
      modelSelection,
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: null,
      createdBy: "user",
      creationSource: "web",
      activeProviderThreadId: null,
      lineage: {
        rootThreadId: ThreadId.make(threadId),
        parentThreadId: null,
        relationshipToParent: null,
      },
      forkedFrom: null,
      createdAt: at,
      updatedAt: at,
      archivedAt: null,
      settledOverride: null,
      settledAt: null,
      lastVisitedAt: null,
      deletedAt: null,
      ...over,
    },
    id,
  );
const run = (threadId: string, id: number) =>
  seeded(
    "run.created",
    threadId,
    {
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
      requestedAt: at,
      startedAt: at,
      completedAt: null,
      checkpointId: null,
      contextHandoffId: null,
    },
    id,
  );
const seed: Array<OrchestrationV2DomainEvent> = [
  created("t-full", 1),
  run("t-full", 2),
  created("t-idle", 3),
  created("t-linked", 4, {
    linkOrigin: { sessionId: "session-link", label: "Laptop", access: "approval-required" },
  }),
  run("t-linked", 5),
  created("t-adopted", 6, {
    linkOrigin: {
      sessionId: "session-link",
      label: "Laptop",
      access: "approval-required",
      adopted: true,
    },
  }),
  run("t-adopted", 7),
];

interface Call {
  readonly label: string;
  readonly caller: string;
  readonly tool: string;
  readonly arguments: Record<string, unknown>;
}
const call = (label: string, tool: string, args: Record<string, unknown>, caller = "full") => ({
  label,
  caller,
  tool,
  arguments: args,
});
const set = (label: string, args: Record<string, unknown>, caller = "full"): Call =>
  call(label, "t3_widget_set", args, caller);
const list = (label: string, caller = "full"): Call => call(label, "t3_widget_list", {}, caller);
const drop = (label: string, id: string, caller = "full"): Call =>
  call(label, "t3_widget_delete", { id }, caller);

const text = { type: "text", text: "Ready" };
const everything = {
  title: "Build",
  elements: [
    { type: "text", text: "  42  ", style: "metric", tone: "success" },
    { type: "gauge", label: "Disk", value: 0.5, valueText: "half" },
    {
      type: "list",
      toggleable: true,
      items: [{ text: "Ship it", detail: "today", done: false }, { text: "Rest" }],
    },
    {
      type: "row",
      items: [
        { type: "text", text: "a" },
        { type: "button", label: "Open", action: { type: "url", url: "https://example.com/" } },
      ],
    },
    { type: "button", label: "Again", action: { type: "prompt", text: "Run the tests" } },
    { type: "counter", label: "Coffee", value: 2, step: 1 },
    { type: "button", label: "Run", action: { type: "runTask", scheduledTaskId: "task-1" } },
  ],
};
const prompting = {
  title: "Ask",
  elements: [{ type: "button", label: "Go", action: { type: "prompt", text: "go" } }],
};

const calls: ReadonlyArray<Call> = [
  list("list none"),
  set("a thread that does not run sets one", { title: "Idle", elements: [text] }, "idle"),
  drop("a thread that does not run deletes one", "home-widget:none", "idle"),
  list("a thread that does not run lists", "idle"),
  set("create every element", everything),
  set("null for what may be left out", {
    id: null,
    title: "Nulls",
    elements: [{ type: "text", text: "a", style: null, tone: null }],
  }),
  set("create a second", { title: "Second", elements: [text] }),
  list("list two"),
  set("replace the first", { id: "home-widget:$1", title: "Build 2", elements: [text] }),
  list("list after replacing"),
  set("replace one that is not there", { id: "home-widget:none", title: "x", elements: [text] }),
  drop("delete the second", "home-widget:$2"),
  drop("delete it again", "home-widget:$2"),
  list("list one"),
  set("nothing given", {}),
  set("no elements", { title: "x", elements: [] }),
  set("a blank title", { title: "  ", elements: [text] }),
  set("a long title", { title: "x".repeat(61), elements: [text] }),
  set("thirteen elements", { title: "x", elements: Array.from({ length: 13 }, () => text) }),
  set("a gauge over one", {
    title: "x",
    elements: [{ type: "gauge", label: "l", value: 2 }],
  }),
  set("a link that is not https", {
    title: "x",
    elements: [{ type: "button", label: "l", action: { type: "url", url: "http://a.b/" } }],
  }),
  set("an element nobody knows", { title: "x", elements: [{ type: "chart" }] }),
  set("an argument nobody knows", { title: "x", elements: [text], colour: "red" }),
  call("delete without an id", "t3_widget_delete", {}),
  call("list with an argument", "t3_widget_list", { id: "home-widget:$1" }),
  set("a link sets one", { title: "From a link", elements: [text] }, "link-full-access"),
  set("a link with a prompt button", prompting, "link-full-access"),
  set(
    "a link with a prompt button on the thread's widget",
    { id: "home-widget:$1", ...prompting },
    "link-full-access",
  ),
  ...["read-only", "approval-required", "auto-accept-edits", "auto"].flatMap((level) => [
    set(`set by a link: ${level}`, { title: level, elements: [text] }, `link-${level}`),
    list(`list by a link: ${level}`, `link-${level}`),
    drop(`delete by a link: ${level}`, "home-widget:none", `link-${level}`),
  ]),
  set("a thread a link started sets one", { title: "x", elements: [text] }, "started-by-link"),
  drop("a thread a link started deletes one", "home-widget:$1", "started-by-link"),
  list("a thread a link started lists", "started-by-link"),
  set("an adopted thread sets one", { title: "Adopted", elements: [text] }, "adopted"),
  drop("delete a blank id", "  "),
  drop("delete an id with spaces around it", "  home-widget:$1  "),
  list("list at the end"),
];

const services = () => {
  const layerDb = SqlitePersistence.layerMemory;
  const layerProjection = ProjectionStore.layer.pipe(
    Layer.provide(NodeCrypto.layerDigest),
    Layer.provide(layerDb),
  );
  const layerCore = ProviderReplayHarness.layerWithRegistry(
    { name: "talia-widgets" },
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
    HomeWidgets.layer.pipe(Layer.provide(layerDb), Layer.provide(NodeCrypto.layer)),
    FeatureFlags.layerTest({ homeWidgets: true }),
    Layer.succeed(HistoryReads, null),
    // No environment is linked.
    Layer.mock(PeerLinks)({ get: () => Effect.succeed(Option.none()) }),
  );
};

it.live(
  "talia: widget tools",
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
      const request = (token: string, method: string, params: unknown) =>
        Effect.gen(function* () {
          const headers = {
            accept: "application/json, text/event-stream",
            authorization: `Bearer ${token}`,
          };
          const send = (body: unknown, more: Record<string, string>) =>
            http.post("/mcp", {
              headers: { ...headers, ...more },
              body: HttpBody.text(JSON.stringify(body), "application/json"),
            });
          const opened = yield* send(
            {
              jsonrpc: "2.0",
              id: nextId++,
              method: "initialize",
              params: {
                protocolVersion: "2025-06-18",
                capabilities: {},
                clientInfo: { name: "talia-recorder", version: "1.0.0" },
              },
            },
            {},
          );
          const answer = yield* send(
            { jsonrpc: "2.0", id: nextId++, method, params },
            { "mcp-session-id": opened.headers["mcp-session-id"] ?? "" },
          );
          return parseBody(answer.headers["content-type"], yield* answer.text).value as {
            readonly result?: any;
            readonly error?: unknown;
          };
        });

      // The tools as a thread is listed them, and the names around them.
      const listed = yield* request("full", "tools/list", {});
      const tools = listed.result.tools as Array<{ readonly name: string }>;
      const order = ["name", "title", "description", "inputSchema", "outputSchema"];
      const lines = names.map((name) => {
        const tool = tools.find((one) => one.name === name) as Record<string, unknown>;
        const keys = [
          ...order.filter((key) => key in tool),
          ...Object.keys(tool).filter((key) => !order.includes(key)),
        ];
        return JSON.stringify({
          listedTo: "everyone",
          tool: Object.fromEntries(keys.map((key) => [key, tool[key]])),
        });
      });
      writeText("widget-tools.json", `[\n${lines.join(",\n")}\n]\n`);

      const ids: Array<string> = [];
      const named = (value: unknown) => {
        let written = JSON.stringify(value);
        for (const [index, id] of ids.entries()) {
          written = written.replaceAll(id, `home-widget:$${index + 1}`);
        }
        return JSON.parse(written);
      };
      const recorded: Array<unknown> = [];
      for (const given of calls) {
        const sent = JSON.parse(
          JSON.stringify(given.arguments).replace(
            /home-widget:\$(\d+)/g,
            (_, index) => ids[Number(index) - 1] ?? "home-widget:missing",
          ),
        );
        const body = yield* request(given.caller, "tools/call", {
          name: given.tool,
          arguments: sent,
        });
        const created = body.result?.structuredContent?.widget?.id;
        if (typeof created === "string" && !ids.includes(created)) ids.push(created);
        recorded.push({
          ...given,
          ...named(body.error === undefined ? { result: body.result } : { error: body.error }),
        });
        // Widgets are listed by when they changed.
        yield* Effect.sleep("5 millis");
      }
      const encode = Schema.encodeSync(Schema.toCodecJson(OrchestrationV2DomainEvent));
      const flags: Array<readonly [string | null, boolean, boolean, string | null]> = [];
      for (const list of [
        null,
        "",
        "home_widgets",
        " home_widgets = on ",
        "home_widgets=true",
        "home_widgets=1",
        "home_widgets=y",
        "home_widgets=false",
        "home_widgets=",
        "home_widgets=maybe",
        "home_widgets=ON",
        "home_widgets=false,home_widgets",
        "home_widgets,home_widgets=no",
        "secret_providers,home_widgets",
        "secret_providers=maybe,home_widgets",
        "github_app_client_id=Iv23abc,home_widgets",
        "homeWidgets",
        "other=maybe,home_widgets",
        "github_app_client_id=Iv23abc",
        "github_app_client_id",
        "github_app_client_id=",
        "github_app_client_id=a,github_app_client_id= b ",
        "home_widgets=maybe,github_app_client_id=Iv23abc",
        "secret_providers,github_app_client_id=x=y",
      ]) {
        const values = yield* FeatureFlags.resolve(list ?? undefined);
        flags.push([
          list,
          values.homeWidgets,
          values.secretProviders,
          Option.getOrNull(values.githubAppClientId),
        ]);
      }
      writeJson("wire/widget-tools.json", {
        ...header(),
        flags,
        environmentId,
        neighbours: tools.map(({ name }) => name),
        providers: [],
        projects: [],
        seed: seed.map((one) => encode(one)),
        calls: recorded,
      });
    }).pipe(Effect.scoped, Effect.provide(NodeHttpServer.layerTest)),
  120_000,
);
