// talia: records what upstream answers for t3_mcp_servers_read and t3_mcp_server_update,
// the tools that show and change the MCP servers of an environment. Not upstream code.
// See record.sh.
//
// The handlers, the settings service and the sign-in service are upstream's, over an
// in-memory database and a temporary folder. Only the secret requests are replaced, by made-up values.
//
// Writes wire/mcp-server-tools.json: each call, what it answered and the servers the
// settings hold after it.
import { it } from "@effect/vitest";
import {
  EnvironmentId,
  EventId,
  MessageId,
  ProjectId,
  ProviderInstanceId,
  RunId,
  ThreadId,
  type OrchestrationV2DomainEvent,
} from "@t3tools/contracts";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as McpProviderSessions from "@t3tools/provider-core/server/McpProviderSessions";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";

import * as McpToolkitSupport from "../../testkit/McpToolkitSupport.ts";
import * as McpSignIn from "../mcpApps/McpSignIn.ts";
import * as EventSink from "../orchestration-v2/EventSink.ts";
import * as ProjectStore from "../orchestration-v2/ProjectStore.ts";
import * as ManagedPolicy from "../policy/ManagedPolicy.ts";
import * as HostResources from "../resourceTelemetry/HostResources.ts";
import * as NativeTelemetryClient from "../resourceTelemetry/NativeTelemetryClient.ts";
import * as SecretRequests from "../secrets/SecretRequests.ts";
import * as Settings from "../serverSettings.ts";
import * as McpInvocationContext from "./McpInvocationContext.ts";
import * as McpSignInNotices from "./McpSignInNotices.ts";
import * as McpToolAccess from "./McpToolAccess.ts";
import { idleThreadProjection, liveThreadShell } from "./McpToolAccess.testkit.ts";
import { writeJson } from "./TaliaMcpDump.ts";
import * as EnvironmentHandlers from "./toolkits/environment/handlers.ts";
import { EnvironmentToolkit } from "./toolkits/environment/tools.ts";

const environmentId = EnvironmentId.make("environment:talia");
const threadId = ThreadId.make("thread:talia");
const projectId = ProjectId.make("project:talia");
const runId = RunId.make("run:talia");

// What `request_secret` would have kept, by ref.
const secrets: Record<string, string> = {
  "secret-ref:token": "made-up-token",
  "secret-ref:client": "made-up-client-secret",
  "secret-ref:env": "made-up-env-value",
  "secret-ref:project": "made-up-project-value",
};

// The calls, in order: each starts from what the ones before saved.
const calls: ReadonlyArray<readonly [string, string, Record<string, unknown>]> = [
  ["nothing yet", "t3_mcp_servers_read", {}],
  [
    "an http server with secrets",
    "t3_mcp_server_update",
    {
      name: "linear",
      server: {
        url: "  https://mcp.example.test/mcp ",
        headers: {
          Authorization: { secretRef: "secret-ref:token", prefix: "Bearer " },
          "X-Team": "${TEAM}",
        },
        oauth: { clientId: "client-1", clientSecret: { secretRef: "secret-ref:client" } },
      },
    },
  ],
  ["read back", "t3_mcp_servers_read", {}],
  [
    "stored values kept at a new address",
    "t3_mcp_server_update",
    {
      name: "linear",
      server: {
        url: "https://mcp.example.test/v2",
        headers: { Authorization: { stored: true } },
        oauth: { clientId: "client-1", clientSecret: { stored: true } },
      },
    },
  ],
  [
    "a plain client secret",
    "t3_mcp_server_update",
    {
      name: "plain",
      server: { url: "https://plain.example.test/mcp", oauth: { clientId: "c", clientSecret: "s" } },
    },
  ],
  [
    "no secret is stored under that name",
    "t3_mcp_server_update",
    {
      name: "linear",
      server: { url: "https://mcp.example.test/v2", headers: { Other: { stored: true } } },
    },
  ],
  [
    "a header's secret does not become a variable's",
    "t3_mcp_server_update",
    { name: "linear", server: { command: "run", env: { Authorization: { stored: true } } } },
  ],
  [
    "no client secret is stored",
    "t3_mcp_server_update",
    {
      name: "plain",
      server: {
        url: "https://plain.example.test/mcp",
        oauth: { clientId: "c", clientSecret: { stored: true } },
      },
    },
  ],
  [
    "both command and url",
    "t3_mcp_server_update",
    { name: "both", server: { command: "run", url: "https://both.example.test" } },
  ],
  ["neither command nor url", "t3_mcp_server_update", { name: "none", server: { enabled: true } }],
  [
    "headers with a command",
    "t3_mcp_server_update",
    { name: "bad", server: { command: "run", headers: { A: "b" } } },
  ],
  [
    "args with a url",
    "t3_mcp_server_update",
    { name: "bad", server: { url: "https://bad.example.test", args: ["x"] } },
  ],
  [
    "env with a url",
    "t3_mcp_server_update",
    { name: "bad", server: { url: "https://bad.example.test", env: { A: "b" } } },
  ],
  [
    "oauth with a command",
    "t3_mcp_server_update",
    { name: "bad", server: { command: "run", oauth: { clientId: "c" } } },
  ],
  [
    "a ref nothing is kept for",
    "t3_mcp_server_update",
    {
      name: "bad",
      server: {
        url: "https://bad.example.test",
        headers: { A: { secretRef: "secret-ref:missing" } },
      },
    },
  ],
  [
    "a command, switched off",
    "t3_mcp_server_update",
    {
      name: "files",
      server: {
        enabled: false,
        command: " npx ",
        args: ["-y", " files "],
        env: { TOKEN: { secretRef: "secret-ref:env" }, PLAIN: "v", REF: "${HOME}", EMPTY: "" },
      },
    },
  ],
  [
    "the variable's secret kept",
    "t3_mcp_server_update",
    { name: "files", server: { command: "npx", env: { TOKEN: { stored: true } } } },
  ],
  [
    "a project switches the environment's off",
    "t3_mcp_server_update",
    { projectId, name: "linear", server: { enabled: false } },
  ],
  [
    "nothing of that name to switch",
    "t3_mcp_server_update",
    { projectId, name: "ghost", server: { enabled: true } },
  ],
  [
    "args without a command for a project",
    "t3_mcp_server_update",
    { projectId, name: "linear", server: { args: ["x"] } },
  ],
  [
    "a project's own server",
    "t3_mcp_server_update",
    {
      projectId,
      name: "docs",
      server: {
        url: "https://docs.example.test/mcp",
        headers: { Authorization: { secretRef: "secret-ref:project" } },
      },
    },
  ],
  [
    "a project's secret kept",
    "t3_mcp_server_update",
    {
      projectId,
      name: "docs",
      server: {
        url: "https://docs.example.test/mcp",
        headers: { Authorization: { stored: true } },
      },
    },
  ],
  ["the project's entries", "t3_mcp_servers_read", { projectId }],
  [
    "no such project",
    "t3_mcp_servers_read",
    { projectId: "project:none" },
  ],
  [
    "no such project to change",
    "t3_mcp_server_update",
    { projectId: "project:none", name: "docs", server: null },
  ],
  ["a project's entry goes", "t3_mcp_server_update", { projectId, name: "docs", server: null }],
  ["it was not there", "t3_mcp_server_update", { projectId, name: "docs", server: null }],
  ["a server goes", "t3_mcp_server_update", { name: "plain", server: null }],
  ["a server that is not there goes", "t3_mcp_server_update", { name: "plain", server: null }],
  ["the reserved name", "t3_mcp_server_update", { name: "t3-code", server: null }],
  ["a name with capitals", "t3_mcp_server_update", { name: "Linear", server: null }],
  ["a padded name", "t3_mcp_server_update", { name: " files ", server: null }],
  [
    "a padded variable name",
    "t3_mcp_server_update",
    { name: "padded", server: { command: "run", env: { " KEY ": "v" } } },
  ],
  [
    "stored: false",
    "t3_mcp_server_update",
    { name: "padded", server: { command: "run", env: { KEY: { stored: false } } } },
  ],
];

const seedState = Layer.effectDiscard(
  Effect.gen(function* () {
    const projectStore = yield* ProjectStore.ProjectStoreV2;
    yield* projectStore.apply({
      sequence: 1,
      eventId: EventId.make("seed:project"),
      aggregateKind: "project",
      aggregateId: projectId,
      occurredAt: "2026-01-01T00:00:00.000Z",
      commandId: null,
      causationEventId: null,
      correlationId: null,
      metadata: {},
      type: "project.created",
      payload: {
        projectId,
        title: "Talia",
        workspaceRoot: "/workspace/talia",
        defaultModelSelection: null,
        scripts: [],
        createdAt: "2026-01-01T00:00:00.000Z",
        updatedAt: "2026-01-01T00:00:00.000Z",
      },
    });
    const eventSink = yield* EventSink.EventSinkV2;
    const shell = { ...liveThreadShell(threadId), projectId };
    const events: ReadonlyArray<OrchestrationV2DomainEvent> = [
      {
        id: EventId.make("seed:thread"),
        type: "thread.created",
        threadId,
        occurredAt: DateTime.makeUnsafe(0),
        payload: idleThreadProjection(shell).thread,
      },
      {
        id: EventId.make("seed:run"),
        type: "run.created",
        threadId,
        runId,
        occurredAt: DateTime.makeUnsafe(0),
        payload: {
          id: runId,
          threadId,
          ordinal: 1,
          providerInstanceId: ProviderInstanceId.make("codex"),
          modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
          providerThreadId: null,
          userMessageId: MessageId.make("msg:talia:1"),
          rootNodeId: null,
          activeAttemptId: null,
          status: "running",
          requestedAt: DateTime.makeUnsafe(0),
          startedAt: null,
          completedAt: null,
          checkpointId: null,
          contextHandoffId: null,
        },
      },
    ];
    yield* eventSink.write({ events });
  }),
);

const layerEnvironment = () => {
  const layerBase = McpToolkitSupport.makeMcpTestBaseLayer({
    prefix: "talia-mcp-servers-",
    name: "talia-mcp-servers",
    environmentDescriptor: {
      environmentId,
      label: "Test",
      platform: { os: "linux", arch: "x64" },
      serverVersion: "0.0.0",
      capabilities: { repositoryIdentity: false },
    },
  });
  const layerSeeded = seedState.pipe(Layer.provideMerge(layerBase));
  // The server's own settings service, not the testkit's in-memory one: it moves secrets
  // into the secret store and fills them in again.
  const layerSupport = Settings.layer.pipe(
    Layer.provide(ManagedPolicy.layerTest()),
    Layer.provideMerge(layerSeeded),
    Layer.provide(NodeServices.layer),
  );
  const layerSecrets = Layer.effect(
    SecretRequests.SecretRequests,
    Effect.map(SecretRequests.SecretRequests, (real) =>
      SecretRequests.SecretRequests.of({
        ...real,
        consume: (input) => {
          const value = secrets[input.ref];
          return value === undefined ? real.consume(input) : Effect.succeed(value);
        },
      }),
    ),
  ).pipe(Layer.provideMerge(layerSupport));
  const layerSignIn = Layer.merge(
    layerSecrets,
    Layer.fresh(McpSignIn.layer).pipe(
      Layer.provide(McpSignInNotices.layer),
      Layer.provide(McpProviderSessions.layer),
      Layer.provide(layerSecrets),
    ),
  );
  return McpToolAccess.HandlersLayer.layer(EnvironmentHandlers.layer).pipe(
    Layer.provideMerge(
      Layer.mergeAll(
        layerSignIn,
        Layer.succeed(McpInvocationContext.McpInvocationContext, {
          environmentId,
          requestNamespace: "provider:talia",
          thread: {
            threadId,
            providerSessionId: "provider:talia",
            providerInstanceId: ProviderInstanceId.make("codex"),
          },
          client: undefined,
          capabilities: new Set(["orchestration" as const]),
          issuedAt: 0,
        }),
        HostResources.layer.pipe(
          Layer.provide(NativeTelemetryClient.layerTest()),
          Layer.provide(layerSignIn),
        ),
      ),
    ),
  );
};

it.effect("records t3_mcp_servers_read and t3_mcp_server_update", () =>
  Effect.gen(function* () {
    const toolkit = yield* EnvironmentToolkit;
    const settings = yield* Settings.ServerSettingsService;
    const records: Array<unknown> = [];
    for (const [says, tool, args] of calls) {
      const answer = yield* toolkit
        .handle(tool as never, args as never)
        .pipe(
          Stream.unwrap,
          Stream.runCollect,
          Effect.map((results) => {
            const last = Array.from(results).at(-1)!;
            return {
              isFailure: last.isFailure,
              result: last.encodedResult,
            };
          }),
          Effect.catch((error) => Effect.succeed({ rejected: (error as { _tag?: string })._tag })),
        );
      const saved = yield* settings.getSettings;
      records.push({
        says,
        tool,
        arguments: args,
        answer,
        servers: saved.mcpServers,
        projects: saved.projectSettingsOverrides[projectId]?.mcpServers ?? null,
      });
    }
    writeJson("wire/mcp-server-tools.json", records);
  }).pipe(Effect.provide(layerEnvironment())),
);
