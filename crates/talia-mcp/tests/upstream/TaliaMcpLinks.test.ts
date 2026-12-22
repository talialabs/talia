// talia: records what upstream answers for the tools that link pull requests to threads.
// Not upstream code. See record.sh.
//
// The orchestrator, the projections and the MCP server are upstream's, over an in-memory
// database. Projects are made-up rows, and the pull request services only say which project
// a thread is in and take a request to sync.
//
// Writes wire/link-tools.json: the events it started from and each call with its result.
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
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { HttpBody, HttpClient, HttpRouter } from "effect/http";

import { HistoryReads } from "../diagnostics/HistoryReads.ts";
import { PeerLinks } from "../peer/PeerLinks.ts";
import { PullRequestService } from "../pullRequest/PullRequestService.ts";
import { PullRequestSyncReactor } from "../orchestration-v2/PullRequestSyncReactor.ts";
import * as ProviderReplayHarness from "../../testkit/ProviderReplayHarness.ts";
import { CodexProviderCapabilities } from "../orchestration-v2/Adapters/CodexAdapterSupport.ts";
import * as CommandReceiptStore from "../orchestration-v2/CommandReceiptStore.ts";
import * as LegacyV1ThreadImporter from "../orchestration-v2/legacy/LegacyV1ThreadImporter.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as ProviderAdapterRegistry from "../orchestration-v2/ProviderAdapterRegistry.ts";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import { ProjectService } from "../project/ProjectService.ts";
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
const callers: Record<string, { thread: string; capabilities: ReadonlyArray<"orchestration" | "pull-requests"> }> = {
  full: { thread: "t-full", capabilities: ["orchestration", "pull-requests"] },
  limited: { thread: "t-limited", capabilities: ["orchestration", "pull-requests"] },
  plan: { thread: "t-plan", capabilities: ["orchestration", "pull-requests"] },
  idle: { thread: "t-idle", capabilities: ["orchestration", "pull-requests"] },
  other: { thread: "t-other", capabilities: ["orchestration", "pull-requests"] },
  child: { thread: "t-child", capabilities: ["orchestration", "pull-requests"] },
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
        capabilities: new Set(caller.capabilities),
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

thread("t-full");
run("t-full");
thread("t-limited", { runtimeMode: "approval-required" });
run("t-limited");
thread("t-plan", { interactionMode: "plan" });
run("t-plan");
thread("t-idle");
// A project whose remote is not known to be anywhere.
thread("t-other", { projectId: ProjectId.make("project:plain") });
run("t-other");
thread("t-child", {
  createdBy: "agent",
  lineage: {
    rootThreadId: ThreadId.make("t-full"),
    parentThreadId: ThreadId.make("t-full"),
    relationshipToParent: "subagent",
  },
});
run("t-child");

const snapshot = (state: string, headBranch: string, baseBranch: string) => ({
  state,
  title: `From ${headBranch}`,
  headBranch,
  baseBranch,
  isDraft: state === "open",
  updatedAt: null,
  syncedAt: "2026-01-01T00:00:00.000Z",
});
const held = (number: number, over: Record<string, unknown> = {}) => ({
  host: "github.com",
  repository: "acme/held",
  number,
  url: `https://github.com/acme/held/pull/${number}`,
  source: "agent",
  linkedAt: "2026-01-01T00:00:00.000Z",
  snapshot: null,
  stack: null,
  ...over,
});
// Links with what the host last said of them.
thread("t-held", {
  pullRequests: [
    held(1, { snapshot: snapshot("merged", "one", "main") }),
    held(2, { snapshot: snapshot("open", "two", "main") }),
    held(3, { snapshot: snapshot("open", "three", "two") }),
    held(4, { snapshot: snapshot("closed", "four", "main") }),
    held(5),
    held(6, { source: "stack-dismissed", snapshot: snapshot("closed", "six", "main") }),
    held(7, {
      repository: "acme/two",
      url: "https://github.com/acme/two/pull/7",
      source: "created",
      snapshot: snapshot("merged", "seven", "main"),
    }),
  ],
});
thread("t-many", {
  pullRequests: Array.from({ length: 53 }, (_, index) =>
    held(index + 1, { linkedAt: `2026-01-01T00:00:${String(index).padStart(2, "0")}.000Z` }),
  ),
});

const projectRows: Record<string, Record<string, unknown>> = {
  "project:one": {
    id: "project:one",
    title: "one",
    workspaceRoot: "/work/one",
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-01-01T00:00:00.000Z",
    updatedAt: "2026-01-01T00:00:00.000Z",
    repositoryIdentity: {
      canonicalKey: "github.com/acme/app",
      locator: {
        source: "git-remote",
        remoteName: "origin",
        remoteUrl: "git@github.com:Acme/App.git",
      },
      displayName: "acme/app",
      provider: "github",
      owner: "acme",
      name: "app",
    },
  },
  "project:plain": {
    id: "project:plain",
    title: "plain",
    workspaceRoot: "/work/plain",
    repositoryIdentity: null,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-01-01T00:00:00.000Z",
    updatedAt: "2026-01-01T00:00:00.000Z",
  },
};

interface Call {
  readonly label: string;
  readonly caller: string;
  readonly tool: string;
  readonly arguments: Record<string, unknown>;
}
const make =
  (tool: string) =>
  (label: string, args: Record<string, unknown>, caller = "full"): Call => ({
    label,
    caller,
    tool,
    arguments: args,
  });
const link = make("link_pull_request");
const linkAll = make("link_pull_requests");
const unlink = make("unlink_pull_request");
const unlinkAll = make("unlink_pull_requests");
const list = make("list_thread_pull_requests");
const web = (number: number) => `https://github.com/Acme/App/pull/${number}`;

// Links are listed by when they were made and then by name, so each is made in that order.
const calls: ReadonlyArray<Call> = [
  list("nothing yet", {}),
  link("by url", { url: web(7) }),
  link("again", { url: web(7) }),
  link("by number", { number: 9 }),
  link("another repository", { repository: "Other/Thing", number: 2 }),
  link("a gitlab host", { host: "gitlab.com", repository: "group/project", number: 3 }),
  link("a gitlab url", { url: "https://gitlab.com/group/sub/project/-/merge_requests/4" }),
  link("a url nobody knows", { url: "https://tracker.example.com/pr/5" }),
  link("one with its names", {
    url: "https://tracker.example.com/pr/5",
    repository: "a/b",
    number: 5,
  }),
  link("an issue", {
    url: "https://github.com/acme/app/issues/1",
    repository: "acme/app",
    number: 1,
  }),
  link("nothing named", {}),
  link("a repository without a number", { repository: "a/b" }),
  link("a repository written with its host", { repository: "github.com/a/b", number: 1 }),
  link("a number without a remote", { number: 4 }, "other"),
  link("a name without a host", { repository: "a/b", number: 1 }, "other"),
  link("a host without a remote", { host: "GitHub.com", repository: "A/B", number: 1 }, "other"),
  link("from a child", { number: 30 }, "child"),
  link("into another thread", { threadId: "t-idle", number: 31 }),
  link("a thread that is not there", { threadId: "t-none", number: 1 }),
  link("a thread above the caller", { threadId: "t-full", number: 1 }, "limited"),
  link("its own, limited", { number: 40 }, "limited"),
  link("after the run", { number: 1 }, "idle"),
  list("after linking", {}),

  linkAll("several", { urls: [web(11), web(12), "https://example.com/x", web(11), "no url"] }),
  linkAll("again", { urls: [web(12), web(13)] }),
  linkAll("none of them one", { urls: ["x"] }),
  linkAll("from a child", { urls: [web(30), web(32)] }, "child"),
  linkAll("after the run", { urls: [web(1)] }, "idle"),
  linkAll("a thread that is not there", { threadId: "t-none", urls: [web(1)] }),

  unlink("a link", { number: 7 }),
  unlink("again", { number: 7 }),
  unlink("by url", { url: web(9) }),
  unlink("nothing named", {}),
  unlink("after the run", { number: 1 }, "idle"),
  unlink("a thread above the caller", { threadId: "t-full", number: 12 }, "limited"),

  list("held", { threadId: "t-held" }),
  list("merged", { threadId: "t-held", states: ["merged"] }),
  list("open or unknown", { threadId: "t-held", states: ["open"] }),
  list("no state named", { threadId: "t-held", states: [] }),
  list("a page", { threadId: "t-many" }),
  list("the next", {
    threadId: "t-many",
    cursor: "2026-01-01T00:00:49.000Z github.com acme/held 0000000050",
  }),
  list("a thread that is not there", { threadId: "t-none" }),
  list("by a limited caller", { threadId: "t-held" }, "limited"),
  list("after the run", { threadId: "t-held" }, "idle"),

  unlinkAll("finished", { threadId: "t-held", states: ["merged", "closed"] }),
  list("what is left", { threadId: "t-held" }),
  unlinkAll("nothing left", { threadId: "t-held", states: ["merged"] }),
  unlinkAll("after the run", { threadId: "t-held", states: ["open"] }, "idle"),
  unlinkAll("a thread that is not there", { threadId: "t-none", states: ["open"] }),
];

const projects = Layer.mock(ProjectService)({
  getById: (id) => Effect.succeed(Option.fromUndefinedOr(projectRows[id] as never)),
});
const pullRequests = Layer.mergeAll(
  Layer.mock(PullRequestService)({
    addressedProject: (id) => Effect.succeed(projectRows[id] as never),
    servesProject: () => Effect.succeed(true),
  }),
  Layer.mock(PullRequestSyncReactor)({ requestSync: () => Effect.void }),
);

const services = () => {
  const layerDb = SqlitePersistence.layerMemory;
  const layerProjection = ProjectionStore.layer.pipe(
    Layer.provide(NodeCrypto.layerDigest),
    Layer.provide(layerDb),
  );
  const layerCore = ProviderReplayHarness.layerWithRegistry(
    { name: "talia-links" },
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
    projects,
    pullRequests,
    Layer.succeed(HistoryReads, null),
    // No environment is linked.
    Layer.mock(PeerLinks)({ get: () => Effect.succeed(Option.none()) }),
  );
};

it.live(
  "talia: pull request links",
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
        const session = opened.headers["mcp-session-id"];
        const answer = yield* post(
          given.caller,
          {
            jsonrpc: "2.0",
            id: nextId++,
            method: "tools/call",
            params: { name: given.tool, arguments: given.arguments },
          },
          session,
        );
        const parsed = parseBody(answer.headers["content-type"], yield* answer.text);
        const body = parsed.value as { readonly result?: unknown; readonly error?: unknown };
        recorded.push({
          ...given,
          ...(body.error === undefined ? { result: body.result } : { error: body.error }),
        });
      }
      const encode = Schema.encodeSync(Schema.toCodecJson(OrchestrationV2DomainEvent));
      writeJson("wire/link-tools.json", {
        ...header(),
        environmentId,
        callers,
        projects: projectRows,
        seed: seed.map((one) => encode(one)),
        calls: recorded,
      });
    }).pipe(Effect.scoped, Effect.provide(NodeHttpServer.layerTest)),
  120_000,
);
