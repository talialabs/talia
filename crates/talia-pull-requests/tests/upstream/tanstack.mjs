// What upstream asks TanStack Source and answers for a project there: the
// pages (`PullRequestService` over the TanStack Source provider), and the
// branch's pull request, one by name, a checkout and a new repository
// (`TanStackSourceSourceControlProvider`). Projects, accounts and answers are
// invented; every request is answered by the script, no host is reached.

import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect, Layer, ManagedRuntime, Option, RateLimit } from "./harness.mjs";
import { file, pkg, writeExpected } from "./lib.mjs";

const PubSub = await pkg("effect/PubSub");
const PlatformError = await pkg("effect/PlatformError");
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
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");
const tanstack = "packages/source-control-tanstack-source/src/server";
const Credentials = await file(`${tanstack}/TanStackSourceCredentials.ts`);
const Api = await file(`${tanstack}/TanStackSourceApi.ts`);
const Provider = await file(`${tanstack}/TanStackSourcePullRequestProvider.ts`);
const Forge = await file(`${tanstack}/TanStackSourceSourceControlProvider.ts`);

const HOST = "source.tanstack.com";
const REPO = "/repos/acme/app";
const sha = (digit) => digit.repeat(40);
const day = (number, hour = 12) => Date.UTC(2026, 0, number, hour, 0, 0);

// ---- what TanStack Source holds ----

const row = (number, state, over = {}) => ({
  number,
  title: `Change ${number}`,
  state,
  draft: false,
  author: "ada",
  labels: ["bug"],
  head: `feature/${number}`,
  createdAt: day(number),
  ...over,
});
const ROWS = {
  3: row(3, "open", { draft: true, head: "fork-owner:feature/3", author: "helper[bot]", labels: undefined }),
  4: row(4, "open"),
  5: row(5, "merged"),
  6: row(6, "closed", { author: null }),
  7: row(7, "open", { head: "refs/pull/7/head", visibility: "public" }),
  8: row(8, "open", { head: "feature/8", visibility: "private" }),
};
const detail = (number, over = {}) => ({
  ...ROWS[number],
  body: `What change ${number} does.`,
  base: "main",
  headRepo: "acme/app",
  headSha: sha("b"),
  baseSha: sha("a"),
  mergeCommitSha: null,
  mergedAt: null,
  mergedBy: null,
  mergeable: true,
  changedFiles: 3,
  reviewRequests: [],
  autoMerge: null,
  locked: false,
  htmlUrl: `https://${HOST}/@acme/app/pull/${number}`,
  ...over,
});
const PULLS = {
  3: detail(3, { headRepo: "fork-owner/app", mergeable: null, reviewRequests: undefined, locked: true, body: null, changedFiles: null }),
  4: detail(4, { reviewRequests: ["octo", "bob"], mergeable: true }),
  5: detail(5, { mergedAt: day(9), mergedBy: "bob", mergeCommitSha: sha("c") }),
  6: detail(6, { mergeable: false, autoMerge: { method: "squash" } }),
  7: detail(7, { headRepo: null, autoMerge: { method: "rebase" } }),
  8: detail(8, { headRepo: "acme/app.private", autoMerge: {} }),
};
/** Two pages of the open ones; the closed include the merged. */
const LISTED = {
  open: {
    "": { items: [ROWS[8], ROWS[4]], next: "p 2/+" },
    "p 2/+": { items: [ROWS[7], ROWS[3]], next: null },
  },
  closed: { "": { items: [ROWS[6], ROWS[5]], next: null } },
};
const PATCH =
  "diff --git a/src/a.ts b/src/a.ts\nindex 1111111..2222222 100644\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-one\n+two\n" +
  "diff --git a/src/old b.ts b/src/b.ts\nsimilarity index 100%\nrename from src/old b.ts\nrename to src/b.ts\n" +
  "diff --git a/src/a b#.ts b/src/a b#.ts\nnew file mode 100644\n--- /dev/null\n+++ b/src/a b#.ts\n@@ -0,0 +1 @@\n+new\n" +
  "diff --git a/logo.png b/logo.png\nnew file mode 100644\nBinary files /dev/null and b/logo.png differ\n";
const commits = { baseSha: sha("a"), headSha: sha("b"), mergeBaseSha: sha("9"), available: true };
const FILES = {
  ...commits,
  truncated: false,
  files: [
    { path: "src/a.ts", status: "modified", additions: 2, deletions: 1 },
    { path: "src/b.ts", oldPath: "src/old b.ts", status: "renamed", additions: 0, deletions: 0 },
    { path: "src/a b#.ts", status: "added", additions: 1, deletions: 0 },
    { path: "logo.png", status: "added", binary: true },
    { path: "big.bin", status: "added", binary: true },
  ],
};
const COMMITS = {
  ...commits,
  commitsTruncated: false,
  commits: [
    { sha: sha("9"), title: "The first change", author: { name: "Ada", timestamp: day(2) / 1000 } },
    { sha: sha("b"), title: "The second change", author: { name: "Bob", timestamp: day(3) / 1000 + 0.5 } },
  ],
};
const TIMELINE = {
  timeline: [
    { id: 101, comment: "First.", author: "bob", at: day(2) },
    { event: "labeled", actor: "octo", at: day(2) },
    { event: "head_updated" },
    { id: 102, comment: "Looks right.", author: "octo", at: day(3), updatedAt: day(4), review: "approved" },
    { id: 103, comment: null, author: null, at: day(3), updatedAt: day(3), review: "dismissed", moderation: "visible" },
    { id: 104, comment: "On a line.", author: "eve", at: day(5), path: "src/a.ts", reviewId: 102, replyTo: 201 },
    { id: 105, comment: "Hidden.", author: "eve", at: day(6), moderation: "spam" },
    { event: "commented", comment: "No id.", at: day(6) },
  ],
  next: "t2",
};
const threadComment = (id, over = {}) => ({ id, comment: `Comment ${id}.`, author: "bob", at: day(2), ...over });
const THREADS = [
  { id: 201, path: "src/a.ts", side: "new", line: 1, outdated: false, resolved: false, comments: [threadComment(201), threadComment(202, { author: "helper[bot]", updatedAt: day(3), comment: null })] },
  { id: 203, path: "src/a.ts", side: "old", line: 0, outdated: true, resolved: true, comments: [threadComment(203, { author: " " })] },
  { id: 204, path: "src/b.ts", side: "old", line: null, outdated: false, resolved: false, comments: [] },
  { id: 205, path: "", side: "new", line: 2, outdated: false, resolved: false, comments: [threadComment(205)] },
];
const RUN = "11111111-aaaa";
const OLD_RUN = "22222222-bbbb";
const ciRun = (id, headSha, workflow = "CI") => ({ id, workflow, headSha, createdAt: day(3), htmlUrl: `https://${HOST}/@acme/app/ci/${id}` });
const CHECK_RUNS = [
  { jobId: "job-old", name: "test", status: "completed", conclusion: "success", startedAt: day(2), completedAt: day(2) },
  { jobId: "job-1", name: "test", status: "completed", conclusion: "failure", startedAt: day(3), completedAt: day(3), summary: "## Failed\nmore" },
  { jobId: "job-2", name: "lint", status: "completed", conclusion: "success", startedAt: null, completedAt: day(3), summary: "" },
  { name: "vercel", status: "in_progress", conclusion: null, url: "https://ci.example.test/v", source: "github" },
  { name: "replaced", view: "superseded", status: "completed", conclusion: "failure" },
  { name: "gate", status: "waiting", conclusion: null, url: null },
  { name: "stale", status: "completed", conclusion: "stale" },
  { name: "odd", status: "completed", conclusion: "timed_out" },
  { name: "none", status: "completed", conclusion: null },
  { jobId: "job-unlisted", name: "skipped", status: "completed", conclusion: "skipped" },
];
const MERGE_CHECKS = {
  headSha: sha("b"),
  checks: [{ name: "CI/test", state: "failing", reason: "It failed." }],
  upToDate: false,
  mayMerge: false,
  refusal: "Required checks failed.",
};
const STACK = {
  members: [
    { number: 3, title: "Change 3", headRef: "refs/heads/feature/3", baseRef: "main", draft: true },
    { number: 4, title: "Change 4", headRef: "feature/4", baseRef: "feature/3", draft: false },
  ],
};
const LABELS = [
  { name: "bug", color: "d73a4a", description: "Broken" },
  { name: "needs docs", color: null },
];
const REPOSITORY = { owner: "acme", name: "app", defaultBranch: "main", cloneUrl: `https://${HOST}/@acme/app.git`, extra: 1 };

const problem = (status, message) => ({ status, body: { error: message } });

/** What TanStack Source answers a change with: it takes every one. */
const written = (method, path, sent) => {
  if (method === "POST" && path === "/repos") {
    return { status: 201, body: { owner: sent.owner, name: sent.name, defaultBranch: null, cloneUrl: `https://${HOST}/@${sent.owner}/${sent.name}.git` } };
  }
  if (method === "POST" && path === `${REPO}/private-remote`) {
    return { body: { owner: "acme", name: "app.private", defaultBranch: null, cloneUrl: `https://${HOST}/@acme/app.private.git` } };
  }
  if (method === "DELETE") return { status: 204, body: "" };
  return { status: 200, body: {} };
};

const answer = (url, method, sent) => {
  const path = url.pathname.slice("/api/v1".length);
  const query = url.searchParams;
  if (path === "/user") return { body: { username: "octo" } };
  if (method !== "GET") return written(method, path, sent);
  if (path === REPO) return { body: REPOSITORY };
  if (path === `${REPO}/pulls`) {
    const head = query.get("head");
    if (head !== null) {
      const state = query.get("state");
      const matches = Object.values(ROWS)
        .filter((each) => each.head === head || each.head.endsWith(`:${head}`))
        .filter((each) => state === null || each.state === state);
      return { body: { items: matches, next: null } };
    }
    const listed = LISTED[query.get("state")][query.get("cursor") ?? ""];
    return listed === undefined ? problem(400, "Bad cursor.") : { body: listed };
  }
  if (path === `${REPO}/check-runs`) return { body: query.get("sha") === sha("b") ? CHECK_RUNS : [] };
  if (path === `${REPO}/ci/runs`) {
    return query.get("cursor") === null
      ? { body: { items: [ciRun(RUN, sha("b")), ciRun(OLD_RUN, sha("9"))], next: "r 2" } }
      : { body: { items: [ciRun("33333333-cccc", sha("9"))], next: "r3" } };
  }
  if (path === `${REPO}/ci/runs/${RUN}`) {
    return { body: { id: RUN, jobs: [{ key: "test (1)", name: "test", jobId: "job-1" }, { key: "lint", name: "lint", jobId: "job-2" }, { key: "later", name: "later", jobId: null }] } };
  }
  const log = /\/jobs\/([^/]+)\/logs$/.exec(path);
  if (log) {
    if (query.get("from") === "1" && query.get("to") === "1") {
      return { headers: { "x-log-steps": '[{"lines":3},{"lines":4}]' }, body: "line 1\n" };
    }
    const from = Number(query.get("from"));
    const to = Number(query.get("to"));
    return { body: Array.from({ length: to - from + 1 }, (_, at) => `\u001b[31mline ${from + at}\u001b[0m\n`).join("") };
  }
  if (path === `${REPO}/labels`) return { body: LABELS };
  const contents = new RegExp(`^/repos/([^/]+/[^/]+)/contents/(.+)$`).exec(path);
  if (contents) {
    const [, repository, name] = contents;
    if (name === "logo.png") return { body: { binary: true, truncated: false, content: null } };
    return { body: { binary: false, truncated: false, content: `${repository}@${query.get("ref").slice(0, 7)}:${decodeURIComponent(name)}\n` } };
  }
  const timeline = new RegExp(`^${REPO}/issues/(\\d+)$`).exec(path);
  if (timeline) return PULLS[timeline[1]] === undefined ? problem(404, "No such pull request.") : { body: TIMELINE };
  const one = new RegExp(`^${REPO}/pulls/(\\d+)(?:/(\\w+))?$`).exec(path);
  if (one) {
    const [, id, what] = one;
    const found = PULLS[id];
    if (found === undefined) return problem(404, "No such pull request.");
    if (what === undefined) return { body: found };
    if (what === "files") return { body: FILES };
    if (what === "diff") return { body: { ...commits, truncated: false, patch: PATCH } };
    if (what === "commits") return { body: COMMITS };
    if (what === "comments") return { body: THREADS };
    if (what === "checks") return { body: id === "4" ? MERGE_CHECKS : { checks: [], upToDate: true, mayMerge: true } };
    if (what === "stack") return { body: id === "3" || id === "4" ? STACK : { members: [] } };
  }
  return problem(404, "Not recorded.");
};

const project = {
  id: "app",
  title: "app",
  workspaceRoot: "/work/app",
  repositoryIdentity: {
    canonicalKey: `${HOST}/acme/app`,
    locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://${HOST}/@acme/app.git` },
    provider: "tanstack-source",
    owner: "acme",
    name: "app",
    displayName: "acme/app",
  },
  scripts: [],
};

// ---- upstream over it ----

const SIGNED_IN = { SRC_TOKEN: "test-token" };
/** `src` is not installed: what has no variable has no login. */
const noCli = () =>
  Effect.fail({
    _tag: "VcsProcessSpawnError",
    cause: PlatformError.systemError({ _tag: "NotFound", module: "ChildProcess", method: "spawn" }),
  });

/**
 * The layers of one TanStack Source. `change` stands in for some of its
 * answers, `env` for the variables, `settings` for the server's; `git` is what
 * the checkout's git says.
 */
const upstreamLayers = ({ change, env = SIGNED_IN, git = {}, settings } = {}) => {
  let asked = [];
  const http = Layer.succeed(
    HttpClient.HttpClient,
    HttpClient.make((request, url) =>
      Effect.sync(() => {
        const sent = request.body._tag === "Uint8Array" ? JSON.parse(new TextDecoder().decode(request.body.body)) : undefined;
        const reply = change?.(url, request.method) ?? answer(url, request.method, sent);
        const body = typeof reply.body === "string" ? reply.body : JSON.stringify(reply.body);
        asked.push({
          method: request.method,
          url: url.href,
          authorization: request.headers.authorization ?? null,
          accept: request.headers.accept ?? null,
          ...(sent === undefined ? {} : { sent }),
          reply: { status: reply.status ?? 200, ...(reply.headers ? { headers: reply.headers } : {}), body },
        });
        return HttpClientResponse.fromWeb(request, new Response(reply.status === 204 ? null : body, { status: reply.status ?? 200, headers: reply.headers }));
      }),
    ),
  );
  const host = TestHost.layer({
    git,
    process: { run: noCli },
    settings: { ...Contracts.DEFAULT_SERVER_SETTINGS, ...settings },
  });
  const api = Api.layer.pipe(
    Layer.provideMerge(Credentials.layer),
    Layer.provideMerge(http),
    Layer.provideMerge(host),
    Layer.provide(Layer.succeed(HostProcess.Environment, env)),
    Layer.provide(Layer.succeed(HostProcess.WorkingDirectory, "/work/server")),
    Layer.provideMerge(NodeServices.layer),
    Layer.provideMerge(NodeCrypto.layerDigest),
  );
  return {
    api,
    taken: () => {
      const now = asked;
      asked = [];
      return now;
    },
  };
};

const plain = (value) => JSON.parse(JSON.stringify(value, (key, each) => (key === "cause" ? undefined : each)));
const outcome = (effect) =>
  effect.pipe(
    Effect.match({
      onSuccess: (ok) => ({ ok: ok === undefined ? null : plain(ok) }),
      onFailure: (error) => ({ error: plain(error) }),
    }),
  );
const said = (answered) =>
  answered.error ? (answered.error.detail ?? answered.error.requirement ?? answered.error.reason ?? answered.error._tag) : JSON.stringify(answered.ok).slice(0, 120);

const pages = (options) => {
  const layers = upstreamLayers(options);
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
      Layer.provide(layers.api),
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
      Layer.provide(Layer.mock(Viewed.PullRequestFilesViewedRepository)(options?.viewed ?? { list: () => Effect.succeed([]) })),
      Layer.provide(
        Layer.succeed(ReadCache.PullRequestReadCache, {
          get: (_key, lookup) => lookup,
          invalidate: () => Effect.void,
        }),
      ),
      Layer.provide(NodeCrypto.layerSecureRandom),
    ),
  );
  return {
    call: (method, input, options, waited = false) =>
      runtime.runPromise(
        Effect.gen(function* () {
          const pullRequests = yield* Service.PullRequestService;
          return yield* outcome(pullRequests[method](input, options)).pipe(
            Effect.provideService(RateLimit.Interactive, waited),
          );
        }),
      ),
    taken: layers.taken,
    dispose: () => runtime.dispose(),
  };
};

const reference = { provider: "tanstack-source", host: HOST, projectId: "app", repository: "acme/app", number: 4 };
const at = (number) => ({ ...reference, number });
const fresh = { bypassCache: true };
const contents = (changeType, oldPath, newPath = oldPath, more = {}) => ({
  method: "diffFileContents",
  input: { ...reference, changeType, oldPath, newPath, ...more },
});

const CASES = [
  // Before the detail, which upstream would answer the checks from.
  { name: "its checks", method: "checks", input: reference },
  { name: "its lines by kind", method: "changeBreakdown", input: reference },
  { name: "the open ones", method: "list", input: { state: "open" } },
  { name: "the merged ones", method: "list", input: { state: "merged" } },
  { name: "the closed ones", method: "list", input: { state: "closed" } },
  { name: "all of them", method: "list", input: { state: "all" } },
  { name: "a search", method: "list", input: { state: "open", query: ' say "more" ', filters: { author: "ada", draft: "hide", labels: [["bug"]] } } },
  { name: "drafts only, one label or another", method: "list", input: { state: "open", filters: { draft: "only", labels: [["bug", "docs"]] } } },
  { name: "two labels", method: "list", input: { state: "open", filters: { labels: [["bug"], ["docs"]] } } },
  { name: "mine", method: "list", input: { state: "open", involvement: "authored", filters: { author: "bob" } } },
  { name: "to review", method: "list", input: { state: "open", involvement: "reviewing", filters: { author: "@me" } } },
  { name: "one pull request", method: "detail", input: reference },
  { name: "the preview of one that was read", method: "preview", input: reference },
  { name: "a locked draft from a fork", method: "detail", input: at(3) },
  { name: "a merged one", method: "detail", input: at(5) },
  { name: "a closed one", method: "detail", input: at(6) },
  { name: "one synced from a fork", method: "detail", input: at(7) },
  { name: "a private one", method: "detail", input: at(8) },
  { name: "its conversation", method: "activity", input: reference },
  { name: "its stack", method: "stack", input: reference },
  { name: "one with no stack", method: "stack", input: at(5) },
  { name: "its changes", method: "diff", input: reference },
  { name: "the changes of a file", method: "diff", input: { ...reference, path: "src/a.ts" } },
  { name: "the changes of a file left out", method: "diff", input: { ...reference, path: "big.bin" } },
  { name: "the changes of a commit", method: "diff", input: { ...reference, commit: sha("b") } },
  { name: "a changed file", ...contents("change", "src/a.ts") },
  { name: "a renamed file", ...contents("rename-pure", "src/old b.ts", "src/b.ts") },
  { name: "a new file", ...contents("new", "src/a b#.ts") },
  { name: "a deleted file", ...contents("deleted", "src/a.ts") },
  { name: "a binary file", ...contents("new", "logo.png") },
  { name: "a file the diff left out", ...contents("new", "big.bin") },
  { name: "a file of a commit", ...contents("change", "src/a.ts", "src/a.ts", { commit: sha("b") }) },
  ...[3, 4, 5, 6, 7, 8].map((number) => ({ name: `the summary of ${number}`, method: "summary", input: at(number), options: fresh })),
  { name: "one that is not there", method: "detail", input: at(9) },
  { name: "the preview of one that is not there", method: "preview", input: at(9) },
  { name: "a repository that leaves the path", method: "detail", input: { ...reference, repository: "../app" } },
];

const status = (code, on, headers) => (url) =>
  on === undefined || url.pathname.endsWith(on)
    ? { status: code, body: { error: "No." }, ...(headers ? { headers } : {}) }
    : undefined;
const FAILING = [
  { name: "a refused token, the list", method: "list", input: { state: "open" }, change: status(401) },
  { name: "a refused token, one", method: "detail", input: reference, change: status(401) },
  { name: "no access", method: "detail", input: reference, change: status(403, "/pulls/4") },
  { name: "too many requests", method: "detail", input: reference, change: status(429, "/pulls/4", { "retry-after": "120" }) },
  { name: "a failure", method: "detail", input: reference, change: status(500, "/pulls/4") },
  { name: "an unreadable answer", method: "detail", input: reference, change: (url) => (url.pathname.endsWith("/pulls/4") ? { body: { number: 4 } } : undefined) },
  { name: "check runs refused", method: "detail", input: reference, change: status(403, "/check-runs") },
  { name: "check runs refused, the summary", method: "summary", input: reference, options: fresh, change: status(403, "/check-runs") },
  { name: "runs refused", method: "checks", input: reference, change: status(403, "/ci/runs") },
  { name: "the files, the stack and who is asked refused", method: "detail", input: reference, change: (url) => (/\/(files|stack|user)$/.test(url.pathname) ? { status: 403, body: {} } : undefined) },
  { name: "commits refused", method: "activity", input: reference, change: status(403, "/commits") },
  { name: "threads refused", method: "activity", input: reference, change: status(403, "/comments") },
  { name: "no diff", method: "diff", input: reference, change: (url) => (url.pathname.endsWith("/diff") ? { body: { ...commits, available: false, truncated: null, patch: null } } : undefined) },
  { name: "a cut diff", method: "diff", input: { ...reference, path: "src/c.ts" }, change: (url) => (url.pathname.endsWith("/diff") ? { body: { ...commits, truncated: true, patch: PATCH } } : undefined) },
  { name: "files of no commits", ...contents("change", "src/a.ts"), change: (url) => (url.pathname.endsWith("/files") ? { body: { ...FILES, headSha: null } } : undefined) },
  { name: "a redirect elsewhere", method: "detail", input: reference, change: (url) => (url.pathname.endsWith("/pulls/4") ? { status: 301, headers: { location: "https://elsewhere.example.test/api/v1/repos/acme/app/pulls/4" }, body: "" } : undefined) },
  { name: "a redirect out of the API", method: "detail", input: reference, change: (url) => (url.pathname.endsWith("/pulls/4") ? { status: 302, headers: { location: "/login" }, body: "" } : undefined) },
  { name: "no login, the list", method: "list", input: { state: "open" }, env: {} },
  { name: "no login, one", method: "detail", input: reference, env: {} },
  { name: "the host turned off", method: "detail", input: reference, settings: { sourceControlHosts: { "tanstack-source": { hosts: { [HOST]: { enabled: false } } } } } },
];

const recorded = [];
const record = (into, test, answered, asked) => {
  const { change: _change, env, settings, ...rest } = test;
  into.push({
    ...rest,
    ...(env ? { credentialed: false } : {}),
    ...(settings ? { turnedOff: true } : {}),
    answer: answered,
    asked,
  });
  console.log(test.name, said(answered));
};
const each = async (into, tests) => {
  for (const test of tests) {
    const own = pages(test);
    const answered = await own.call(test.method, test.input, test.options);
    record(into, test, answered, own.taken());
    await own.dispose();
  }
};

const upstream = pages();
for (const test of CASES) {
  record(recorded, test, await upstream.call(test.method, test.input, test.options), upstream.taken());
}
await upstream.dispose();
await each(recorded, FAILING);

// A list read two rows at a time, carried on with what the first read said.
const paged = [];
{
  const own = pages();
  let cursors;
  for (let page = 0; page < 4; page++) {
    const input = { state: "all", limit: 2, ...(cursors ? { cursors } : {}) };
    const answered = await own.call("list", input);
    record(paged, { name: `page ${page + 1}`, method: "list", input }, answered, own.taken());
    cursors = answered.ok?.nextCursors;
    if (!cursors || Object.keys(cursors).length === 0) break;
  }
  await own.dispose();
}

// What the pages write.
const writing = (name, method, more, options = {}) => ({ name, method, input: { ...reference, ...more }, ...options });
const review = (name, verdict, more, options) => writing(name, "submitReview", { verdict, body: "", comments: [], ...more }, options);
const run = (name, action, more, options) => writing(name, "runAction", { action, ...more }, options);
const failingWrite = (code, on) => (url, method) =>
  method !== "GET" && (on === undefined || url.pathname.endsWith(on)) ? { status: code, body: { message: "You may not." } } : undefined;
const words = 'Say "more" — à é\n\n`code`';
const ANSWERS = [
  writing("a comment", "comment", { body: words }),
  writing("an empty comment", "comment", { body: "  \n " }),
  writing("a comment with a refused token", "comment", { body: "a" }, { change: status(401) }),
  writing("a comment that is refused", "comment", { body: "a" }, { change: failingWrite(403) }),
  writing("a comment that fails", "comment", { body: "a" }, { change: failingWrite(500) }),
  writing("a comment when too much was asked", "comment", { body: "a" }, { change: failingWrite(429) }),
  writing("a comment redirected elsewhere", "comment", { body: "a" }, { change: (url, method) => (method !== "GET" ? { status: 307, headers: { location: "https://elsewhere.example.test/api/v1/c" }, body: "" } : undefined) }),
  writing("a comment on a locked one", "comment", { number: 3, body: "a" }),
  writing("a comment with no login", "comment", { body: "a" }, { env: {} }),
  writing("a reply", "replyToThread", { threadId: "201", body: words }),
  writing("an empty reply", "replyToThread", { threadId: "201", body: " " }),
  writing("a reply to a thread named oddly", "replyToThread", { threadId: "201/../2", body: "a" }),
  writing("a reply that is refused", "replyToThread", { threadId: "201", body: "a" }, { change: failingWrite(403) }),
  writing("resolve", "setThreadResolution", { threadId: "201", resolved: true }),
  writing("unresolve", "setThreadResolution", { threadId: "201", resolved: false }),
  writing("resolve a thread named oddly", "setThreadResolution", { threadId: "2/3?x", resolved: true }),
  writing("resolve that is gone", "setThreadResolution", { threadId: "201", resolved: true }, { change: failingWrite(404) }),
];
const answers = [];
await each(answers, ANSWERS);

const ACTING = [
  review("an approval", "approve"),
  review("an approval with a summary", "approve", { body: words }),
  review("changes asked for", "request-changes", { body: "Not yet." }),
  review("a review that only comments", "comment", { body: "  Seen. " }),
  review("a comment review with nothing said", "comment", { body: " " }),
  review("changes asked for with nothing said", "request-changes"),
  review("an approval of the head that was read", "approve", { expectedHeadSha: sha("b") }),
  review("an approval of a head that moved", "approve", { expectedHeadSha: sha("c") }),
  review("an approval of one's own", "approve", {}, { change: (url) => (url.pathname.endsWith("/user") ? { body: { username: "ADA" } } : undefined) }),
  review("comments on lines", "comment", {
    comments: [
      { path: "src/a.ts", body: "added", position: { kind: "added", newLine: 3 } },
      { path: "src/a.ts", body: "deleted", position: { kind: "deleted", oldLine: 4 } },
      { path: "src/a.ts", body: "left of context", position: { kind: "context", oldLine: 5, newLine: 6, side: "left" } },
      { path: "src/a.ts", body: "right of context", position: { kind: "context", oldLine: 5, newLine: 6, side: "right" } },
      { path: "src/a.ts", body: "a range", position: { kind: "added", newLine: 9 }, startPosition: { kind: "added", newLine: 3 } },
      { path: "src/a.ts", body: "a range over two sides", position: { kind: "added", newLine: 9 }, startPosition: { kind: "deleted", oldLine: 3 } },
      { path: "src/a.ts", body: "a range backwards", position: { kind: "added", newLine: 3 }, startPosition: { kind: "added", newLine: 9 } },
    ],
  }),
  run("merge", "merge"),
  run("squash and merge", "merge", { mergeMethod: "squash" }),
  run("rebase and merge", "merge", { mergeMethod: "rebase" }),
  run("merge of the head that was read", "merge", { expectedHeadSha: sha("b") }),
  run("merge of a head that moved", "merge", { expectedHeadSha: sha("c") }),
  run("merge of a merged one", "merge", { number: 5 }),
  run("merge of one that may", "merge", { number: 7 }),
  run("merge that conflicts", "merge", { number: 7 }, { change: failingWrite(409, "/merge") }),
  run("ready for review", "ready", { number: 3 }),
  run("back to draft", "draft"),
  run("close", "close"),
  run("reopen", "reopen", { number: 6 }),
  run("update the branch", "update-branch"),
  run("rebase the branch", "update-branch", { updateMethod: "rebase" }),
  run("update the branch that was read", "update-branch", { expectedHeadSha: sha("b") }),
  run("merge when ready", "enable-auto-merge"),
  run("squash when ready", "enable-auto-merge", { mergeMethod: "squash" }),
  run("no longer merge when ready", "disable-auto-merge", { number: 6 }),
  run("revert", "revert", { number: 5 }),
  run("delete the branch", "delete-branch"),
  run("approve workflows", "approve-workflows"),
  run("close that is refused", "close", {}, { change: failingWrite(403) }),
  writing("a new title", "update", { title: words }),
  writing("a new description", "update", { body: "" }),
  writing("both", "update", { title: "T", body: words }),
  writing("nothing to change", "update", {}),
  writing("a comment rewritten", "updateComment", { commentId: "101", kind: "issue-comment", body: words }),
  writing("a line comment rewritten", "updateComment", { commentId: "201", kind: "review-comment", body: "b" }),
  writing("a comment rewritten to nothing", "updateComment", { commentId: "101", kind: "issue-comment", body: " " }),
  writing("a comment named oddly", "updateComment", { commentId: "1/2", kind: "issue-comment", body: "b" }),
  writing("ask for a review", "requestReviewers", { reviewers: [{ id: "bob", kind: "user" }, { id: "eve", kind: "user" }], requested: true }),
  writing("ask no longer", "requestReviewers", { reviewers: [{ id: "bob", kind: "user" }], requested: false }),
  writing("who to ask", "reviewerCandidates", { query: "" }),
  writing("label choices", "labelCandidates", {}),
  writing("a label", "setLabels", { labels: ["bug", "needs docs"], applied: true }),
  writing("labels taken off", "setLabels", { labels: ["needs docs", "a/b"], applied: false }),
  writing("a reaction", "setReaction", { content: "heart", reacted: true }),
];
const acting = [];
await each(acting, ACTING);

// The logs of checks and running their runs again, which the agents' tools ask.
const RUNS = [
  { name: "the logs of what failed", method: "checkLogs", input: { ...reference, tailLines: 3 } },
  { name: "the whole log", method: "checkLogs", input: { ...reference, check: "CI/test", tailLines: 200 } },
  { name: "the log of one elsewhere", method: "checkLogs", input: { ...reference, check: "vercel", tailLines: 20 } },
  { name: "a log that is refused", method: "checkLogs", input: { ...reference, check: "CI/test", tailLines: 20 }, change: (url) => (url.pathname.endsWith("/logs") ? { status: 404, body: {} } : undefined) },
  { name: "a log the token may not ask for", method: "checkLogs", input: { ...reference, check: "CI/test", tailLines: 20 }, change: status(401, "/logs") },
  { name: "what failed runs again", method: "rerunChecks", input: reference },
  { name: "one elsewhere does not run again", method: "rerunChecks", input: { ...reference, check: "vercel" } },
  { name: "running is refused", method: "rerunChecks", input: reference, change: failingWrite(403, "/rerun") },
  { name: "too many requests to run", method: "rerunChecks", input: reference, change: failingWrite(429, "/rerun") },
];
const runs = [];
await each(runs, RUNS);

// The branch's pull request, one by name, a checkout and the repository.
const branches = [];
const gitOutput = (stdout) => ({ exitCode: 0, stdout, stderr: "", stdoutTruncated: false, stderrTruncated: false });
const checkoutGit = (ran, { held = [], config = {}, ancestor = true } = {}) => {
  const note = (method, input, result) =>
    Effect.suspend(() => {
      const { cwd: _cwd, operation: _operation, ...rest } = typeof input === "object" ? input : { input };
      ran.push([method, rest]);
      return result;
    });
  const done = (result) => Effect.succeed(result);
  return {
    execute: (input) =>
      note(
        "execute",
        input,
        input.args[0] === "merge-base" && !ancestor
          ? Effect.fail({ _tag: "VcsProcessExitError" })
          : done(gitOutput("")),
      ),
    readConfigValue: (_cwd, key) => note("readConfigValue", { key }, done(config[key] ?? null)),
    writeConfigValue: (input) => note("writeConfigValue", input, done(undefined)),
    resolvePrimaryRemoteName: () => note("resolvePrimaryRemoteName", {}, done("origin")),
    ensureRemote: (input) => note("ensureRemote", input, done(input.preferredName)),
    fetchRemoteBranch: (input) => note("fetchRemoteBranch", input, done(undefined)),
    fetchRemoteTrackingBranch: (input) => note("fetchRemoteTrackingBranch", input, done(undefined)),
    setBranchUpstream: (input) => note("setBranchUpstream", input, done(undefined)),
    createBranch: (input) => note("createBranch", input, done(undefined)),
    switchRef: (input) => note("switchRef", input, done({ refName: input.refName })),
    listLocalBranchNames: () => note("listLocalBranchNames", {}, done(held)),
  };
};
const scratch = mkdtempSync(join(tmpdir(), "talia-record-"));
const bodyFile = join(scratch, "body.md");
writeFileSync(bodyFile, "What it does.\n");
const context = (path) => ({ provider: { kind: "tanstack-source", name: "TanStack Source", baseUrl: `https://${HOST}` }, remoteName: "origin", remoteUrl: `https://${HOST}/${path}.git` });
const ours = context("@acme/app");
const asks = (name, method, input, options = {}) => ({ name, method, input: { context: ours, ...input }, ...options });
const opening = { title: "Add it", headSelector: "feature/4", baseRefName: "main", bodyFile };
const ASKED_OF_A_REPOSITORY = [
  asks("the open one of a branch", "listChangeRequests", { headSelector: "feature/4", state: "open", limit: 100 }),
  asks("any of a branch", "listChangeRequests", { headSelector: "acme:feature/5", state: "all", limit: 100 }),
  asks("a fork's branch", "listChangeRequests", { headSelector: "fork-owner:feature/3", state: "all" }),
  asks("another's branch of that name", "listChangeRequests", { headSelector: "somebody:feature/3", state: "all" }),
  asks("from the private companion", "listChangeRequests", { context: context("@acme/app.private"), headSelector: "feature/8", state: "open" }),
  asks("a number", "getChangeRequest", { reference: "#4" }),
  asks("an address", "getChangeRequest", { reference: `https://${HOST}/@acme/app/pull/5/files` }),
  asks("a fork's", "getChangeRequest", { reference: "3" }),
  asks("a synced one", "getChangeRequest", { reference: "7" }),
  asks("a missing number", "getChangeRequest", { reference: "9" }),
  asks("no number", "getChangeRequest", { reference: "main" }),
  asks("number nought", "getChangeRequest", { reference: "0" }),
  asks("check out a branch of the repository", "checkoutChangeRequest", { reference: "4" }, { git: { held: ["main"] } }),
  asks("check out one already held", "checkoutChangeRequest", { reference: "4" }, { git: { held: ["main", "feature/4"] } }),
  asks("check out anew", "checkoutChangeRequest", { reference: "4", force: true }, { git: { held: ["main", "feature/4"] } }),
  asks("check out a fork's", "checkoutChangeRequest", { reference: "3" }, { git: { held: ["main"] } }),
  asks("check out a synced one again", "checkoutChangeRequest", { reference: "7" }, { git: { held: ["main", "pr-7"], config: { "branch.pr-7.t3TanstackSourcePull": "acme/app#7" } } }),
  asks("a branch of that name with commits of its own", "checkoutChangeRequest", { reference: "7" }, { git: { held: ["pr-7"], config: { "branch.pr-7.t3TanstackSourcePull": "acme/app#7" }, ancestor: false } }),
  asks("a branch of that name made by hand", "checkoutChangeRequest", { reference: "7" }, { git: { held: ["pr-7"] } }),
  asks("a branch of that name replaced", "checkoutChangeRequest", { reference: "7", force: true }, { git: { held: ["pr-7"] } }),
  asks("check out a private one", "checkoutChangeRequest", { reference: "8" }, { git: { held: ["main"] } }),
  asks("check out from the private companion", "checkoutChangeRequest", { context: context("@acme/app.private"), reference: "4" }, { git: { held: [] } }),
  asks("check out by address in another checkout", "checkoutChangeRequest", { context: context("@acme/other"), reference: `https://${HOST}/@acme/app/pull/4` }, { git: { held: [] } }),
  asks("open one", "createChangeRequest", opening),
  asks("open a draft into another branch, private", "createChangeRequest", { ...opening, draft: true, private: true, target: { refName: "next" }, headSelector: "acme:feature/4", source: { owner: "acme", repository: "acme/app.private" } }),
  asks("open one from a fork", "createChangeRequest", { ...opening, headSelector: "fork-owner:feature/3" }),
  asks("open one that is refused", "createChangeRequest", opening, { change: failingWrite(422) }),
  asks("the private companion", "privateChangeRequestRemote", {}),
  asks("where to clone from", "getRepositoryCloneUrls", { repository: "@acme/app" }),
  asks("where to clone from, by address", "getRepositoryCloneUrls", { repository: `https://${HOST}/acme/app.git` }),
  asks("where to clone from, no name", "getRepositoryCloneUrls", { repository: "app" }),
  asks("the default branch", "getDefaultBranch", {}),
  asks("a new private repository", "createRepository", { repository: "acme/new", visibility: "private" }),
  asks("a new public repository", "createRepository", { repository: " @acme/new.git/ ", visibility: "public" }),
  asks("a new repository without an owner", "createRepository", { repository: "new", visibility: "private" }),
  asks("a new repository that leaves the path", "createRepository", { repository: "acme/..", visibility: "private" }),
  asks("a new repository that is there", "createRepository", { repository: "acme/app", visibility: "private" }, { change: failingWrite(422) }),
  asks("a new repository with no login", "createRepository", { repository: "acme/new", visibility: "private" }, { env: {} }),
];
for (const test of ASKED_OF_A_REPOSITORY) {
  const ran = [];
  const layers = upstreamLayers({ git: checkoutGit(ran, test.git), change: test.change, ...(test.env ? { env: test.env } : {}) });
  const runtime = ManagedRuntime.make(layers.api);
  const answered = await runtime.runPromise(
    Effect.gen(function* () {
      const forge = yield* Forge.make;
      return yield* outcome(forge[test.method]({ cwd: "/work/app", ...test.input }));
    }),
  );
  await runtime.dispose();
  const { change: _change, env, ...rest } = test;
  if (rest.input.bodyFile) rest.input = { ...rest.input, bodyFile: "body.md" };
  branches.push({ ...rest, ...(env ? { credentialed: false } : {}), answer: answered, asked: layers.taken(), git_ran: ran });
  console.log(test.name, said(answered));
}
rmSync(scratch, { recursive: true, force: true });

writeExpected("tanstack", { pages: recorded, paged, answers, acting, runs, branches });
