// talia: the callers and mocked services the MCP recorders share. Not upstream code.
// See record.sh.
import { NodeHttpServer } from "@effect/platform-node";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { EnvironmentId, ProjectId, ProviderInstanceId, RunId, ThreadId } from "@t3tools/contracts";
import * as Option from "effect/Option";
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

export const environmentId = EnvironmentId.make("environment-talia-mcp");
export const claude = ProviderInstanceId.make("claudeAgent");
export const codex = ProviderInstanceId.make("codex");
export const forgeProject = ProjectId.make("project:talia-mcp");
export const noForgeProject = ProjectId.make("project:talia-mcp-no-forge");

export type Capability = McpInvocationContext.McpCapability;
export const issuedToEveryThread: ReadonlyArray<Capability> = [
  "orchestration",
  "worktree",
  "pull-requests",
  "issues",
];

export const threadScope = (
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
export const callers = {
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
export type CallerName = keyof typeof callers;

// A registry token has no dot; a signed-in client's token is `<payload>.<signature>`.
export const tokenOf = (caller: CallerName) =>
  caller === "outside-client" ? "outsideClient.signature" : `token${caller.replace(/-/g, "")}`;

export const liveShell = (threadId: ThreadId) => {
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
export const toolHandlerServices = Layer.mergeAll(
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

export const layerRegistry = Layer.mock(McpSessionRegistry.McpSessionRegistry)({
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

export const layerOutsideClients = Layer.succeed(McpHttpServer.McpClientAuthenticator, {
  authenticate: (request) =>
    Effect.succeed(
      request.headers.authorization === `Bearer ${tokenOf("outside-client")}`
        ? callers["outside-client"]
        : undefined,
    ),
});
