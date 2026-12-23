// What upstream asks GitCafe and answers for the actions on a pull request
// and for a review (`PullRequestService.runAction` and `submitReview` over the
// GitCafe provider). Projects, people and answers are invented; every request
// is answered by the script.

import { Effect, Layer, ManagedRuntime, Option, RateLimit } from "./harness.mjs";
import { file, pkg, writeExpected } from "./lib.mjs";

const PubSub = await pkg("effect/PubSub");
const { HttpClient, HttpClientResponse } = await pkg("effect/http");
const NodeCrypto = await pkg("@effect/platform-node/NodeCrypto");
const NodeServices = await pkg("@effect/platform-node/NodeServices");

const server = "apps/server/src";
const Service = await file(`${server}/pullRequest/PullRequestService.ts`);
const Registry = await file(`${server}/pullRequest/PullRequestProviderRegistry.ts`);
const ReadCache = await file(`${server}/pullRequest/PullRequestReadCache.ts`);
const Viewed = await file(`${server}/persistence/PullRequestFilesViewed.ts`);
const Settings = await file(`${server}/serverSettings.ts`);
const Projects = await file(`${server}/project/ProjectService.ts`);
const Identities = await file(`${server}/project/RepositoryIdentityResolver.ts`);
const SourceControl = await file(`${server}/sourceControl/SourceControlProviderRegistry.ts`);
const Contracts = await file("packages/contracts/src/settings.ts");
const HostProcess = await file("packages/shared/src/HostProcess.ts");
const gitcafe = "packages/source-control-gitcafe/src/server";
const Provider = await file(`${gitcafe}/GitCafePullRequestProvider.ts`);
const Api = await file(`${gitcafe}/GitCafeApi.ts`);
const Credentials = await file(`${gitcafe}/GitCafeCredentials.ts`);
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");

const REPO = "/api/repos/acme/web";
const sha = (digit) => digit.repeat(40);
// The id the test's server gives every request.
const REQUEST = "00000000-0000-4000-8000-000000000001";

const person = (handle) => ({ kind: "local", actorId: `act-${handle}`, handle, displayName: handle, avatarUrl: `/avatars/${handle}.png` });
const detail = (number, over = {}) => ({
  id: `pull-${number}`,
  number,
  title: `Change ${number}`,
  description: "What it does.",
  state: "open",
  draft: false,
  sourceBranch: `feature/${number}`,
  targetBranch: "main",
  headOid: sha("b"),
  author: person("author-one"),
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-02T00:00:00.000Z",
  version: 3,
  closedAt: null,
  mergedAt: null,
  sourceRepo: null,
  observedBaseOid: sha("a"),
  mergeRoute: "native",
  lockedAt: null,
  viewerActorId: "act-octo",
  capabilities: { comment: true, review: true, merge: true, edit: true, moderate: true },
  ...over,
});
const PULLS = {
  3: detail(3, { draft: true }),
  4: detail(4),
  5: detail(5, { state: "merged", mergedAt: "2026-01-15T00:00:00.000Z" }),
  6: detail(6, { state: "closed", closedAt: "2026-01-16T00:00:00.000Z" }),
};
// Newest first, two within one second: one time has a fraction, one has none.
const LISTED = [
  [3, "2026-01-01T10:00:00.5Z"],
  [4, "2026-01-01T10:00:00Z"],
  [6, "2026-01-01T09:00:00Z"],
].map(([number, createdAt]) => {
  const { description, closedAt, mergedAt, sourceRepo, observedBaseOid, mergeRoute, lockedAt, viewerActorId, capabilities, ...row } = detail(number, { createdAt });
  return { ...row, reviewers: [], labels: [] };
});
const member = (number, position, state = "open") => ({ pullRequestNumber: number, position, title: `Change ${number}`, sourceBranch: `feature/${number}`, state, draft: false });
const STACK = { id: "st1", number: 2, revision: 7, landingBase: "main", members: [member(4, 2), member(5, 1, "merged"), member(6, 3)] };

const answer = (url, method) => {
  const path = url.pathname;
  if (path === "/api/auth/principal") return { body: { actorId: "act-octo", handle: "octo" } };
  if (method !== "GET") {
    if (path.endsWith("/merge")) return { status: 202, body: { id: "m1", state: "accepted" } };
    if (path.includes("/pulls/stacks/")) return { status: 202, body: { id: "op1", state: "running" } };
    if (path.endsWith("/reviews")) return { status: 201, body: { id: "r9" } };
    return { body: {} };
  }
  if (path === `${REPO}/pulls`) return { body: { items: LISTED, next: null } };
  if (path === `${REPO}/commit`) return { body: { oid: sha("c") } };
  if (path === REPO) return { body: { id: "repo-web", name: "web", defaultBranch: "main" } };
  if (path === `${REPO}/labels`) return { body: { items: [], next: null } };
  if (path.startsWith(`${REPO}/commits/`)) return { body: { items: [], next: null } };
  const one = new RegExp(`^${REPO}/pulls/(\\d+)(?:/(.+))?$`).exec(path);
  if (one) {
    const [, number, what] = one;
    const found = PULLS[number];
    if (found === undefined) return { status: 404, body: { title: "Not found" } };
    if (what === undefined) return { body: found };
    if (what === "status") return { body: { merge: { conflicts: "none", fastForward: true, strategies: ["merge", "squash", "rebase"], permitted: true, reasons: [], blockers: [] }, checks: { pending: 0, failing: 0, total: 0 } } };
    if (what === "changes") return { body: { version: 3, headOid: sha("b"), comparisonBaseOid: sha("a"), items: [], next: null } };
    if (what === "reviewers" || what === "labels") return { body: { items: [], next: null } };
    if (what === "stack") return { body: { stack: number === "4" || number === "6" ? STACK : null } };
  }
  return { status: 404, body: { title: "Not recorded" } };
};

const project = {
  id: "app",
  title: "app",
  workspaceRoot: "/work/app",
  repositoryIdentity: {
    canonicalKey: "git.cafe/acme/web",
    locator: { source: "git-remote", remoteName: "origin", remoteUrl: "https://git.cafe/acme/web.git" },
    provider: "gitcafe",
    owner: "acme",
    name: "web",
    displayName: "acme/web",
  },
  scripts: [],
};

const run = async (test) => {
  let asked = [];
  const http = Layer.succeed(
    HttpClient.HttpClient,
    HttpClient.make((request, url) =>
      Effect.sync(() => {
        const reply = test.change?.(url, request.method) ?? answer(url, request.method);
        const body = JSON.stringify(reply.body);
        asked.push({
          method: request.method,
          url: url.href,
          ...(request.body._tag === "Uint8Array"
            ? { sent: new TextDecoder().decode(request.body.body).replace(/"requestId":"[^"]*"/, `"requestId":"${REQUEST}"`) }
            : {}),
          reply: { status: reply.status ?? 200, body },
        });
        return HttpClientResponse.fromWeb(request, new Response(body, { status: reply.status ?? 200 }));
      }),
    ),
  );
  const api = Api.layer.pipe(
    Layer.provide(Credentials.layer),
    Layer.provide(http),
    Layer.provideMerge(TestHost.layer({ git: {} })),
    Layer.provide(Layer.succeed(HostProcess.Environment, { CAFE_TOKEN: "test-token" })),
    Layer.provide(Layer.succeed(HostProcess.WorkingDirectory, "/server")),
    Layer.provide(NodeServices.layer),
  );
  const service = Layer.unwrap(
    Effect.gen(function* () {
      const provider = yield* Provider.make;
      return Service.layer.pipe(
        Layer.provide(Layer.succeed(Registry.PullRequestProviderRegistry, Registry.fromProviders([provider]))),
      );
    }),
  );
  const runtime = ManagedRuntime.make(
    service.pipe(
      Layer.provide(api),
      Layer.provide(NodeCrypto.layerDigest),
      Layer.provide(RateLimit.layer),
      Layer.provide(
        Layer.mock(Settings.ServerSettingsService)({
          getSettings: Effect.succeed(Contracts.DEFAULT_SERVER_SETTINGS),
          subscribeChanges: PubSub.unbounded().pipe(Effect.flatMap(PubSub.subscribe)),
        }),
      ),
      Layer.provide(
        Layer.mock(Projects.ProjectService)({
          listShells: () => Effect.succeed([project]),
          getShell: () => Effect.succeed(Option.some(project)),
          topologyRevision: Effect.succeed(0),
        }),
      ),
      Layer.provide(Layer.mock(Identities.RepositoryIdentityResolver)({ resolve: () => Effect.succeed(null) })),
      Layer.provide(
        Layer.mock(SourceControl.SourceControlProviderRegistry)({
          get: () => Effect.succeed({}),
          resolveHandle: () => Effect.die("no remote is unrecognized"),
        }),
      ),
      Layer.provide(Layer.mock(Viewed.PullRequestFilesViewedRepository)({ list: () => Effect.succeed([]) })),
      Layer.provide(Layer.succeed(ReadCache.PullRequestReadCache, { get: (_key, lookup) => lookup, invalidate: () => Effect.void })),
      Layer.provide(NodeCrypto.layerSecureRandom),
    ),
  );
  const answered = await runtime.runPromise(
    Effect.gen(function* () {
      const pullRequests = yield* Service.PullRequestService;
      return yield* pullRequests[test.method](test.input).pipe(
        Effect.match({
          onSuccess: (ok) => ({ ok: test.method === "list" ? JSON.parse(JSON.stringify(ok)) : null }),
          onFailure: (error) => ({ error: JSON.parse(JSON.stringify(error)) }),
        }),
        Effect.provideService(RateLimit.Interactive, true),
      );
    }),
  );
  await runtime.dispose();
  if (answered.error) delete answered.error.cause;
  return { name: test.name, method: test.method, input: test.input, answer: answered, asked };
};

const at = (number, more) => ({ provider: "gitcafe", host: "git.cafe", projectId: "app", repository: "acme/web", number, ...more });
const act = (name, number, action, more = {}, change) => ({ name, method: "runAction", input: at(number, { action, ...more }), change });
const review = (name, number, verdict, more = {}, change) => ({ name, method: "submitReview", input: at(number, { verdict, body: "", comments: [], ...more }), change });
const pullIs = (number, over) => (url, method) => (method === "GET" && url.pathname === `${REPO}/pulls/${number}` ? { body: { ...PULLS[number], ...over } } : undefined);
const writes = (reply) => (_url, method) => (method === "GET" ? undefined : reply);
const heads = (...numbers) => numbers.map((number) => ({ number, headSha: sha("b") }));
const stacked = (number, action, more = {}) => ({ stackNumber: 2, expectedStackHeads: action === "merge" ? heads(4) : heads(4, 6), ...(action === "update-branch" ? { updateMethod: "rebase" } : {}), ...more });

const CASES = [
  act("close", 4, "close"),
  act("reopen", 6, "reopen"),
  act("to a draft", 4, "draft"),
  act("ready for review", 3, "ready"),
  act("reopening an open one", 4, "reopen"),
  act("readying one that is no draft", 4, "ready"),
  act("closing without the right", 4, "close", {}, pullIs(4, { capabilities: { comment: true, review: true, merge: false, edit: false, moderate: false } })),
  act("merge", 4, "merge"),
  act("squash at the head seen", 4, "merge", { mergeMethod: "squash", expectedHeadSha: sha("b") }),
  act("merge through a provider", 4, "merge", {}, pullIs(4, { mergeRoute: "provider" })),
  act("no merge route", 4, "merge", {}, pullIs(4, { mergeRoute: "unsupported" })),
  act("no head reported", 4, "merge", {}, pullIs(4, { headOid: null })),
  act("the head moved", 4, "merge", { expectedHeadSha: sha("d") }),
  act("a merge that failed", 4, "merge", {}, writes({ status: 202, body: { id: "m1", state: "failed", reason: "The base moved." } })),
  act("a merge that failed without a word", 4, "merge", {}, writes({ status: 202, body: { id: "m1", state: "failed" } })),
  act("merging a draft", 3, "merge"),
  act("merging a merged one", 5, "merge"),
  act("a stale version", 4, "merge", {}, writes({ status: 409, body: { title: "Conflict", detail: "The pull request changed." } })),
  act("updating a branch alone", 4, "update-branch", { updateMethod: "rebase" }),
  act("auto merge", 4, "enable-auto-merge"),
  act("deleting the branch", 5, "delete-branch"),
  act("landing the stack", 4, "merge", stacked(4, "merge", { mergeMethod: "rebase" })),
  act("restacking", 4, "update-branch", stacked(4, "update-branch")),
  act("a layer moved", 4, "merge", stacked(4, "merge", { expectedStackHeads: [{ number: 4, headSha: sha("d") }] })),
  act("a layer more than seen", 4, "update-branch", stacked(4, "update-branch", { expectedStackHeads: heads(4) })),
  act("another stack", 4, "merge", stacked(4, "merge", { stackNumber: 3 })),
  act("a stack without heads", 4, "merge", { stackNumber: 2 }),
  act("closing a stack", 4, "close", { stackNumber: 2, expectedStackHeads: heads(4) }),
  act("merging a stack by merge", 4, "update-branch", stacked(4, "update-branch", { updateMethod: "merge" })),
  act("a stack that stopped", 4, "merge", stacked(4, "merge"), writes({ status: 202, body: { id: "op1", state: "stopped" } })),
  review("approving", 4, "approve", { expectedHeadSha: sha("b") }),
  review("requesting changes", 4, "request-changes", { body: "Not yet." }),
  review("a comment", 4, "comment", { body: "One thought." }),
  review("an empty comment", 4, "comment"),
  review("a comment on a line", 4, "comment", { body: "x", comments: [{ path: "src/a.ts", line: 2, side: "right", body: "Here." }] }),
  review("approving ones own", 4, "approve", {}, pullIs(4, { viewerActorId: "act-author-one" })),
  review("reviewing a moved head", 4, "approve", { expectedHeadSha: sha("d") }),
  review("no head to review", 4, "approve", {}, pullIs(4, { headOid: null })),
];

const recorded = [];
for (const test of CASES) {
  const one = await run(test);
  recorded.push(one);
  console.log(one.name, one.answer.error ? one.answer.error.detail : "ok", "|", one.asked.filter((each) => each.method !== "GET").length);
}
// One row at a time, each from where the one before said to go on.
const pages = [];
let cursors;
for (let page = 0; page < 3; page++) {
  const input = { state: "open", limit: 1, ...(cursors === undefined ? {} : { cursors }) };
  const one = await run({ name: `page ${page + 1}`, method: "list", input });
  pages.push(one);
  cursors = one.answer.ok?.nextCursors;
  console.log(one.name, one.answer.ok?.entries.map((entry) => entry.number), cursors);
}
writeExpected("gitcafe_write", { cases: recorded, pages });
process.exit(0);
