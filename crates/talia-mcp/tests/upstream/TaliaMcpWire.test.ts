// talia: records what upstream's MCP endpoint says on the wire. Not upstream code.
//
// The whole MCP layer (`McpHttpServer.layer`: every toolkit, tool_search, tool_call, the
// milestone events and the auth middleware) is served over real HTTP on a test port. The
// services behind the tool handlers are mocks, as in upstream's AgentContextBudget.test.ts:
// listing tools never calls them, and the few calls made here use tools that need none.
// Callers are admitted by a mock session registry, one bearer token per kind of caller.
//
// Writes, under TALIA_DUMP_DIR:
//   tools.json      every registered tool as it is listed, with who may list it
//   listings.json   the tool names each kind of caller is listed, in order
//   wire/*.json     request/response exchanges, one file per subject
import { NodeHttpServer } from "@effect/platform-node";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { expect, it } from "@effect/vitest";
import { EnvironmentId, ProjectId, ProviderInstanceId, RunId, ThreadId } from "@t3tools/contracts";
import * as Option from "effect/Option";
import * as TestClock from "effect/testing/TestClock";
import * as McpProviderSessions from "@t3tools/provider-core/server/McpProviderSessions";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { McpSchema, McpServer } from "effect/ai";
import { HttpBody, HttpClient, HttpRouter, HttpServer } from "effect/http";

import { AssetSigner } from "../assets/AssetSigner.ts";
import { ServerSecretStore } from "../auth/ServerSecretStore.ts";
import { ServerConfig } from "../config.ts";
import { DeviceService } from "../device/DeviceService.ts";
import { ServerEnvironment } from "../environment/ServerEnvironment.ts";
import { EnvironmentThemeService } from "../environmentTheme.ts";
import { HistoryReads } from "../diagnostics/HistoryReads.ts";
import { HomeWidgetService } from "../homeWidgets.ts";
import { FeedbackStore } from "../feedback/FeedbackStore.ts";
import { GitManager } from "../git/GitManager.ts";
import { GitWorkflowService } from "../git/GitWorkflowService.ts";
import { IssueService } from "../issue/IssueService.ts";
import { McpSignIn } from "../mcpApps/McpSignIn.ts";
import * as MilestoneHub from "../milestones/MilestoneHub.ts";
import { OrchestratorV2 } from "../orchestration-v2/Orchestrator.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import { ProviderAdapterRegistryV2 } from "../orchestration-v2/ProviderAdapterRegistry.ts";
import { PullRequestSyncReactor } from "../orchestration-v2/PullRequestSyncReactor.ts";
import { ThreadImportService } from "../orchestration-v2/ThreadImportService.ts";
import { ThreadIssueService } from "../orchestration-v2/ThreadIssueService.ts";
import { ThreadLaunchService } from "../orchestration-v2/ThreadLaunchService.ts";
import {
  ThreadManagementBackgroundWaitError,
  ThreadManagementService,
} from "../orchestration-v2/ThreadManagementService.ts";
import { ThreadSearch } from "../orchestration-v2/ThreadSearch.ts";
import * as ThreadViewers from "../orchestration-v2/ThreadViewers.ts";
import { HandoffImport } from "../peer/handoff/HandoffImport.ts";
import { ThreadHandoff } from "../peer/handoff/ThreadHandoff.ts";
import { PeerForwarding } from "../peer/PeerForwarding.ts";
import { PeerLinkRequests } from "../peer/PeerLinkRequests.ts";
import { PeerLinks } from "../peer/PeerLinks.ts";
import { RemoteDelegation } from "../peer/RemoteDelegation.ts";
import { PreviewManager } from "../preview/Manager.ts";
import { PreviewBrowser } from "../preview/PreviewBrowser.ts";
import { ManagedProjectFolders } from "../project/ManagedProjectFolders.ts";
import { ProjectCloneTracker } from "../project/ProjectCloneTracker.ts";
import { ProjectService } from "../project/ProjectService.ts";
import { ProjectSetupScriptRunner } from "../project/ProjectSetupScriptRunner.ts";
import { DocumentText } from "../provider/DocumentText.ts";
import { ProviderRegistry } from "../provider/ProviderRegistry.ts";
import { PullRequestReviewGuideService } from "../pullRequest/PullRequestReviewGuideService.ts";
import { PullRequestService } from "../pullRequest/PullRequestService.ts";
import { HostResources } from "../resourceTelemetry/HostResources.ts";
import { ScheduledTaskService } from "../scheduledTasks/ScheduledTaskService.ts";
import { SecretRequests } from "../secrets/SecretRequests.ts";
import * as ServerSettings from "../serverSettings.ts";
import { SourceControlRepositoryService } from "../sourceControl/SourceControlRepositoryService.ts";
import { AnalyticsService } from "../telemetry/AnalyticsService.ts";
import { GitVcsDriver } from "../vcs/GitVcsDriver.ts";
import { VcsStatusBroadcaster } from "../vcs/VcsStatusBroadcaster.ts";
import { Workflows } from "../workflows/Workflows.ts";
import { TaskFolders } from "../workspace/TaskFolders.ts";
import { WorkspaceFolders } from "../workspace/WorkspaceFolders.ts";
import * as McpHttpServer from "./McpHttpServer.ts";
import * as McpInvocationContext from "./McpInvocationContext.ts";
import * as McpSessionRegistry from "./McpSessionRegistry.ts";
import * as McpToolAccessTestkit from "./McpToolAccess.testkit.ts";
import { PreviewAutomationBroker } from "./PreviewAutomationBroker.ts";
import * as ToolFailures from "./ToolFailures.ts";
import { header, parseBody, writeJson, writeText } from "./TaliaMcpDump.ts";

const environmentId = EnvironmentId.make("environment-talia-mcp");
const claude = ProviderInstanceId.make("claudeAgent");
const codex = ProviderInstanceId.make("codex");
const forgeProject = ProjectId.make("project:talia-mcp");
const noForgeProject = ProjectId.make("project:talia-mcp-no-forge");

type Capability = McpInvocationContext.McpCapability;
const issuedToEveryThread: ReadonlyArray<Capability> = [
  "orchestration",
  "worktree",
  "pull-requests",
  "issues",
];

const threadScope = (
  name: string,
  providerInstanceId: ProviderInstanceId,
  capabilities: ReadonlyArray<Capability>,
  subagent = false,
): McpInvocationContext.McpInvocationScope => ({
  environmentId,
  requestNamespace: `provider-session-${name}`,
  thread: {
    threadId: ThreadId.make(`thread-${name}`),
    providerSessionId: `provider-session-${name}`,
    providerInstanceId,
    ...(subagent ? { subagent: true } : {}),
  },
  client: undefined,
  capabilities: new Set(capabilities),
  issuedAt: 1,
});

/** One kind of caller: the bearer token it presents and the scope the server gives it. */
const callers = {
  // What ProviderSessionManager.prepareMcpSession issues to a Claude thread with no browser or device.
  "thread-claude": threadScope("claude", claude, [...issuedToEveryThread, "background-wait"]),
  "thread-claude-browser-device": threadScope("claude-browser-device", claude, [
    ...issuedToEveryThread,
    "preview",
    "device",
    "background-wait",
  ]),
  // Codex has no background wait.
  "thread-codex": threadScope("codex", codex, issuedToEveryThread),
  "thread-claude-subagent": threadScope(
    "claude-subagent",
    claude,
    [...issuedToEveryThread, "background-wait"],
    true,
  ),
  // Its project has no forge, so the pull request and issue tools are not listed.
  "thread-claude-no-forge": threadScope("claude-no-forge", claude, [
    ...issuedToEveryThread,
    "background-wait",
  ]),
  // What EnvironmentAuth gives an outside MCP client that signed in with OAuth.
  "outside-client": {
    environmentId,
    requestNamespace: "client:session-talia",
    thread: undefined,
    client: { sessionId: "session-talia", label: "Outside client", access: "auto" },
    capabilities: new Set<Capability>(["orchestration", "worktree", "pull-requests"]),
    issuedAt: 1,
  } satisfies McpInvocationContext.McpInvocationScope,
} as const;
type CallerName = keyof typeof callers;

// A registry token has no dot; a signed-in client's token is `<payload>.<signature>`.
const tokenOf = (caller: CallerName) =>
  caller === "outside-client" ? "outsideClient.signature" : `token${caller.replace(/-/g, "")}`;

const liveShell = (threadId: ThreadId) => {
  const scope = Object.values(callers).find((candidate) => candidate.thread?.threadId === threadId);
  const providerInstanceId = scope?.thread?.providerInstanceId ?? claude;
  return {
    ...McpToolAccessTestkit.liveThreadShell(threadId, { activeRunId: RunId.make("run:talia-mcp") }),
    projectId: threadId === "thread-claude-no-forge" ? noForgeProject : forgeProject,
    providerInstanceId,
    modelSelection: { instanceId: providerInstanceId, model: "model-talia" },
  };
};

// Registration only stores tool definitions, so most handler services are never called.
const toolHandlerServices = Layer.mergeAll(
  Layer.mock(AnalyticsService)({ record: () => Effect.void }),
  Layer.mock(AssetSigner)({}),
  Layer.mock(DeviceService)({}),
  Layer.mock(DocumentText)({}),
  Layer.mock(EnvironmentThemeService)({}),
  Layer.mock(GitVcsDriver)({}),
  Layer.mock(GitWorkflowService)({}),
  Layer.mock(HostResources)({}),
  Layer.mock(McpSignIn)({}),
  MilestoneHub.layer,
  Layer.mock(TaskFolders)({}),
  Layer.mock(WorkspaceFolders)({}),
  Layer.mock(IssueService)({}),
  Layer.mock(ManagedProjectFolders)({ namedProjectsRoot: "" }),
  // The real one: it only keeps things in memory.
  McpProviderSessions.layer,
  ThreadViewers.layer,
  Layer.mock(OrchestratorV2)({}),
  Layer.mock(PeerForwarding)({}),
  Layer.mock(PeerLinkRequests)({}),
  Layer.mock(PeerLinks)({}),
  Layer.mock(PreviewAutomationBroker)({}),
  Layer.mock(PreviewBrowser)({}),
  Layer.mock(PreviewManager)({}),
  Layer.mock(Workflows)({}),
  Layer.mock(ProjectCloneTracker)({}),
  Layer.mock(ProjectService)({}),
  Layer.mock(ProjectSetupScriptRunner)({}),
  Layer.mock(ProviderAdapterRegistryV2)({}),
  Layer.mock(ProviderRegistry)({ getProviders: Effect.succeed([]) }),
  Layer.mock(PullRequestReviewGuideService)({}),
  Layer.mock(PullRequestService)({
    servesProject: (projectId) => Effect.succeed(projectId !== noForgeProject),
  }),
  Layer.mock(ProjectionStore.ProjectionStoreV2)({
    getThreadShell: (threadId) => Effect.succeed(liveShell(threadId)),
  }),
  Layer.mock(GitManager)({}),
  Layer.mock(RemoteDelegation)({}),
  Layer.mock(ScheduledTaskService)({}),
  Layer.mock(SecretRequests)({}),
  Layer.mock(FeedbackStore)({}),
  NodeSqliteClient.layer({ filename: ":memory:" }),
  ServerConfig.layerTest(process.cwd(), { prefix: "t3-talia-mcp-wire-" }),
  Layer.mock(ServerEnvironment)({}),
  Layer.mock(ServerSecretStore)({}),
  ServerSettings.layerTest(),
  Layer.mock(SourceControlRepositoryService)({}),
  Layer.mock(ThreadIssueService)({}),
  Layer.mock(ThreadLaunchService)({}),
  Layer.mock(ThreadImportService)({}),
  Layer.mock(HandoffImport)({}),
  Layer.mock(HistoryReads)({}),
  Layer.mock(HomeWidgetService)({}),
  Layer.mock(PullRequestSyncReactor)({}),
  Layer.mock(ThreadHandoff)({}),
  Layer.mock(ThreadManagementService)({
    getThreadShell: (threadId) => Effect.succeed(liveShell(threadId)),
    // Stands in for the provider adapter: ids that start with "known-" are running in the
    // background, the rest are not. The rest is ThreadManagementService.awaitBackgroundTasks.
    awaitBackgroundTasks: ({ threadId, taskIds, awaited }) => {
      const matched = taskIds.filter((taskId) => taskId.startsWith("known-"));
      return awaited && matched.length === 0
        ? Effect.fail(new ThreadManagementBackgroundWaitError({ threadId, reason: "unmatched" }))
        : Effect.succeed({
            matched,
            unmatched: taskIds.filter((taskId) => !matched.includes(taskId)),
          });
    },
  }),
  Layer.mock(ThreadSearch)({}),
  Layer.mock(VcsStatusBroadcaster)({}),
).pipe(Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)));

const layerRegistry = Layer.mock(McpSessionRegistry.McpSessionRegistry)({
  resolve: (presented) =>
    Effect.succeed(
      (Object.keys(callers) as Array<CallerName>)
        .filter((name) => name !== "outside-client")
        .map((name) =>
          tokenOf(name) === presented
            ? (callers[name] as McpInvocationContext.McpThreadInvocationScope)
            : undefined,
        )
        .find((scope) => scope !== undefined),
    ),
});

const layerOutsideClients = Layer.succeed(McpHttpServer.McpClientAuthenticator, {
  authenticate: (request) =>
    Effect.succeed(
      request.headers.authorization === `Bearer ${tokenOf("outside-client")}`
        ? callers["outside-client"]
        : undefined,
    ),
});

// --- catalogue -----------------------------------------------------------------------------

const enabledWhenNames = new Map<unknown, string>(
  (
    [
      "hiddenFromSubagents",
      "hiddenFromOutsideClients",
      "hiddenWithoutBackgroundWait",
      "hiddenFromThreads",
      "linkedCallersOnly",
      "hiddenWhileLinksOff",
      "hiddenWhileThreadGroupsOff",
      "hiddenWhileFeedbackOff",
      "hiddenUnlessWorkflowEvents",
      "hiddenWithoutForge",
    ] as const
  ).map((name) => [McpInvocationContext[name], name]),
);

const layerInProcess = Layer.mergeAll(McpHttpServer.layerTools, McpHttpServer.layerToolSearch).pipe(
  Layer.provide(ToolFailures.layer),
  Layer.provideMerge(McpHttpServer.layerInProcessMcpServer),
  Layer.provide(toolHandlerServices),
);

/** Every registered tool as the server holds it, with the callers it is listed to. */
const registeredTools = Effect.gen(function* () {
  const mcp = yield* McpServer.McpServer;
  return mcp.tools.map(({ tool, annotations }) => {
    const enabledWhen = Context.getOrUndefined(annotations, McpSchema.EnabledWhen);
    return {
      // The name of the McpInvocationContext predicate that decides who is listed the tool:
      // "everyone" when the tool has none, "other" for a predicate not exported there.
      listedTo:
        enabledWhen === undefined ? "everyone" : (enabledWhenNames.get(enabledWhen) ?? "other"),
      // The MCP `Tool`: name, title, description, inputSchema, outputSchema, annotations, _meta.
      tool: JSON.parse(JSON.stringify(tool)) as Record<string, unknown> & { name: string },
    };
  });
}).pipe(Effect.provide(layerInProcess));

// --- wire ----------------------------------------------------------------------------------

type Exchange = {
  readonly label: string;
  readonly request: {
    readonly method: string;
    readonly path: string;
    readonly headers: Record<string, string>;
    readonly body: unknown;
    readonly contentType?: string;
  };
  readonly response: {
    readonly status: number;
    readonly headers: Record<string, string>;
    readonly bodyKind: string;
    readonly body: unknown;
  };
};

// Hop-by-hop and per-run headers say nothing about the MCP server.
const DROPPED_RESPONSE_HEADERS = new Set([
  "date",
  "connection",
  "keep-alive",
  "content-length",
  "transfer-encoding",
]);

const SESSION = "<mcp-session-id>";
const scrub = (text: string, sessionIds: ReadonlyArray<string>) => {
  let result = text.replace(/(127\.0\.0\.1|localhost|0\.0\.0\.0):\d+/g, "$1:<port>");
  for (const sessionId of sessionIds) result = result.split(sessionId).join(SESSION);
  return result;
};

const clientInfo = { name: "talia-recorder", version: "1.0.0" };

/**
 * A `tools/list` result holds every listed tool in full, about 200 kB. The recorded exchange
 * keeps each tool's name only; the definitions are collected in `seen` per protocol version,
 * checked to be the same for every caller, and compared with the registry in catalogue.json.
 */
const cutToolList = (body: any, protocol: string, seen: Map<string, Map<string, unknown>>) => {
  const tools = body?.result?.tools;
  if (!Array.isArray(tools) || tools.some((tool) => typeof tool?.name !== "string")) return body;
  // A tool_search result also has `tools`; a listing has it directly under `result`, in full.
  if (tools.some((tool) => tool.inputSchema === undefined)) return body;
  const forProtocol = seen.get(protocol) ?? new Map<string, unknown>();
  seen.set(protocol, forProtocol);
  for (const tool of tools) {
    const earlier = forProtocol.get(tool.name);
    if (earlier === undefined) forProtocol.set(tool.name, tool);
    else expect(tool, `tool ${tool.name} is listed the same to every caller`).toEqual(earlier);
  }
  return { ...body, result: { ...body.result, tools: tools.map((tool) => tool.name) } };
};

const makeRecorder = Effect.gen(function* () {
  const http = yield* HttpClient.HttpClient;
  const sessionIds: Array<string> = [];
  const exchanges: Array<Exchange> = [];
  const listedTools = new Map<string, Map<string, unknown>>();
  const send = Effect.fn("talia.send")(function* (input: {
    readonly label: string;
    readonly method?: "POST" | "GET" | "DELETE";
    readonly token?: string | undefined;
    readonly headers?: Record<string, string>;
    readonly body?: unknown;
    readonly rawBody?: string;
    readonly contentType?: string;
  }) {
    const method = input.method ?? "POST";
    const headers: Record<string, string> = {
      ...(method === "POST" ? { accept: "application/json, text/event-stream" } : {}),
      ...(input.token === undefined ? {} : { authorization: `Bearer ${input.token}` }),
      ...input.headers,
    };
    const text =
      input.rawBody ?? (input.body === undefined ? undefined : JSON.stringify(input.body));
    const response = yield* method === "POST"
      ? http.post("/mcp", {
          headers,
          ...(text === undefined ? {} : { body: HttpBody.text(text, input.contentType ?? "application/json") }),
        })
      : method === "GET"
        ? http.get("/mcp", { headers })
        : http.del("/mcp", { headers });
    const responseText = yield* response.text;
    const sessionId = response.headers["mcp-session-id"];
    if (sessionId !== undefined && !sessionIds.includes(sessionId)) sessionIds.push(sessionId);
    const parsed = parseBody(response.headers["content-type"], scrub(responseText, sessionIds));
    const full = parsed.value as any;
    const body = cutToolList(full, headers["mcp-protocol-version"] ?? "none", listedTools);
    exchanges.push({
      label: input.label,
      request: {
        method,
        path: "/mcp",
        headers: Object.fromEntries(
          Object.entries(headers).map(([name, value]) => [name, scrub(value, sessionIds)]),
        ),
        body: input.rawBody ?? input.body ?? null,
        ...(input.contentType === undefined ? {} : { contentType: input.contentType }),
      },
      response: {
        status: response.status,
        headers: Object.fromEntries(
          Object.entries(response.headers)
            .filter(([name]) => !DROPPED_RESPONSE_HEADERS.has(name))
            .map(([name, value]) => [name, scrub(String(value), sessionIds)])
            .toSorted(([left], [right]) => left!.localeCompare(right!)),
        ),
        bodyKind: parsed.kind,
        body,
      },
    });
    return { status: response.status, sessionId, body: full };
  });
  const take = () => exchanges.splice(0, exchanges.length);
  return { send, take, listedTools };
});

let nextId = 1;
const rpc = (method: string, params?: unknown) => ({
  jsonrpc: "2.0",
  id: nextId++,
  method,
  ...(params === undefined ? {} : { params }),
});

const statelessMeta = {
  "io.modelcontextprotocol/protocolVersion": "2026-07-28",
  "io.modelcontextprotocol/clientCapabilities": {},
  "io.modelcontextprotocol/clientInfo": clientInfo,
};

const layerServer = McpHttpServer.layer.pipe(
  Layer.provide(layerRegistry),
  Layer.provide(layerOutsideClients),
  Layer.provide(toolHandlerServices),
);

// --- arguments -----------------------------------------------------------------------------

type JsonSchema = Record<string, any>;

/** The simplest value an advertised schema seems to allow. */
const sampleOf = (schema: JsonSchema): unknown => {
  const options = schema.anyOf ?? schema.oneOf;
  if (options !== undefined) return sampleOf(options[0]);
  if (schema.enum !== undefined) return schema.enum[0];
  switch (schema.type) {
    case "string":
      return "x".repeat(Math.max(1, schema.minLength ?? 1));
    case "integer":
    case "number":
      return schema.minimum ?? (schema.exclusiveMinimum ?? 0) + 1;
    case "boolean":
      return true;
    case "null":
      return null;
    case "array":
      return Array.from({ length: Math.max(1, schema.minItems ?? 1) }, () =>
        sampleOf(schema.items ?? {}),
      );
    case "object":
      return requiredOf(schema);
    default:
      return "x";
  }
};

const requiredOf = (schema: JsonSchema): Record<string, unknown> =>
  Object.fromEntries(
    ((schema.required ?? []) as ReadonlyArray<string>).map((name) => [
      name,
      sampleOf(schema.properties[name]),
    ]),
  );

/** Values that an advertised schema refuses, or that its decoder may refuse in silence. */
const wrongFor = (schema: JsonSchema, depth: number): ReadonlyArray<unknown> => {
  const options = schema.anyOf ?? schema.oneOf;
  if (options !== undefined) {
    return [
      {},
      7,
      true,
      ...(options as ReadonlyArray<JsonSchema>).flatMap((option) => wrongFor(option, depth)),
    ];
  }
  if (schema.enum !== undefined) return [null, 7, "nobody"];
  const number = [
    null,
    "x",
    1.5,
    -1,
    0,
    ...(schema.minimum === undefined ? [] : [schema.minimum - 1]),
    ...(schema.maximum === undefined ? [] : [schema.maximum + 1]),
  ];
  switch (schema.type) {
    case "string":
      return [
        null,
        7,
        "",
        " x ",
        ...(schema.maxLength === undefined || schema.maxLength > 5000
          ? []
          : ["x".repeat(schema.maxLength + 1)]),
      ];
    case "integer":
    case "number":
      return number;
    case "boolean":
      return [null, "x"];
    case "array": {
      const items = schema.items ?? {};
      return [
        null,
        "x",
        [],
        ...(schema.maxItems === undefined || schema.maxItems > 100
          ? []
          : [Array.from({ length: schema.maxItems + 1 }, () => sampleOf(items))]),
        ...wrongFor(items, depth).map((item) => [sampleOf(items), item]),
      ];
    }
    case "object": {
      const base = requiredOf(schema);
      return [
        null,
        "x",
        {},
        { ...base, nobody: 1 },
        ...(depth === 0
          ? []
          : Object.entries((schema.properties ?? {}) as Record<string, JsonSchema>).flatMap(
              ([name, property]) =>
                wrongFor(property, depth - 1).map((value) => ({ ...base, [name]: value })),
            )),
      ];
    }
    default:
      return [];
  }
};

it.effect("talia: the MCP wire", () =>
  Effect.scoped(
    Effect.gen(function* () {
      yield* HttpRouter.serve(layerServer, {
        disableListenLog: true,
        // TALIA_MCP_LOG=1 shows the server's own log, for a call that fails unexpectedly.
        disableLogger: process.env.TALIA_MCP_LOG !== "1",
      }).pipe(Layer.build);
      const { send, take, listedTools } = yield* makeRecorder;

      /** Opens a 2025-06-18 session and returns the headers its later requests carry. */
      const open = Effect.fn("talia.open")(function* (
        caller: CallerName,
        extraHeaders: Record<string, string> = {},
        label = "initialize",
      ) {
        const initialized = yield* send({
          label,
          token: tokenOf(caller),
          headers: extraHeaders,
          body: rpc("initialize", {
            protocolVersion: "2025-06-18",
            capabilities: {},
            clientInfo,
          }),
        });
        expect(initialized.status).toBe(200);
        const headers = {
          ...extraHeaders,
          "mcp-protocol-version": "2025-06-18",
          ...(initialized.sessionId === undefined
            ? {}
            : { "mcp-session-id": initialized.sessionId }),
        };
        yield* send({
          label: "notifications/initialized",
          token: tokenOf(caller),
          headers,
          body: { jsonrpc: "2.0", method: "notifications/initialized" },
        });
        return headers;
      });

      // 1. One session from start to end, as a Claude thread's provider process holds it.
      const claudeToken = tokenOf("thread-claude");
      const session = yield* open("thread-claude");
      yield* send({ label: "ping", token: claudeToken, headers: session, body: rpc("ping") });
      const listed = yield* send({
        label: "tools/list",
        token: claudeToken,
        headers: session,
        body: rpc("tools/list"),
      });
      expect(listed.body.result.tools.length).toBeGreaterThan(20);
      yield* send({
        label: "resources/list",
        token: claudeToken,
        headers: session,
        body: rpc("resources/list"),
      });
      yield* send({
        label: "prompts/list",
        token: claudeToken,
        headers: session,
        body: rpc("prompts/list"),
      });
      yield* send({
        label: "tools/call send_to_user",
        token: claudeToken,
        headers: session,
        body: rpc("tools/call", { name: "send_to_user", arguments: { message: "Hello." } }),
      });
      yield* send({
        label: "DELETE ends the session",
        method: "DELETE",
        token: claudeToken,
        headers: session,
      });
      yield* send({
        label: "tools/list on the ended session",
        token: claudeToken,
        headers: session,
        body: rpc("tools/list"),
      });
      writeJson("wire/session-2025-06-18.json", { ...header(), exchanges: take() });

      // 2. What goes wrong, and how it is said.
      const errors = yield* open("thread-claude");
      take();
      yield* send({
        label: "tools/call of a tool that does not exist",
        token: claudeToken,
        headers: errors,
        body: rpc("tools/call", { name: "no_such_tool", arguments: {} }),
      });
      yield* send({
        label: "tools/call with an argument the tool does not advertise",
        token: claudeToken,
        headers: errors,
        body: rpc("tools/call", {
          name: "send_to_user",
          arguments: { message: "Hello.", colour: "red" },
        }),
      });
      yield* send({
        label: "tools/call without a required argument",
        token: claudeToken,
        headers: errors,
        body: rpc("tools/call", { name: "send_to_user", arguments: {} }),
      });
      yield* send({
        label: "tools/call with an argument of the wrong type",
        token: claudeToken,
        headers: errors,
        body: rpc("tools/call", { name: "send_to_user", arguments: { message: 7 } }),
      });
      yield* send({
        label: "tools/call with an optional argument set to null",
        token: claudeToken,
        headers: errors,
        body: rpc("tools/call", {
          name: "t3_background_wait",
          arguments: { taskIds: ["known-1"], waiting: null },
        }),
      });
      yield* send({
        label: "a method that does not exist",
        token: claudeToken,
        headers: errors,
        body: rpc("no/such_method"),
      });
      yield* send({
        label: "a body that is not JSON",
        token: claudeToken,
        headers: errors,
        rawBody: "{not json",
      });
      yield* send({
        label: "a batch",
        token: claudeToken,
        headers: errors,
        body: [rpc("ping"), rpc("ping")],
      });
      yield* send({
        label: "tools/list without a session id",
        token: claudeToken,
        headers: { "mcp-protocol-version": "2025-06-18" },
        body: rpc("tools/list"),
      });
      yield* send({
        label: "tools/list with a session id the server never issued",
        token: claudeToken,
        headers: {
          "mcp-protocol-version": "2025-06-18",
          "mcp-session-id": "00000000-0000-4000-8000-000000000000",
        },
        body: rpc("tools/list"),
      });
      yield* send({
        label: "tools/list without the protocol version header",
        token: claudeToken,
        headers: { "mcp-session-id": errors["mcp-session-id"] ?? "" },
        body: rpc("tools/list"),
      });
      yield* send({ label: "GET", method: "GET", token: claudeToken, headers: errors });
      yield* send({
        label: "initialize offering a version the server does not know",
        token: claudeToken,
        body: rpc("initialize", {
          protocolVersion: "2099-01-01",
          capabilities: {},
          clientInfo,
        }),
      });
      writeJson("wire/errors-2025-06-18.json", { ...header(), exchanges: take() });

      // 3. Sign-in.
      yield* send({ label: "no Authorization header", body: rpc("ping") });
      yield* send({
        label: "an unknown token shaped like a provider session's",
        token: "unknownProviderToken",
        body: rpc("ping"),
      });
      yield* send({
        label: "an unknown token shaped like a signed-in client's",
        token: "unknown.signature",
        body: rpc("ping"),
      });
      yield* send({
        label: "a scheme other than Bearer",
        headers: { authorization: "Basic dGFsaWE6dGFsaWE=" },
        body: rpc("ping"),
      });
      yield* send({
        label: "an Origin header, with a good token",
        token: claudeToken,
        headers: { origin: "https://example.com" },
        body: rpc("ping"),
      });
      yield* send({
        label: "an outside client with a malformed T3-Mode-Limit",
        token: tokenOf("outside-client"),
        headers: { "t3-mode-limit": "everything" },
        body: rpc("ping"),
      });
      writeJson("wire/sign-in.json", { ...header(), exchanges: take() });

      // 4. The stateless protocol.
      const stateless = (method: string, params: Record<string, unknown> = {}) => ({
        token: claudeToken,
        headers: { "mcp-method": method, "mcp-protocol-version": "2026-07-28" },
        body: rpc(method, { ...params, _meta: statelessMeta }),
      });
      yield* send({ label: "server/discover", ...stateless("server/discover") });
      const statelessList = yield* send({ label: "tools/list", ...stateless("tools/list") });
      yield* send({
        label: "tools/call send_to_user",
        ...stateless("tools/call", { name: "send_to_user", arguments: { message: "Hello." } }),
        headers: {
          "mcp-method": "tools/call",
          "mcp-name": "send_to_user",
          "mcp-protocol-version": "2026-07-28",
        },
      });
      yield* send({
        label: "a notification the protocol does not define",
        token: claudeToken,
        headers: {
          "mcp-method": "notifications/roots/list_changed",
          "mcp-protocol-version": "2026-07-28",
        },
        body: { jsonrpc: "2.0", method: "notifications/roots/list_changed", params: {} },
      });
      yield* send({
        label: "a method that does not exist",
        ...stateless("no/such_method"),
      });
      yield* send({
        label: "the mcp-method header naming another method than the body",
        token: claudeToken,
        headers: { "mcp-method": "tools/call", "mcp-protocol-version": "2026-07-28" },
        body: rpc("tools/list", { _meta: statelessMeta }),
      });
      writeJson("wire/stateless-2026-07-28.json", { ...header(), exchanges: take() });

      // 5. A tool's own answer and its own failure, and tools a caller is not listed.
      const waits = yield* open("thread-claude");
      const codexSession = yield* open("thread-codex");
      const outside = yield* open("outside-client");
      // The three initialize exchanges are not part of this file.
      take();
      yield* send({
        label: "t3_background_wait: one id is running, one is not",
        token: claudeToken,
        headers: waits,
        body: rpc("tools/call", {
          name: "t3_background_wait",
          arguments: { taskIds: ["known-1", "gone-2"] },
        }),
      });
      yield* send({
        label: "t3_background_wait fails: no id is running",
        token: claudeToken,
        headers: waits,
        body: rpc("tools/call", {
          name: "t3_background_wait",
          arguments: { taskIds: ["gone-1"] },
        }),
      });
      yield* send({
        label: "t3_background_wait from a thread without the background-wait capability",
        token: tokenOf("thread-codex"),
        headers: codexSession,
        body: rpc("tools/call", {
          name: "t3_background_wait",
          arguments: { taskIds: ["known-1"] },
        }),
      });
      yield* send({
        label: "task_status from outside a thread",
        token: tokenOf("outside-client"),
        headers: outside,
        body: rpc("tools/call", { name: "task_status", arguments: { taskId: "node:none" } }),
      });
      yield* send({
        label: "send_to_user from outside a thread",
        token: tokenOf("outside-client"),
        headers: outside,
        body: rpc("tools/call", { name: "send_to_user", arguments: { message: "Hello." } }),
      });
      writeJson("wire/tool-failures.json", { ...header(), exchanges: take() });

      // 6. Who is listed what.
      const namesFor = Effect.fn("talia.namesFor")(function* (
        caller: CallerName,
        extraHeaders: Record<string, string> = {},
      ) {
        const headers = yield* open(caller, extraHeaders);
        const response = yield* send({
          label: "tools/list",
          token: tokenOf(caller),
          headers,
          body: rpc("tools/list"),
        });
        return (response.body.result.tools as ReadonlyArray<{ name: string }>).map(
          ({ name }) => name,
        );
      });
      const listings: Record<string, ReadonlyArray<string>> = {};
      for (const caller of Object.keys(callers) as Array<CallerName>) {
        listings[caller] = yield* namesFor(caller);
      }
      listings["thread-codex + t3-tool-exposure: deferred"] = yield* namesFor("thread-codex", {
        "t3-tool-exposure": "deferred",
      });
      listings["thread-codex + t3-tool-exposure: deferred-proxy"] = yield* namesFor(
        "thread-codex",
        { "t3-tool-exposure": "deferred-proxy" },
      );
      listings["thread-codex + t3-direct-tools: 1"] = yield* namesFor("thread-codex", {
        "t3-direct-tools": "1",
      });
      listings["thread-claude on 2026-07-28"] = (
        statelessList.body.result.tools as ReadonlyArray<{ name: string }>
      ).map(({ name }) => name);
      take();
      writeJson("listings.json", {
        ...header(),
        callers: Object.fromEntries(
          Object.entries(callers).map(([name, scope]) => [
            name,
            {
              thread:
                scope.thread === undefined
                  ? null
                  : {
                      providerInstanceId: scope.thread.providerInstanceId,
                      subagent: scope.thread.subagent === true,
                    },
              client: scope.client ?? null,
              capabilities: [...scope.capabilities],
            },
          ]),
        ),
        listings,
      });
      // 7. Deferred listings: tool_search loads tools into the session's list; tool_call proxies.
      const deferred = yield* open("thread-codex", { "t3-tool-exposure": "deferred" });
      const codexToken = tokenOf("thread-codex");
      take();
      yield* send({
        label: "tools/list before a search",
        token: codexToken,
        headers: deferred,
        body: rpc("tools/list"),
      });
      yield* send({
        label: "tool_search",
        token: codexToken,
        headers: deferred,
        body: rpc("tools/call", { name: "tool_search", arguments: { query: "schedule_task" } }),
      });
      yield* send({
        label: "tools/list after the search",
        token: codexToken,
        headers: deferred,
        body: rpc("tools/list"),
      });
      const proxy = yield* open("thread-codex", { "t3-tool-exposure": "deferred-proxy" });
      yield* send({
        label: "tools/list for a proxy client",
        token: codexToken,
        headers: proxy,
        body: rpc("tools/list"),
      });
      yield* send({
        label: "tool_search for a proxy client",
        token: codexToken,
        headers: proxy,
        body: rpc("tools/call", { name: "tool_search", arguments: { query: "send_to_user" } }),
      });
      yield* send({
        label: "tool_call",
        token: codexToken,
        headers: proxy,
        body: rpc("tools/call", {
          name: "tool_call",
          arguments: { name: "send_to_user", arguments: { message: "Hello." } },
        }),
      });
      yield* send({
        label: "tool_call with arguments the tool refuses",
        token: codexToken,
        headers: proxy,
        body: rpc("tools/call", {
          name: "tool_call",
          arguments: { name: "send_to_user", arguments: {} },
        }),
      });
      writeJson("wire/deferred-tools.json", {
        ...header(),
        exchanges: take().filter(({ label }) => !label.startsWith("notifications/")),
      });

      // 7b. The corners of the transport and of the protocol methods that no tool is behind.
      const corner = yield* open("thread-claude");
      take();
      const inSession = (label: string, body: unknown, headers: Record<string, string> = corner) =>
        send({ label, token: claudeToken, headers, body });
      const bare = (label: string, body: unknown, headers: Record<string, string> = {}) =>
        send({ label, token: claudeToken, headers, body });
      yield* bare("Accept without event streams", rpc("ping"), { accept: "application/json" });
      yield* bare("Accept that refuses JSON", rpc("ping"), {
        accept: "application/json;q=0, text/event-stream",
      });
      yield* bare("Accept with weights", rpc("ping"), {
        ...corner,
        accept: "application/json;q=0.5, Text/Event-Stream;q=1",
      });
      yield* bare("Accept of anything", rpc("ping"), { accept: "*/*" });
      yield* send({
        label: "a body that is not said to be JSON",
        token: claudeToken,
        headers: corner,
        body: rpc("ping"),
        contentType: "text/plain",
      });
      yield* send({
        label: "JSON with a charset",
        token: claudeToken,
        headers: corner,
        body: rpc("ping"),
        contentType: "application/json; charset=utf-8",
      });
      yield* bare("a ping before initialize", rpc("ping"));
      yield* inSession("an empty batch", []);
      yield* bare("a batch outside a session", [rpc("ping")]);
      yield* inSession("initialize inside a session", rpc("initialize", {
        protocolVersion: "2025-06-18",
        capabilities: {},
        clientInfo,
      }));
      yield* bare("initialize without client information", rpc("initialize", {
        protocolVersion: "2025-06-18",
        capabilities: {},
      }));
      yield* bare("initialize without parameters", rpc("initialize"));
      yield* bare("initialize as a notification", {
        jsonrpc: "2.0",
        method: "initialize",
        params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo },
      });
      yield* bare("initialize offering 2025-11-25", rpc("initialize", {
        protocolVersion: "2025-11-25",
        capabilities: { roots: {}, elicitation: {} },
        clientInfo: { ...clientInfo, title: "Talia" },
      }));
      yield* bare("initialize offering 2026-07-28", rpc("initialize", {
        protocolVersion: "2026-07-28",
        capabilities: {},
        clientInfo,
      }));
      yield* bare(
        "initialize with another protocol version header",
        rpc("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo }),
        { "mcp-protocol-version": "2024-11-05" },
      );
      yield* inSession("a string id", { jsonrpc: "2.0", id: "one", method: "ping" });
      yield* inSession("a null id", { jsonrpc: "2.0", id: null, method: "ping" });
      yield* inSession("an id that is an object", { jsonrpc: "2.0", id: {}, method: "ping" });
      yield* inSession("no jsonrpc member", { id: 1, method: "ping" });
      yield* inSession("no method", { jsonrpc: "2.0", id: 1 });
      yield* inSession("a number as the body", 7);
      yield* inSession("a response nobody waits for", { jsonrpc: "2.0", id: 1, result: {} });
      yield* inSession("notifications/cancelled", {
        jsonrpc: "2.0",
        method: "notifications/cancelled",
        params: { requestId: 12345, reason: "gone" },
      });
      yield* inSession("a notification nobody defines", {
        jsonrpc: "2.0",
        method: "notifications/nobody",
      });
      yield* inSession("a request as a notification", { jsonrpc: "2.0", method: "tools/list" });
      yield* inSession("an unknown protocol version header", rpc("ping"), {
        ...corner,
        "mcp-protocol-version": "2099-01-01",
      });
      yield* inSession("the other protocol's version header", rpc("ping"), {
        ...corner,
        "mcp-protocol-version": "2026-07-28",
      });
      yield* send({
        label: "not JSON, unknown protocol version header",
        token: claudeToken,
        headers: { "mcp-protocol-version": "2099-01-01" },
        rawBody: "{",
      });
      yield* send({
        label: "not JSON, unknown session",
        token: claudeToken,
        headers: { "mcp-session-id": "nobody" },
        rawBody: "{",
      });
      yield* inSession("logging/setLevel", rpc("logging/setLevel", { level: "info" }));
      yield* inSession("logging/setLevel to an unknown level", rpc("logging/setLevel", { level: "loud" }));
      yield* inSession("resources/templates/list", rpc("resources/templates/list"));
      yield* inSession("resources/read", rpc("resources/read", { uri: "file:///x" }));
      yield* inSession("resources/subscribe", rpc("resources/subscribe", { uri: "file:///x" }));
      yield* inSession("prompts/get", rpc("prompts/get", { name: "nobody" }));
      yield* inSession(
        "completion/complete",
        rpc("completion/complete", {
          ref: { type: "ref/prompt", name: "nobody" },
          argument: { name: "a", value: "b" },
        }),
      );
      yield* inSession("tools/list with a cursor", rpc("tools/list", { cursor: "next" }));
      yield* inSession("tools/list with a cursor that is a number", rpc("tools/list", { cursor: 7 }));
      yield* inSession("tools/list with empty parameters", rpc("tools/list", {}));
      yield* inSession("tools/call without a name", rpc("tools/call", { arguments: {} }));
      yield* inSession("tools/call without parameters", rpc("tools/call"));
      yield* inSession(
        "tools/call without arguments",
        rpc("tools/call", { name: "send_to_user" }),
      );
      yield* inSession(
        "tools/call with arguments that are a list",
        rpc("tools/call", { name: "send_to_user", arguments: [] }),
      );
      yield* inSession("server/discover in a session", rpc("server/discover"));
      yield* send({
        label: "DELETE without a session",
        method: "DELETE",
        token: claudeToken,
        headers: { "mcp-protocol-version": "2025-06-18" },
      });
      yield* send({
        label: "DELETE of an unknown session",
        method: "DELETE",
        token: claudeToken,
        headers: { "mcp-session-id": "nobody" },
      });
      yield* send({
        label: "another caller's session",
        token: tokenOf("thread-codex"),
        headers: corner,
        body: rpc("ping"),
      });
      writeJson("wire/corners-2025-06-18.json", { ...header(), exchanges: take() });

      const lone = (label: string, method: string, body: unknown, headers = {}) =>
        send({
          label,
          token: claudeToken,
          headers: { "mcp-method": method, "mcp-protocol-version": "2026-07-28", ...headers },
          body,
        });
      yield* lone("ping", "ping", rpc("ping", { _meta: statelessMeta }));
      yield* lone("no metadata", "tools/list", rpc("tools/list"));
      yield* lone("metadata without capabilities", "tools/list", rpc("tools/list", {
        _meta: { "io.modelcontextprotocol/protocolVersion": "2026-07-28" },
      }));
      yield* lone("metadata of another version", "tools/list", rpc("tools/list", {
        _meta: { ...statelessMeta, "io.modelcontextprotocol/protocolVersion": "2025-06-18" },
      }));
      yield* send({
        label: "metadata without the version header",
        token: claudeToken,
        body: rpc("tools/list", { _meta: statelessMeta }),
      });
      yield* send({
        label: "metadata of an unknown version",
        token: claudeToken,
        headers: { "mcp-method": "tools/list", "mcp-protocol-version": "2099-01-01" },
        body: rpc("tools/list", {
          _meta: { ...statelessMeta, "io.modelcontextprotocol/protocolVersion": "2099-01-01" },
        }),
      });
      yield* lone(
        "metadata without client information",
        "tools/list",
        rpc("tools/list", {
          _meta: {
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {},
          },
        }),
      );
      const call = (args: unknown, name = "send_to_user") =>
        rpc("tools/call", { name, arguments: args, _meta: statelessMeta });
      yield* lone("tools/call without Mcp-Name", "tools/call", call({ message: "Hello." }));
      yield* lone("tools/call with another Mcp-Name", "tools/call", call({ message: "Hello." }), {
        "mcp-name": "t3_thread_read",
      });
      yield* lone("tools/call with an encoded Mcp-Name", "tools/call", call({ message: "Hello." }), {
        "mcp-name": "=?base64?c2VuZF90b191c2Vy?=",
      });
      yield* lone("tools/call of an unknown tool", "tools/call", call({}, "nobody"), {
        "mcp-name": "nobody",
      });
      yield* lone("tools/call with a missing argument", "tools/call", call({}), {
        "mcp-name": "send_to_user",
      });
      yield* lone("resources/list", "resources/list", rpc("resources/list", { _meta: statelessMeta }));
      yield* lone(
        "resources/templates/list",
        "resources/templates/list",
        rpc("resources/templates/list", { _meta: statelessMeta }),
      );
      yield* lone(
        "resources/read",
        "resources/read",
        rpc("resources/read", { uri: "file:///x", _meta: statelessMeta }),
        { "mcp-name": "file:///x" },
      );
      yield* lone("prompts/list", "prompts/list", rpc("prompts/list", { _meta: statelessMeta }));
      yield* lone(
        "prompts/get",
        "prompts/get",
        rpc("prompts/get", { name: "nobody", _meta: statelessMeta }),
        { "mcp-name": "nobody" },
      );
      yield* lone(
        "tools/list with a cursor",
        "tools/list",
        rpc("tools/list", { cursor: "next", _meta: statelessMeta }),
      );
      yield* lone("events/list", "events/list", rpc("events/list", { _meta: statelessMeta }));
      yield* lone(
        "initialize",
        "initialize",
        rpc("initialize", { protocolVersion: "2026-07-28", capabilities: {}, clientInfo }),
      );
      yield* lone("notifications/cancelled", "notifications/cancelled", {
        jsonrpc: "2.0",
        method: "notifications/cancelled",
        params: { requestId: 12345 },
      });
      yield* lone("a batch", "ping", [rpc("ping", { _meta: statelessMeta })]);
      yield* send({
        label: "not JSON",
        token: claudeToken,
        headers: { "mcp-method": "ping", "mcp-protocol-version": "2026-07-28" },
        rawBody: "{",
      });
      writeJson("wire/corners-2026-07-28.json", { ...header(), exchanges: take() });

      // 8. The catalogue: what the registry holds, and that the wire lists it unchanged.
      const registered = yield* registeredTools;
      expect(registered.length).toBeGreaterThan(50);
      // Per protocol version the wire differs from the registry in two ways, which the check
      // below proves to be all: a title comes from the annotations, and 2025-06-18 has no
      // output schema that is not an object.
      const onTheWire = (tool: Record<string, any>, protocol: string) => {
        const title = tool.title ?? tool.annotations?.title;
        const { outputSchema, ...rest } = tool;
        const hasOutput =
          outputSchema !== undefined && (protocol === "2026-07-28" || outputSchema.type === "object");
        return {
          ...rest,
          ...(title === undefined ? {} : { title }),
          ...(hasOutput ? { outputSchema } : {}),
        };
      };
      const texts = new Map<string, string>();
      for (const [protocol, tools] of listedTools) {
        for (const { tool } of registered) {
          const listed = tools.get(tool.name);
          if (listed === undefined) continue;
          expect(listed, `${tool.name} on ${protocol}`).toEqual(onTheWire(tool, protocol));
          if (protocol === "2026-07-28") texts.set(tool.name, JSON.stringify(listed));
        }
      }
      for (const [name, tool] of listedTools.get("2025-06-18") ?? []) {
        const full = JSON.parse(texts.get(name) ?? "null");
        if (full === null) continue;
        if (full.outputSchema !== undefined && full.outputSchema.type !== "object") {
          delete full.outputSchema;
        }
        // The order of the keys too.
        expect(JSON.stringify(tool)).toBe(JSON.stringify(full));
      }
      // One tool a line, as 2026-07-28 lists it.
      const orderedKeys = (tool: Record<string, any>) => {
        const wire: Record<string, any> = onTheWire(tool, "2026-07-28");
        const order = ["name", "title", "description", "inputSchema", "outputSchema"];
        return JSON.stringify(
          Object.fromEntries(
            [
              ...order.filter((key) => key in wire),
              ...Object.keys(wire).filter((key) => !order.includes(key)),
            ].map((key) => [key, wire[key]]),
          ),
        );
      };
      for (const { tool } of registered) {
        const listed = texts.get(tool.name);
        if (listed !== undefined) expect(orderedKeys(tool)).toBe(listed);
      }
      // Toolkits register concurrently, so two servers may order them differently. The file
      // follows the server that was asked over HTTP; what no thread is listed keeps its place.
      const inOrder = (listings["thread-claude"] ?? []).map((name) =>
        registered.find(({ tool }) => tool.name === name)!,
      );
      const reordered = new Set(inOrder);
      const placed = registered.map((entry) => (reordered.has(entry) ? inOrder.shift()! : entry));
      // 9. Arguments a decoder refuses, and in what words. `null`: the call got past it.
      const lines: Array<string> = [];
      for (const { tool } of registered) {
        if (!(listings["thread-claude"] ?? []).includes(tool.name)) continue;
        const schema = tool.inputSchema as JsonSchema;
        const base = requiredOf(schema);
        const seen = new Set<string>();
        for (const wrong of [
          {},
          ...Object.entries((schema.properties ?? {}) as Record<string, JsonSchema>).flatMap(
            ([name, property]) =>
              wrongFor(property, 2).map((value): object => ({ ...base, [name]: value })),
          ),
        ]) {
          const text = JSON.stringify(wrong);
          if (seen.has(text)) continue;
          seen.add(text);
          const answer = yield* send({
            label: tool.name,
            token: claudeToken,
            headers: corner,
            body: rpc("tools/call", { name: tool.name, arguments: wrong }),
          }).pipe(Effect.timeoutOption("2 seconds"), TestClock.withLive);
          const error = Option.getOrUndefined(answer)?.body?.error;
          const prefix = `Invalid parameters for tool '${tool.name}': `;
          const message = String(error?.message ?? "").startsWith(prefix)
            ? error.message.slice(prefix.length)
            : null;
          lines.push(JSON.stringify([tool.name, wrong, message]));
        }
      }
      take();
      // What a decoder asks for and the advertised schema leaves out.
      const unadvertised = new Map<string, { nonBlank: Set<string>; notNull: Set<string> }>();
      for (const line of lines) {
        const [name, wrong, message] = JSON.parse(line) as [string, object, string | null];
        const hints = unadvertised.get(name) ?? { nonBlank: new Set(), notNull: new Set() };
        unadvertised.set(name, hints);
        for (const [, path] of (message ?? "").matchAll(/Expected a non-blank string\n {2}at (.*)/gu)) {
          hints.nonBlank.add(path!.replaceAll(/\[\d+\]/gu, "[]"));
        }
        const required = (registered.find(({ tool }) => tool.name === name)!.tool
          .inputSchema as JsonSchema).required;
        for (const [key, value] of Object.entries(wrong)) {
          const at = `["${key}"]`;
          const refused = new RegExp(`^Expected .*\\n {2}at ${RegExp.escape(at)}$`, "mu");
          if (value === null && !required?.includes(key) && refused.test(message ?? "")) {
            hints.notNull.add(at);
          }
        }
      }
      const hintsOf = (name: string) => {
        const hints = unadvertised.get(name);
        return (["nonBlank", "notNull"] as const)
          .filter((key) => (hints?.[key].size ?? 0) > 0)
          .map((key) => `"${key}":${JSON.stringify([...hints![key]])},`)
          .join("");
      };
      writeText(
        "tools.json",
        `[\n${placed
          .map(
            ({ listedTo, tool }) =>
              `{"listedTo":${JSON.stringify(listedTo)},${hintsOf(tool.name)}"tool":${orderedKeys(tool)}}`,
          )
          .join(",\n")}\n]\n`,
      );
      writeText("arguments.json", `[\n${lines.join(",\n")}\n]\n`);
    }),
  ).pipe(Effect.provide(NodeHttpServer.layerTest)),
  600_000,
);

/**
 * `subscriptions/listen` on the sessionless protocol. Its answer is a stream that stays open
 * until the client goes away, so this reads it with `fetch` for `LISTEN_READ_MS` and then
 * aborts: `response.open` says whether the stream was still open then, and `body` holds the
 * events read until that moment.
 */
const LISTEN_READ_MS = 2000;
it.effect("talia: subscriptions/listen", () =>
  Effect.scoped(
    Effect.gen(function* () {
      yield* HttpRouter.serve(layerServer, {
        disableListenLog: true,
        disableLogger: process.env.TALIA_MCP_LOG !== "1",
      }).pipe(Layer.build);
      const server = yield* HttpServer.HttpServer;
      const port = (server.address as { readonly port: number }).port;
      const exchanges: Array<unknown> = [];
      const listen = (label: string, params: Record<string, unknown>) =>
        Effect.promise(async () => {
          const headers = {
            accept: "application/json, text/event-stream",
            authorization: `Bearer ${tokenOf("thread-claude")}`,
            "mcp-method": "subscriptions/listen",
            "mcp-protocol-version": "2026-07-28",
          };
          const body = rpc("subscriptions/listen", { ...params, _meta: statelessMeta });
          const abort = new AbortController();
          const response = await fetch(`http://127.0.0.1:${port}/mcp`, {
            method: "POST",
            headers: { ...headers, "content-type": "application/json" },
            body: JSON.stringify(body),
            signal: abort.signal,
          });
          const reader = response.body!.getReader();
          const decoder = new TextDecoder();
          const timeout = new Promise<"timeout">((resolve) =>
            setTimeout(() => resolve("timeout"), LISTEN_READ_MS),
          );
          let text = "";
          let open = true;
          while (true) {
            const next = await Promise.race([reader.read(), timeout]);
            if (next === "timeout") break;
            if (next.done) {
              open = false;
              break;
            }
            text += decoder.decode(next.value, { stream: true });
          }
          abort.abort();
          const contentType = response.headers.get("content-type") ?? undefined;
          const parsed = parseBody(contentType, text);
          exchanges.push({
            label,
            request: { method: "POST", path: "/mcp", headers, body },
            response: {
              status: response.status,
              headers: Object.fromEntries(
                [...response.headers.entries()]
                  .filter(([name]) => !DROPPED_RESPONSE_HEADERS.has(name))
                  .toSorted(([left], [right]) => left!.localeCompare(right!)),
              ),
              bodyKind: parsed.kind,
              body: parsed.value,
              open,
            },
          });
        });
      yield* listen("tool list changes", { notifications: { toolsListChanged: true } });
      yield* listen("every list change", {
        notifications: {
          toolsListChanged: true,
          promptsListChanged: true,
          resourcesListChanged: true,
        },
      });
      yield* listen("nothing", { notifications: {} });
      yield* listen("a resource", { notifications: { resourceSubscriptions: ["file:///x"] } });
      yield* listen("without notifications", {});
      yield* listen("a flag that is not a boolean", { notifications: { toolsListChanged: "yes" } });
      writeJson("wire/subscriptions-2026-07-28.json", { ...header(), readMs: LISTEN_READ_MS, exchanges });
    }),
  ).pipe(Effect.provide(NodeHttpServer.layerTest)),
);
