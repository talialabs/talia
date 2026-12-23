// talia: records what upstream answers for the tools that read and change pull requests, and
// what it asks GitHub for each. Not upstream code. See record.sh.
//
// The orchestrator, the MCP server, `PullRequestService` and the GitHub provider are
// upstream's; GitHub itself is `TaliaMcpForgeGitHub.ts`. Projects are made-up rows.
//
// Writes wire/forge-tools.json: the events it started from, each call with its result, and
// each request made to GitHub during it with the reply.
import { NodeHttpServer } from "@effect/platform-node";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { it } from "@effect/vitest";
import {
  DEFAULT_SERVER_SETTINGS,
  EventId,
  GitManagerError,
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
import * as PubSub from "effect/PubSub";
import * as Redacted from "effect/Redacted";
import * as Schema from "effect/Schema";
import { HttpBody, HttpClient, HttpClientResponse, HttpRouter } from "effect/http";

import * as AppSignIn from "../../../../packages/source-control-github/src/server/GitHubAppSignIn.ts";
import * as AppAccess from "../../../../packages/source-control-github/src/server/GitHubAppAccess.ts";
import * as GitHubApi from "../../../../packages/source-control-github/src/server/GitHubPullRequestApi.ts";
import * as GitHubProvider from "../../../../packages/source-control-github/src/server/GitHubPullRequestProvider.ts";
import * as Credentials from "../../../../packages/source-control-github/src/server/GitHubCredentials.ts";
import * as Quota from "../../../../packages/source-control-github/src/server/GitHubQuota.ts";
import * as Policy from "../../../../packages/source-control-github/src/server/GitHubRequestPolicy.ts";
import * as Rest from "../../../../packages/source-control-github/src/server/GitHubRest.ts";
import * as RateLimit from "../../../../packages/source-control-core/src/server/SourceControlRateLimit.ts";
import * as TestHost from "../../../../packages/source-control-testing/src/TestSourceControlHost.ts";
import { HistoryReads } from "../diagnostics/HistoryReads.ts";
import { GitManager } from "../git/GitManager.ts";
import { PeerLinks } from "../peer/PeerLinks.ts";
import * as PullRequestFilesViewed from "../persistence/PullRequestFilesViewed.ts";
import { PullRequestService } from "../pullRequest/PullRequestService.ts";
import * as PullRequestServiceLayer from "../pullRequest/PullRequestService.ts";
import * as PullRequestProviderRegistry from "../pullRequest/PullRequestProviderRegistry.ts";
import * as PullRequestReadCache from "../pullRequest/PullRequestReadCache.ts";
import { PullRequestSyncReactor } from "../orchestration-v2/PullRequestSyncReactor.ts";
import * as ProviderReplayHarness from "../../testkit/ProviderReplayHarness.ts";
import { CodexProviderCapabilities } from "../orchestration-v2/Adapters/CodexAdapterSupport.ts";
import * as CommandReceiptStore from "../orchestration-v2/CommandReceiptStore.ts";
import * as LegacyV1ThreadImporter from "../orchestration-v2/legacy/LegacyV1ThreadImporter.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as ProviderAdapterRegistry from "../orchestration-v2/ProviderAdapterRegistry.ts";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as RepositoryIdentities from "../project/RepositoryIdentityResolver.ts";
import { ProjectService } from "../project/ProjectService.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as SourceControlRegistry from "../sourceControl/SourceControlProviderRegistry.ts";
import * as McpHttpServer from "./McpHttpServer.ts";
import type * as McpInvocationContext from "./McpInvocationContext.ts";
import * as McpSessionRegistry from "./McpSessionRegistry.ts";
import { header, parseBody, writeJson } from "./TaliaMcpDump.ts";
import * as GitHub from "./TaliaMcpForgeGitHub.ts";
import { environmentId, layerOutsideClients, toolHandlerServices } from "./TaliaMcpServices.ts";

const instanceId = ProviderInstanceId.make("codex");
const driver = ProviderDriverKind.make("codex");
const modelSelection = { instanceId, model: "gpt-5.4" };
const at = (minutes: number) =>
  DateTime.makeUnsafe(`2026-01-01T00:${String(minutes).padStart(2, "0")}:00.000Z`);

const callers: Record<string, { thread: string }> = {
  full: { thread: "t-full" },
  limited: { thread: "t-limited" },
  idle: { thread: "t-idle" },
  none: { thread: "t-none" },
  opened: { thread: "t-opened" },
  linked: { thread: "t-linked" },
  plain: { thread: "t-plain" },
  child: { thread: "t-child" },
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
        capabilities: new Set(["orchestration", "pull-requests"] as const),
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
const thread = (id: string, over: Record<string, unknown> = {}, running = true) => {
  event("thread.created", id, {
    id: ThreadId.make(id),
    projectId: ProjectId.make("project:one"),
    title: `Thread ${id}`,
    providerInstanceId: instanceId,
    modelSelection,
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: "feature/one",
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
  if (!running) return;
  event("run.created", id, {
    id: RunId.make(`run:${id}:1`),
    threadId: ThreadId.make(id),
    ordinal: 1,
    providerInstanceId: instanceId,
    modelSelection,
    providerThreadId: null,
    userMessageId: MessageId.make(`message:${id}:1`),
    rootNodeId: NodeId.make(`node:${id}:1`),
    activeAttemptId: RunAttemptId.make(`attempt:${id}:1`),
    status: "running",
    requestedAt: at(1),
    startedAt: at(1),
    completedAt: null,
    checkpointId: null,
    contextHandoffId: null,
  });
};

const branchPullRequest = {
  projectId: ProjectId.make("project:one"),
  repository: "Acme/App",
  number: 7,
  url: "https://github.com/Acme/App/pull/7",
};
const held = (number: number, over: Record<string, unknown> = {}) => ({
  host: "github.com",
  repository: "acme/app",
  number,
  url: `https://github.com/Acme/App/pull/${number}`,
  source: "created",
  linkedAt: "2026-01-01T00:00:00.000Z",
  snapshot: null,
  stack: null,
  ...over,
});

thread("t-full", { branchPullRequest });
thread("t-limited", { branchPullRequest, runtimeMode: "approval-required" });
thread("t-idle", { branchPullRequest }, false);
thread("t-none", { branch: "feature/none" });
// Opened a pull request whose state is not read yet.
thread("t-opened", { pullRequests: [held(7)] });
thread("t-linked", { branch: "feature/two", pullRequests: [held(7)] });
thread("t-plain", { projectId: ProjectId.make("project:plain") });
thread("t-child", {
  branchPullRequest,
  createdBy: "agent",
  lineage: {
    rootThreadId: ThreadId.make("t-full"),
    parentThreadId: ThreadId.make("t-full"),
    relationshipToParent: "subagent",
  },
});

const row = (id: string, root: string, identity: unknown) => ({
  id,
  title: id,
  workspaceRoot: root,
  defaultModelSelection: null,
  scripts: [],
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-01T00:00:00.000Z",
  repositoryIdentity: identity,
});
const projectRows: Record<string, Record<string, unknown>> = {
  "project:one": row("project:one", "/work/one", {
    canonicalKey: "github.com/acme/app",
    locator: {
      source: "git-remote",
      remoteName: "origin",
      remoteUrl: "https://github.com/Acme/App.git",
    },
    displayName: "Acme/App",
    provider: "github",
    owner: "Acme",
    name: "App",
  }),
  "project:plain": row("project:plain", "/work/plain", null),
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
const list = make("pull_request_list");
const read = make("pull_request_read");
const update = make("pull_request_update");
const create = make("pull_request_create");
const listLinked = make("list_thread_pull_requests");
const respond = make("pull_request_respond");
const review = make("pull_request_review");
const merge = make("pull_request_merge");
const logs = make("ci_logs");
const rerun = make("ci_rerun");
const sha = "1".repeat(40);
const cursor = (value: unknown) => Buffer.from(JSON.stringify(value)).toString("base64url");
const everything = ["body", "checks", "threads", "comments", "diff"];

const calls: ReadonlyArray<Call> = [
  list("open ones", {}),
  list("a short slice", { limit: 2, involvement: "all" }),
  list("searched", { query: "nothing" }),
  list("a cursor that is none", { cursor: "zzz" }),
  list("a cursor of another shape", { cursor: cursor({ a: 1 }) }),
  list("a cursor", { cursor: cursor({ "github.com acme/app": "2026-01-02T00:00:08Z|2|8" }) }),
  list("without a remote", {}, "plain"),
  list("after the run", {}, "idle"),

  read("the branch's", {}),
  read("everything", { number: 11, include: everything }),
  read("with resolved threads", { number: 12, include: ["threads"], includeResolved: true }),
  read("a long conversation", { number: 8, include: ["comments", "threads"] }),
  read("the next of it", {
    number: 8,
    cursor: cursor({ threads: null, comments: 2, includeResolved: false }),
  }),
  read("a long thread", { number: 9, include: ["threads"] }),
  read("a diff by cursor", { number: 13, include: ["diff"] }),
  read("by url and repository", { repository: "Acme/App", number: 15 }),
  read("one that is not there", { number: 99 }),
  read("a cursor that is none", { cursor: "!!" }),
  read("a cursor of another shape", { cursor: cursor({ diffs: "x" }) }),
  read("artifacts of a moved head", { number: 16, cursor: cursor({ artifacts: 2, headSha: "abc" }) }),
  read("no branch pull request", {}, "none"),
  read("one just opened", {}, "opened"),
  read("one opened from another branch", {}, "linked"),
  read("without a remote", {}, "plain"),
  read("without a remote by number", { number: 3 }, "plain"),
  read("after the run", { number: 17 }, "idle"),

  update("nothing", {}),
  update("title and body", { number: 18, title: " New title ", body: "New body" }),
  update("labels", { number: 19, addLabels: ["bug"], removeLabels: ["bug"] }),
  update("a reviewer", { number: 20, requestReviewers: ["Reviewer-Two"] }),
  update("no such reviewer", { number: 21, requestReviewers: ["nobody"] }),
  update("ready", { number: 42, ready: true }),
  update("back to draft", { number: 22, ready: false }),
  update("closed", { number: 23, state: "closed" }),
  update("reopened", { number: 41, state: "open" }),
  update("by a limited caller", { number: 24, title: "Limited" }, "limited"),
  update("after the run", { number: 25, title: "Late" }, "idle"),
  update("no branch pull request", { title: "x" }, "none"),

  respond("nothing", { number: 26 }),
  respond("resolved alone", { number: 26, body: "x", resolved: true }),
  respond("a comment", { number: 26, body: " Seen " }),
  respond("a reply", { number: 27, reviewThreadId: "T_1", body: "Done" }),
  respond("a reply that resolves", {
    number: 28,
    reviewThreadId: "T_1",
    body: "Done",
    resolved: true,
  }),
  respond("unresolved", { number: 29, reviewThreadId: "T_1", resolved: false }),
  respond("by a limited caller", { number: 26, body: "x" }, "limited"),

  review("a comment", { number: 30, verdict: "comment", body: "Looks fine" }),
  review("approval without a head", { number: 30, verdict: "approve" }),
  review("approval", { number: 30, verdict: "approve", expectedHeadSha: sha }),
  review("lines", {
    number: 31,
    verdict: "request-changes",
    body: "Two things",
    expectedHeadSha: sha,
    comments: [
      { path: "src/a.rs", line: 1, body: "added" },
      { path: "src/a.rs", line: 1, side: "old", body: "removed" },
      { path: "src/a.rs", line: 2, side: "old", body: "kept, on the left" },
      { path: "src/a.rs", startLine: 1, line: 2, body: "a range" },
    ],
  }),
  review("a line that is not shown", {
    number: 31,
    verdict: "comment",
    comments: [{ path: "src/a.rs", line: 400, body: "x" }],
  }),
  review("a start that is not shown", {
    number: 31,
    verdict: "comment",
    comments: [{ path: "src/a.rs", startLine: 300, line: 2, body: "x" }],
  }),
  review("a file that is not there", {
    number: 31,
    verdict: "comment",
    comments: [{ path: "src/gone.rs", line: 1, side: "old", body: "x" }],
  }),

  merge("a merge", { number: 43, expectedHeadSha: sha }),
  merge("by squash", { number: 43, expectedHeadSha: sha, method: "squash" }),
  merge("when it is ready", { number: 32, expectedHeadSha: sha, auto: true }),
  merge("a head that moved", { number: 33, expectedHeadSha: "2".repeat(40) }),
  merge("a draft", { number: 42, expectedHeadSha: sha }),
  merge("by a limited caller", { number: 43, expectedHeadSha: sha }, "limited"),
  merge("a shortened head", { number: 43, expectedHeadSha: sha.slice(0, 7) }),
  merge("too short a head", { number: 43, expectedHeadSha: sha.slice(0, 6) }),
  merge("by rebase", { number: 43, expectedHeadSha: sha, method: "rebase" }),

  logs("the failed ones", { number: 50 }),
  logs("one by name", { number: 50, check: " TESTS ", tailLines: 2 }),
  logs("one that passed", { number: 50, check: "build" }),
  logs("one from elsewhere", { number: 50, check: "external" }),
  logs("one past the fifth", { number: 50, check: "sixth" }),
  logs("no such name", { number: 50, check: "nothing here" }),
  logs("no checks", { number: 52 }),
  logs("no name among none", { number: 52, check: "x" }),
  logs("no branch pull request", {}, "none"),

  rerun("the failed ones", { number: 50 }),
  rerun("one by name", { number: 50, check: "tests" }),
  rerun("more of a run than failed", { number: 51 }),
  rerun("no checks", { number: 52 }),
  rerun("no such name", { number: 50, check: "nope" }),
  rerun("by a limited caller", { number: 50 }, "limited"),

  // The title says what the stand-in for `createPullRequest` makes of it.
  create("a new one", { title: " Add it ", body: "The body\n", stack: false }),
  listLinked("after opening one", {}),
  create("its open one", { title: "existing", body: "", stack: false }),
  create("its open one, labelled and made a draft", {
    title: "existing",
    body: "b",
    labels: [" bug "],
    draft: true,
    stack: false,
  }),
  create("opened ready", { title: "ready", body: "", draft: true, stack: false }),
  create("labels that are refused", {
    title: "new",
    body: "",
    labels: ["missing"],
    stack: false,
  }),
  create("another branch into a base", {
    head: " feature/one ",
    base: " main ",
    title: "new",
    body: "",
    private: false,
    stack: false,
  }),
  create("by a limited caller", { title: "new", body: "", stack: false }, "limited"),
  create("by a subagent", { title: "new", body: "", stack: false }, "child"),
  create("not listed yet", { title: "unlisted", body: "", stack: false }),
  create("refused", { title: "refused", body: "", stack: false }),
  create("after the run", { title: "new", body: "", stack: false }, "idle"),
];

const stacked = (label: string, args: Record<string, unknown>, caller = "full") =>
  merge(label, { expectedHeadSha: sha, stack: true, ...args }, caller);
const stackCalls: ReadonlyArray<Call> = [
  stacked("a stack with a layer that has landed", { number: 103 }),
  stacked("from the middle", { number: 102 }),
  stacked("by squash", { number: 103, method: "squash" }),
  stacked("by a method the branch does not allow", { number: 103, method: "rebase" }),
  stacked("onto a linear branch", { number: 172 }),
  stacked("onto a linear branch by merge", { number: 172, method: "merge" }),
  stacked("a merge that takes a while", { number: 112 }),
  stacked("a merge GitHub refuses", { number: 122 }),
  stacked("a merge that is queued", { number: 124 }),
  stacked("an answer that is none", { number: 126 }),
  stacked("a wait that has no name", { number: 128 }),
  stacked("a draft in the middle", { number: 133 }),
  stacked("a closed one in the middle", { number: 143 }),
  stacked("one that has landed", { number: 152 }),
  stacked("a head that is not reported", { number: 162 }),
  stacked("a head the stack no longer has", { number: 164 }),
  stacked("a head that moved", { number: 103, expectedHeadSha: "2".repeat(40) }),
  stacked("a shortened head", { number: 103, expectedHeadSha: sha.slice(0, 7) }),
  stacked("nothing below", { number: 43 }),
  stacked("a host without stacks", { number: 196 }),
  stacked("not stacked yet", { number: 182 }),
  stacked("on top of a stack", { number: 192 }),
  stacked("on the middle of a stack", { number: 195 }),
  stacked("on too many", { number: 340 }),
  stacked("when it is ready", { number: 103, auto: true }),
  stacked("when it is ready, and it is", { number: 103, auto: true, method: "squash" }),
  stacked("by a limited caller", { number: 103 }, "limited"),
  create("opened onto a branch", { title: "stacked", body: "" }),
  create("opened onto the middle of a stack", { title: "branched", body: "" }),
  create("opened onto the default branch", { title: "new", body: "", stack: true }),
];

const projects = Layer.mock(ProjectService)({
  getById: (id) => Effect.succeed(Option.fromUndefinedOr(projectRows[id] as never)),
  getShell: (id) => Effect.succeed(Option.fromUndefinedOr(projectRows[id] as never)),
  listShells: (filter) =>
    Effect.succeed(
      Object.values(projectRows).filter(
        (each) => filter?.projectIds === undefined || filter.projectIds.includes(each.id as never),
      ) as never,
    ),
  topologyRevision: Effect.succeed(0),
});

/** Each distinct exchange with GitHub, and the numbers of those of the running call. */
const exchanges: Array<string> = [];
const asked: Array<number> = [];
const noted = (request: unknown, reply: unknown) => {
  const written = JSON.stringify({ request, reply });
  const at = exchanges.indexOf(written);
  asked.push(at === -1 ? exchanges.push(written) - 1 : at);
};

const http = Layer.succeed(
  HttpClient.HttpClient,
  HttpClient.make((request) =>
    Effect.sync(() => {
      const url = new URL(request.url);
      const params = [...request.urlParams];
      const query =
        params.length === 0 ? url.search : `?${new URLSearchParams(params as never)}`;
      const body =
        request.body._tag === "Uint8Array"
          ? JSON.parse(new TextDecoder().decode(request.body.body))
          : null;
      const accept = request.headers.accept ?? "";
      const seen = {
        method: request.method,
        path: `${url.pathname}${query}`,
        body,
        ...(/\.(?:diff|raw\+json)$/.test(accept) ? { accept } : {}),
      };
      const reply = GitHub.answer(seen);
      // The query's text is the same for a name, and long.
      const short =
        body?.query === undefined
          ? seen
          : { ...seen, body: { name: GitHub.named(body), variables: body.variables } };
      noted(short, reply);
      const status = reply.status ?? 200;
      return HttpClientResponse.fromWeb(
        request,
        new Response(typeof reply.body === "string" ? reply.body : JSON.stringify(reply.body), {
          status,
          headers: { "content-type": "application/json" },
        }),
      );
    }),
  ),
);

const credentials = Layer.succeed(Credentials.GitHubCredentials, {
  get: () =>
    Effect.succeed({
      host: "github.com",
      token: Redacted.make("test-token"),
      source: "gh" as const,
      account: "octo",
      fingerprint: "github.com:f",
    }),
  saved: () => Effect.succeed(Option.none()),
  fingerprint: () => Effect.succeed("github.com:f"),
  invalidate: () => Effect.void,
});

const github = GitHubApi.layer.pipe(
  Layer.provideMerge(AppAccess.layer),
  Layer.provideMerge(Rest.layer),
  Layer.provideMerge(Policy.layer),
  Layer.provideMerge(
    Layer.mock(AppSignIn.GitHubAppSignIn)({
      token: () => Effect.succeed(Option.none()),
      invalidate: () => Effect.void,
    }),
  ),
  Layer.provideMerge(Quota.layer),
  Layer.provideMerge(RateLimit.layer),
  Layer.provideMerge(http),
  Layer.provideMerge(credentials),
  Layer.provide(NodeCrypto.layer),
  Layer.provide(TestHost.layer()),
  Layer.provide(NodeServices.layer),
);

const service = Layer.unwrap(
  Effect.gen(function* () {
    const provider = yield* GitHubProvider.make;
    return PullRequestServiceLayer.layer.pipe(
      Layer.provide(
        Layer.succeed(
          PullRequestProviderRegistry.PullRequestProviderRegistry,
          PullRequestProviderRegistry.fromProviders([provider]),
        ),
      ),
    );
  }),
);

const pullRequests = service.pipe(
  Layer.provide(
    Layer.mock(ServerSettings.ServerSettingsService)({
      // Merges then take agents' credits out of the commit message.
      getSettings: Effect.succeed({
        ...DEFAULT_SERVER_SETTINGS,
        removeAgentCreditsOnMerge: true,
      }),
      subscribeChanges: PubSub.unbounded<never>().pipe(Effect.flatMap(PubSub.subscribe)),
    }),
  ),
  Layer.provide(projects),
  Layer.provide(
    Layer.mock(RepositoryIdentities.RepositoryIdentityResolver)({
      resolve: () => Effect.succeed(null),
    }),
  ),
  Layer.provide(
    Layer.mock(SourceControlRegistry.SourceControlProviderRegistry)({
      get: () => Effect.succeed({} as never),
      resolveHandle: () => Effect.die("no remote is unrecognized"),
    }),
  ),
  Layer.provide(Layer.mock(PullRequestFilesViewed.PullRequestFilesViewedRepository)({})),
  Layer.provide(
    Layer.succeed(PullRequestReadCache.PullRequestReadCache, {
      get: (_key, lookup) => lookup,
      invalidate: () => Effect.void,
    }),
  ),
  Layer.provide(NodeCrypto.layerSecureRandom),
  Layer.provide(github),
);

/** What the running call asked `createPullRequest` for. */
let opening: unknown;

// `pullRequestRead` of `GitManager.ts`, without its refresh after a push of the
// checkout, and `createPullRequest` with the push and the opening scripted.
const gitManager = Layer.effect(
  GitManager,
  Effect.gen(function* () {
    const requests = yield* PullRequestService;
    return {
      pullRequestRead: ({ reference, diff }: any) =>
        Effect.gen(function* () {
          const detail = yield* requests.detail(reference);
          // talia reads the conversation as the web app does: what that asks
          // GitHub is recorded too, to replay it, and its result not compared.
          const page = yield* requests.activity(reference);
          for (const each of page.reviewThreads) {
            if (each.nextCommentsCursor === undefined) continue;
            yield* requests.threadComments({
              ...reference,
              threadId: each.id,
              cursor: each.nextCommentsCursor,
            });
          }
          const activity = yield* requests.activity(reference, "conversation");
          const read =
            diff === undefined
              ? Option.none()
              : Option.some(
                  yield* requests.diff({
                    ...reference,
                    ...(diff.cursor === undefined ? {} : { cursor: diff.cursor }),
                  }),
                );
          return { detail, activity, diff: read };
        }),
      createPullRequest: (input: any) =>
        Effect.gen(function* () {
          opening = input;
          if (input.title === "refused") {
            return yield* new GitManagerError({
              operation: "createPullRequest",
              cwd: input.cwd,
              reason: "branch-missing",
              detail: "This repository has no local branch x. Nothing was pushed.",
            });
          }
          const numbers: Record<string, number> = { existing: 43, stacked: 186, branched: 195 };
          const number = numbers[input.title] ?? 7;
          const made = {
            status: input.title === "existing" ? "opened_existing" : "created",
            ...(input.title === "unlisted"
              ? {}
              : { url: `https://github.com/Acme/App/pull/${number}`, number }),
            baseBranch: input.baseBranch ?? "main",
            headBranch: input.headBranch ?? "feature/one",
            title: input.title,
          };
          const ref = {
            projectId: input.projectId,
            host: "github.com",
            repository: "acme/app",
            number,
          };
          // `draftOpened`
          const draft =
            input.draft === true && (made.status !== "created" || input.title === "ready");
          if (draft) {
            const isDraft =
              made.status === "opened_existing" &&
              (yield* requests.summary({ ...ref, allowStale: false } as never)).isDraft;
            if (!isDraft) yield* requests.runAction({ ...ref, action: "draft" } as never);
          }
          if (input.labels === undefined) return made;
          const labelsAdded = yield* requests
            .setLabels({ ...ref, labels: input.labels, applied: true } as never)
            .pipe(
              Effect.as(true),
              Effect.catch(() => Effect.succeed(false)),
            );
          return { ...made, labelsAdded };
        }),
    } as never;
  }),
);

const services = () => {
  const layerDb = SqlitePersistence.layerMemory;
  const layerProjection = ProjectionStore.layer.pipe(
    Layer.provide(NodeCrypto.layerDigest),
    Layer.provide(layerDb),
  );
  const layerCore = ProviderReplayHarness.layerWithRegistry(
    { name: "talia-forge" },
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
    gitManager.pipe(Layer.provideMerge(pullRequests)),
    Layer.mock(PullRequestSyncReactor)({ requestSync: () => Effect.void }),
    Layer.succeed(HistoryReads, null),
    // No environment is linked.
    Layer.mock(PeerLinks)({ get: () => Effect.succeed(Option.none()) }),
  );
};

const record = (file: string, list: ReadonlyArray<Call>) =>
  Effect.gen(function* () {
      exchanges.length = 0;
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

      const client = yield* HttpClient.HttpClient;
      let nextId = 1;
      const post = (token: string, body: unknown, session?: string) =>
        client.post("/mcp", {
          headers: {
            accept: "application/json, text/event-stream",
            authorization: `Bearer ${token}`,
            ...(session === undefined ? {} : { "mcp-session-id": session }),
          },
          body: HttpBody.text(JSON.stringify(body), "application/json"),
        });
      const recorded: Array<unknown> = [];
      for (const given of list) {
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
        asked.length = 0;
        opening = undefined;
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
          github: [...asked],
          ...(opening === undefined ? {} : { opening }),
        });
      }
      // Upstream holds a pull request's summary from reading its page, where
      // talia asks for it: what that asks is recorded too, to replay it.
      yield* Context.get(context, PullRequestService).summary(
        {
          projectId: "project:one" as never,
          host: "github.com",
          repository: "acme/app",
          number: 7 as never,
        },
        { bypassCache: true },
      );
      const encode = Schema.encodeSync(Schema.toCodecJson(OrchestrationV2DomainEvent));
      writeJson(file, {
        ...header(),
        environmentId,
        callers,
        projects: projectRows,
        seed: seed.map((one) => encode(one)),
        calls: recorded,
        exchanges: exchanges.map((each) => JSON.parse(each)),
      });
    }).pipe(Effect.scoped, Effect.provide(NodeHttpServer.layerTest));

it.live("talia: pull request tools", () => record("wire/forge-tools.json", calls), 120_000);
it.live(
  "talia: pull request stacks",
  () => record("wire/forge-stack.json", stackCalls),
  120_000,
);
