// What `pullRequests.list` asks GitHub and answers (`PullRequestService.list`
// over the GitHub provider). The projects and the answers are invented.

import { Effect, Layer, layers, ManagedRuntime, Option } from "./harness.mjs";
import { file, pkg, writeExpected } from "./lib.mjs";

const PubSub = await pkg("effect/PubSub");
const NodeCrypto = await pkg("@effect/platform-node/NodeCrypto");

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
const Provider = await file("packages/source-control-github/src/server/GitHubPullRequestProvider.ts");

const project = (id, repository) => ({
  id,
  title: id,
  workspaceRoot: `/work/${id}`,
  repositoryIdentity: {
    canonicalKey: `github.com/${repository}`.toLowerCase(),
    locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://github.com/${repository}.git` },
    provider: "github",
    owner: repository.split("/")[0],
    name: repository.split("/")[1],
    displayName: repository,
  },
  scripts: [],
});
const projects = [project("app", "Acme/App"), project("tools", "acme/tools")];

const row = (repository, number, over = {}) => ({
  __typename: "PullRequest",
  id: `id-${repository}-${number}`,
  number,
  title: `Change ${number}`,
  url: `https://github.com/${repository}/pull/${number}`,
  author: { __typename: "User", login: "author-one", avatarUrl: "", name: "Author One" },
  headRefName: `feature/${number}`,
  baseRefName: "main",
  state: "OPEN",
  isDraft: false,
  mergeable: "MERGEABLE",
  reviewDecision: null,
  latestReviews: { nodes: [] },
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: `2026-01-02T00:00:${String(number).padStart(2, "0")}Z`,
  mergedAt: null,
  repository: { nameWithOwner: repository },
  reviewRequests: { nodes: [] },
  labels: { nodes: [] },
  commits: { nodes: [{ commit: { statusCheckRollup: { state: "SUCCESS" } } }] },
  stack: null,
  stackEntry: null,
  ...over,
});
const page = (nodes, more = null) => ({
  pageInfo: { hasNextPage: more !== null, endCursor: more },
  nodes,
});

const busy = [
  row("Acme/App", 9, {
    labels: { nodes: [{ name: "bug", color: "d73a4a", description: "" }] },
    reviewRequests: { nodes: [{ requestedReviewer: { __typename: "User", login: "octo" } }] },
  }),
  row("Acme/App", 8, {
    state: "OPEN",
    isDraft: true,
    author: { __typename: "Bot", login: "helper-bot", avatarUrl: "https://example.test/b.png" },
    reviewDecision: "REVIEW_REQUIRED",
    latestReviews: { nodes: [{ state: "CHANGES_REQUESTED", isMinimized: false, author: { __typename: "User", login: "r" } }] },
    commits: { nodes: [{ commit: { statusCheckRollup: { state: "PENDING" } } }] },
    stack: { number: 2, size: 2, baseRefName: "main" },
    stackEntry: { position: 1 },
  }),
  row("Acme/App", 7, { author: { __typename: "User", login: "Octo", avatarUrl: "", name: null }, commits: { nodes: [] } }),
];

const graphql = (data) => ({ body: { data: { rateLimit: { cost: 1 }, ...data } } });
const named = (body) => /^\s*query\s+(\w+)/.exec(body?.query ?? "")?.[1] ?? null;

/** What each case's GitHub answers, by the query asked. */
const github = (over = {}) => (request) => {
  const operation = request.path === "/user" ? "user" : named(request.body);
  const q = request.body?.variables?.q ?? "";
  const replies = {
    user: () => ({ body: { id: 1, login: "octo" } }),
    PullRequestSearchWithStacks: () =>
      graphql({ search: page(q.includes("repo:Acme/App") ? busy : []) }),
    PullRequestList: () => graphql({ repository: { pullRequests: page([]) } }),
    ...over,
  };
  const reply = replies[operation];
  if (reply === undefined) return { status: 500, body: { message: `unscripted ${operation}` } };
  return reply(request, q);
};

const cases = [
  { name: "open ones of every project", input: { state: "open" }, github: github() },
  {
    name: "a first slice that leaves rows behind",
    input: { state: "open", limit: 2 },
    github: github(),
  },
  {
    name: "the slice after it",
    input: {
      state: "open",
      limit: 2,
      cursors: { "github.com acme/app": "2026-01-02T00:00:08Z|2|8" },
    },
    github: github(),
  },
  {
    name: "ones awaiting the viewer's review",
    input: { state: "open", involvement: "reviewing", filters: { labels: [["bug"]] } },
    github: github(),
  },
  {
    name: "search refused, repositories read one by one",
    input: { state: "open", projectId: "app" },
    github: github({
      PullRequestSearchWithStacks: () => ({ body: { errors: [{ message: "Something went wrong" }] } }),
      PullRequestSearch: () => graphql({ search: page(busy.slice(0, 2)) }),
      PullRequestStackMembership: () =>
        graphql({
          _0_repository: { pullRequest: { stack: null, stackEntry: null } },
          _1_repository: {
            pullRequest: { stack: { number: 2, size: 2, baseRefName: "main" }, stackEntry: { position: 2 } },
          },
        }),
    }),
  },
  {
    name: "mergeability GitHub has yet to work out",
    input: { state: "open", projectId: "app" },
    github: github({
      PullRequestSearchWithStacks: () =>
        graphql({ search: page([row("Acme/App", 9, { mergeable: "UNKNOWN" })]) }),
      PullRequestMergeability: () =>
        graphql({
          nodes: [
            {
              __typename: "PullRequest",
              id: "id-Acme/App-9",
              state: "OPEN",
              headRefName: "feature/9",
              baseRefName: "main",
              updatedAt: "2026-01-02T00:00:09Z",
              mergeable: "CONFLICTING",
            },
          ],
        }),
    }),
  },
  {
    name: "not signed in",
    input: { state: "open" },
    github: () => ({ status: 401, body: { message: "Bad credentials" } }),
  },
  {
    name: "a cursor that says nothing",
    input: { state: "open", cursors: { "github.com acme/app": "later" } },
    github: github(),
  },
];

const recorded = [];
for (const { name, input, github: answer } of cases) {
  const exchanges = [];
  const { layer } = layers((request) => {
    const reply = answer(request);
    exchanges.push({ request, reply });
    return reply;
  });
  const service = Layer.unwrap(
    Effect.gen(function* () {
      const provider = yield* Provider.make;
      return Service.layer.pipe(
        Layer.provide(Layer.succeed(Registry.PullRequestProviderRegistry, Registry.fromProviders([provider]))),
      );
    }),
  );
  const listed = (filter) =>
    projects.filter((each) => filter?.projectIds === undefined || filter.projectIds.includes(each.id));
  const runtime = ManagedRuntime.make(
    service.pipe(
      Layer.provide(
        Layer.mock(Settings.ServerSettingsService)({
          getSettings: Effect.succeed(Contracts.DEFAULT_SERVER_SETTINGS),
          subscribeChanges: PubSub.unbounded().pipe(Effect.flatMap(PubSub.subscribe)),
        }),
      ),
      Layer.provide(
        Layer.mock(Projects.ProjectService)({
          listShells: (filter) => Effect.succeed(listed(filter)),
          getShell: (id) => Effect.succeed(Option.fromNullishOr(listed({ projectIds: [id] })[0])),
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
      Layer.provide(Layer.mock(Viewed.PullRequestFilesViewedRepository)({})),
      Layer.provide(
        Layer.succeed(ReadCache.PullRequestReadCache, {
          get: (_key, lookup) => lookup,
          invalidate: () => Effect.void,
        }),
      ),
      Layer.provide(NodeCrypto.layerSecureRandom),
      Layer.provideMerge(layer),
    ),
  );
  const answered = await runtime.runPromise(
    Effect.gen(function* () {
      const pullRequests = yield* Service.PullRequestService;
      return yield* pullRequests.list(input).pipe(
        Effect.match({
          onSuccess: (ok) => ({ ok }),
          onFailure: (error) => ({ error: JSON.parse(JSON.stringify(error)) }),
        }),
      );
    }),
  );
  // Each distinct request once, with what it was answered.
  const asked = new Map(exchanges.map((each) => [JSON.stringify(each.request), each]));
  recorded.push({ name, input, exchanges: [...asked.values()], answer: answered });
  await runtime.dispose();
}

// The clock is the recorder's own.
const timeless = JSON.stringify(recorded, (key, value) => (key === "observedAt" ? 0 : value));
writeExpected("list", JSON.parse(timeless));
