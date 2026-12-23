// What upstream asks Bitbucket and answers for a project there: the pages
// (`PullRequestService` over the Bitbucket provider), and the branch's pull
// request, one by name and a checkout (`BitbucketApi`). Projects, accounts and
// answers are invented; every request is answered by the script.

import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect, Layer, ManagedRuntime, Option, RateLimit } from "./harness.mjs";
import { file, pkg, writeExpected } from "./lib.mjs";

const PubSub = await pkg("effect/PubSub");
const ConfigProvider = await pkg("effect/ConfigProvider");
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
const bitbucket = "packages/source-control-bitbucket/src/server";
const Provider = await file(`${bitbucket}/BitbucketPullRequestProvider.ts`);
const PullApi = await file(`${bitbucket}/BitbucketPullRequestApi.ts`);
const Api = await file(`${bitbucket}/BitbucketApi.ts`);
const Forge = await file(`${bitbucket}/BitbucketSourceControlProvider.ts`);
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");

export const API = "https://api.bitbucket.org/2.0";
const REPO = "/repositories/acme/web";
const sha = (digit) => digit.repeat(40);
const user = (nickname) => ({
  nickname,
  display_name: `${nickname} Person`,
  account_id: `id-${nickname}`,
  uuid: `{uuid-${nickname}}`,
  links: { avatar: { href: `https://example.test/${nickname}.png` } },
});
const branch = (name, hash, repository = "acme/web") => ({
  branch: { name },
  commit: { hash },
  repository: { full_name: repository },
});
const pull = (id, over = {}) => ({
  id,
  title: `Change ${id}`,
  description: `What change ${id} does.`,
  state: "OPEN",
  draft: false,
  author: user("author-one"),
  source: branch(`feature/${id}`, sha("b")),
  destination: branch("main", sha("a")),
  created_on: "2026-01-01T00:00:00.000000+00:00",
  updated_on: `2026-01-02T00:00:0${id}.000000+00:00`,
  closed_on: null,
  reviewers: [],
  participants: [],
  links: { html: { href: `https://bitbucket.org/acme/web/pull-requests/${id}` } },
  ...over,
});
const PULLS = {
  3: pull(3, { draft: true, source: branch("feature/3", sha("c"), "fork-owner/web") }),
  4: pull(4, {
    reviewers: [user("octo"), user("author-two")],
    participants: [
      { user: user("author-two"), role: "REVIEWER", approved: true, state: "approved", participated_on: "2026-01-01T13:00:00.000000+00:00" },
      { user: user("octo"), role: "REVIEWER", approved: false, state: null, participated_on: "2026-01-01T14:00:00.000000+00:00" },
    ],
  }),
  5: pull(5, { state: "MERGED", closed_on: "2026-01-03T00:00:00.000000+00:00" }),
  6: pull(6, { state: "DECLINED", closed_on: "2026-01-03T00:00:00.000000+00:00" }),
  7: pull(7, { state: "SUPERSEDED", closed_on: "2026-01-03T00:00:00.000000+00:00" }),
};
const DIFF = "diff --git a/src/a.ts b/src/a.ts\nindex 1111111..2222222 100644\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-one\n+two\n";
const comment = (id, over) => ({
  id,
  content: { raw: `Comment ${id}.` },
  user: user("author-two"),
  created_on: `2026-01-01T12:00:${String(id).padStart(2, "0")}.000000+00:00`,
  deleted: false,
  pending: false,
  links: { html: { href: `https://bitbucket.org/acme/web/pull-requests/4/_/diff#comment-${id}` } },
  ...over,
});
const COMMENTS = [
  comment(1, {}),
  comment(2, { inline: { path: "src/a.ts", from: null, to: 1, outdated: false } }),
  comment(3, { parent: { id: 2 }, user: user("octo") }),
  comment(4, { inline: { path: "src/a.ts", from: 3, to: null, outdated: true }, resolution: { type: "comment_resolution" } }),
  comment(5, { deleted: true }),
  comment(6, { pending: true }),
  comment(7, { content: { raw: "" } }),
];
const COMMITS = [
  { hash: sha("b"), message: "The second change\n\nwith a body", date: "2026-01-01T11:00:00+00:00", author: { raw: "Author One <one@example.test>", user: user("author-one") } },
  { hash: sha("9"), message: "The first change", date: "2026-01-01T10:00:00+00:00", author: { raw: "Somebody <s@example.test>" } },
  { hash: sha("8"), message: "No date" },
];
const STATUSES = [
  { key: "build", name: "Build", state: "SUCCESSFUL", url: "https://ci.example.test/1", description: "Built", commit: { hash: sha("b") } },
  { key: "lint", name: null, state: "INPROGRESS", url: "https://ci.example.test/2", commit: { hash: sha("b") } },
  { key: "old", name: "Deploy", state: "STOPPED", url: null, commit: null },
];

/** What Bitbucket answers a change with: it takes every one. */
const written = (method, path) => {
  if (method === "DELETE") return { status: 204, body: "" };
  if (path === `${REPO}/pullrequests`) return { status: 201, body: PULLS[4] };
  if (path.endsWith("/merge")) return { body: { ...PULLS[4], state: "MERGED" } };
  if (path.endsWith("/decline")) return { body: { ...PULLS[4], state: "DECLINED" } };
  return { body: {} };
};

/** What Bitbucket holds, by path and query. */
const answer = (url, method) => {
  const path = url.pathname.slice("/2.0".length);
  const query = url.searchParams;
  if (method !== "GET") return written(method, path);
  if (path === "/user") return { body: { nickname: "octo", display_name: "Octo Person", account_id: "id-octo" } };
  if (path === "/user/workspaces/acme/permissions/repositories") return { body: { values: [{ permission: "write" }] } };
  if (path === REPO) {
    return { body: { full_name: "acme/web", mainbranch: { name: "main" }, links: { html: { href: "https://bitbucket.org/acme/web" }, clone: [{ name: "https", href: "https://bitbucket.org/acme/web.git" }, { name: "ssh", href: "git@bitbucket.org:acme/web.git" }] } } };
  }
  if (path === "/repositories/fork-owner/web") {
    return { body: { full_name: "fork-owner/web", links: { html: { href: "https://bitbucket.org/fork-owner/web" }, clone: [{ name: "https", href: "https://octo@bitbucket.org/fork-owner/web.git" }, { name: "ssh", href: "git@bitbucket.org:fork-owner/web.git" }] } } };
  }
  if (path === `${REPO}/pullrequests`) {
    const states = query.getAll("state");
    const wanted = (each) => states.length === 0 || states.includes(each.state);
    const q = query.get("q") ?? "";
    const head = /source\.branch\.name = "([^"]*)"/.exec(q)?.[1];
    const listed = [PULLS[4], PULLS[3], PULLS[7], PULLS[6], PULLS[5]].filter(wanted).filter((each) => head === undefined || each.source.branch.name === head);
    // The first page of the open ones says where the second is.
    if (head === undefined && q === "" && states.join() === "OPEN") {
      return query.get("page") === "2"
        ? { body: { values: listed.slice(1) } }
        : { body: { values: listed.slice(0, 1), next: `${API}${REPO}/pullrequests?state=OPEN&page=2` } };
    }
    return { body: { values: listed } };
  }
  const commit = new RegExp(`^${REPO}/diff/([0-9a-f]{40})$`).exec(path);
  if (commit) return { body: DIFF.replace("+two", "+from a commit") };
  const one = new RegExp(`^${REPO}/pullrequests/(\\d+)(?:/(\\w+))?$`).exec(path);
  if (one) {
    const [, id, what] = one;
    const found = PULLS[id];
    if (found === undefined) return { status: 404, body: { type: "error", error: { message: "Not found" } } };
    if (what === undefined) return { body: found };
    if (what === "diffstat") return { body: { values: [{ status: "modified", lines_added: 2, lines_removed: 1, new: { path: "src/a.ts" }, old: { path: "src/a.ts" } }, { status: "added", lines_added: 3, lines_removed: null, new: { path: "src/b.ts" }, old: null }] } };
    if (what === "conflicts") return { body: { values: id === "3" ? [{ path: "src/a.ts", scenario: "conflict" }] : [] } };
    if (what === "statuses") return { body: { values: STATUSES } };
    if (what === "comments") return { body: { values: COMMENTS } };
    if (what === "commits") return { body: { values: COMMITS } };
    if (what === "diff") return { body: DIFF };
  }
  return { status: 404, body: { type: "error", error: { message: "Not recorded" } } };
};

const project = {
  id: "app",
  title: "app",
  workspaceRoot: "/work/app",
  repositoryIdentity: {
    canonicalKey: "bitbucket.org/acme/web",
    locator: { source: "git-remote", remoteName: "origin", remoteUrl: "git@bitbucket.org:acme/web.git" },
    provider: "bitbucket",
    owner: "acme",
    name: "web",
    displayName: "acme/web",
  },
  scripts: [],
};

/**
 * The layers of one Bitbucket. `change` stands in for some of its answers,
 * `env` for the variables; `git` is what the checkout's git says.
 */
const upstreamLayers = ({ change, env = { T3CODE_BITBUCKET_ACCESS_TOKEN: "test-token" }, git = {} } = {}) => {
  let asked = [];
  const http = Layer.succeed(
    HttpClient.HttpClient,
    HttpClient.make((request, url) =>
      Effect.sync(() => {
        const reply = change?.(url, request.method) ?? answer(url, request.method);
        const body = typeof reply.body === "string" ? reply.body : JSON.stringify(reply.body);
        asked.push({
          method: request.method,
          url: url.href,
          authorization: request.headers.authorization ?? null,
          ...(request.body._tag === "Uint8Array"
            ? { contentType: request.body.contentType, sent: new TextDecoder().decode(request.body.body) }
            : {}),
          reply: { status: reply.status ?? 200, ...(reply.headers ? { headers: reply.headers } : {}), body },
        });
        return HttpClientResponse.fromWeb(request, new Response(reply.status === 204 ? null : body, { status: reply.status ?? 200, headers: reply.headers }));
      }),
    ),
  );
  const api = Api.layer.pipe(
    Layer.provide(RateLimit.layer),
    Layer.provide(http),
    Layer.provideMerge(TestHost.layer({ git })),
    Layer.provide(NodeServices.layer),
    Layer.provideMerge(ConfigProvider.layer(ConfigProvider.fromEnv({ env }))),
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

const outcome = (effect) =>
  effect.pipe(
    Effect.match({
      onSuccess: (ok) => ({ ok: ok === undefined ? null : JSON.parse(JSON.stringify(ok)) }),
      onFailure: (error) => ({ error: JSON.parse(JSON.stringify(error)) }),
    }),
  );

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
      Layer.provide(PullApi.layer),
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
    // `waited` for what a person waits for, which the pause does not hold back.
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

const reference = { provider: "bitbucket", host: "bitbucket.org", projectId: "app", repository: "acme/web", number: 4 };
const at = (number) => ({ ...reference, number });
const fresh = { bypassCache: true };
const CASES = [
  // Before the detail, which upstream would answer the checks from.
  { name: "its checks", method: "checks", input: reference },
  { name: "its lines by kind", method: "changeBreakdown", input: reference },
  { name: "the open ones", method: "list", input: { state: "open" } },
  { name: "the merged ones", method: "list", input: { state: "merged" } },
  { name: "the closed ones", method: "list", input: { state: "closed" } },
  { name: "all of them", method: "list", input: { state: "all" } },
  { name: "a search", method: "list", input: { state: "open", query: 'say "more"', filters: { author: "author-one", draft: "hide" } } },
  { name: "mine", method: "list", input: { state: "open", involvement: "authored" } },
  { name: "to review", method: "list", input: { state: "open", involvement: "reviewing" } },
  { name: "one pull request", method: "detail", input: reference },
  { name: "the preview of one that was read", method: "preview", input: reference },
  { name: "a draft from a fork with conflicts", method: "detail", input: at(3) },
  { name: "a merged one", method: "detail", input: at(5) },
  { name: "a declined one", method: "detail", input: at(6) },
  { name: "its conversation", method: "activity", input: reference },
  { name: "its changes", method: "diff", input: reference },
  { name: "the changes of a commit", method: "diff", input: { ...reference, commit: sha("b") } },
  ...[3, 4, 5, 6].map((number) => ({ name: `the summary of ${number}`, method: "summary", input: at(number), options: fresh })),
  { name: "one that is not there", method: "detail", input: at(9) },
  { name: "the preview of one that is not there", method: "preview", input: at(9) },
];
const status = (code, on) => (url) => (on === undefined || url.pathname.endsWith(on) ? { status: code, body: { type: "error" } } : undefined);
const FAILING = [
  { name: "a refused token, the list", method: "list", input: { state: "open" }, change: status(401) },
  { name: "a refused token, one", method: "detail", input: reference, change: status(401) },
  { name: "no access to the repository", method: "detail", input: reference, change: status(403, "/pullrequests/4") },
  { name: "statuses refused", method: "detail", input: reference, change: status(403, "/statuses") },
  { name: "statuses refused, its checks", method: "checks", input: reference, change: status(403, "/statuses") },
  { name: "statuses refused, the summary", method: "summary", input: reference, options: fresh, change: status(403, "/statuses") },
  { name: "only reading", method: "detail", input: reference, change: (url) => (url.pathname.endsWith("/permissions/repositories") ? { body: { values: [{ permission: "read" }] } } : undefined) },
  { name: "comments and commits refused", method: "activity", input: reference, change: (url) => (/\/(comments|commits)$/.test(url.pathname) ? { status: 403, body: { type: "error" } } : undefined) },
  { name: "too many requests", method: "detail", input: reference, change: status(429) },
  { name: "a next page elsewhere", method: "list", input: { state: "open" }, change: (url) => (url.pathname.endsWith("/pullrequests") ? { body: { values: [PULLS[4]], next: "https://elsewhere.example.test/2.0/next" } } : undefined) },
  { name: "a redirect elsewhere", method: "detail", input: reference, change: (url) => (url.pathname.endsWith("/pullrequests/4") ? { status: 302, headers: { location: "https://elsewhere.example.test/4" }, body: "" } : undefined) },
  { name: "no token, the list", method: "list", input: { state: "open" }, env: {}, change: status(401) },
  { name: "no token, one", method: "detail", input: reference, env: {}, change: status(401) },
  { name: "the preview of one not read", method: "preview", input: at(3) },
  { name: "no access, the preview", method: "preview", input: reference, change: status(403, "/pullrequests/4") },
  { name: "no token, the preview", method: "preview", input: reference, env: {}, change: status(401) },
];

// After a 429, what is asked and what is not, in one server's memory.
const after = (suffix, headers) => (url) =>
  url.pathname.endsWith(suffix) ? { status: 429, body: { type: "error" }, ...(headers ? { headers } : {}) } : undefined;
const preview = (number) => ({ method: "preview", input: at(number) });
const LIMITED = [
  {
    name: "a pause after a 429",
    change: after("/pullrequests/3", { "retry-after": "120" }),
    steps: [
      preview(3),
      preview(4),
      { method: "diff", input: reference },
      { method: "list", input: { state: "open" } },
      { method: "summary", input: at(5), options: fresh },
      { method: "detail", input: reference, waited: true },
      preview(5),
      { method: "comment", input: { ...reference, body: "Still here." } },
    ],
  },
  {
    name: "a list that is refused",
    change: after("/acme/web/pullrequests", { "retry-after": "120" }),
    steps: [{ method: "list", input: { state: "open" } }, { method: "list", input: { state: "merged" } }],
  },
  { name: "a 429 that named no time", change: after("/pullrequests/3"), steps: [preview(3), preview(4)] },
  { name: "a 429 without a token", env: {}, change: after("/pullrequests/3", { "retry-after": "120" }), steps: [preview(3), preview(4)] },
];

const recorded = [];
const record = (test, said, asked) => {
  recorded.push({ name: test.name, method: test.method, input: test.input, answer: said, asked });
  console.log(test.name, said.error ? JSON.stringify(said.error).slice(0, 200) : "ok");
};

const upstream = pages();
for (const test of CASES) {
  record(test, await upstream.call(test.method, test.input, test.options), upstream.taken());
}
await upstream.dispose();
for (const test of FAILING) {
  const failing = pages({ change: test.change, ...(test.env ? { env: test.env } : {}) });
  record(test, await failing.call(test.method, test.input, test.options), failing.taken());
  await failing.dispose();
}

// The branch's pull request, one by name, and a checkout.
const branches = [];
const gitOutput = (stdout) => ({ exitCode: 0, stdout, stderr: "", stdoutTruncated: false, stderrTruncated: false });
const remotes = {
  remotes: [{ name: "origin", url: "git@bitbucket.org:acme/web.git", pushUrl: Option.none(), isPrimary: true }],
};
const checkoutGit = (ran, held) => {
  const note = (method, input, result) =>
    Effect.sync(() => {
      const { cwd: _cwd, operation: _operation, ...rest } = typeof input === "object" ? input : { input };
      ran.push([method, rest]);
      return result;
    });
  return {
    execute: (input) => note("execute", input, gitOutput("git@bitbucket.org:acme/web.git\n")),
    readConfigValue: (_cwd, key) => note("readConfigValue", { key }, "git@bitbucket.org:acme/web.git"),
    resolvePrimaryRemoteName: () => note("resolvePrimaryRemoteName", {}, "origin"),
    ensureRemote: (input) => note("ensureRemote", input, input.preferredName),
    fetchRemoteBranch: (input) => note("fetchRemoteBranch", input),
    fetchRemoteTrackingBranch: (input) => note("fetchRemoteTrackingBranch", input),
    setBranchUpstream: (input) => note("setBranchUpstream", input),
    switchRef: (input) => note("switchRef", input, { refName: input.refName }),
    listLocalBranchNames: () => note("listLocalBranchNames", {}, held),
    remotes: () => Effect.succeed(Effect.succeed(remotes)),
  };
};
const ASKED_OF_A_BRANCH = [
  { name: "the open one of a branch", method: "listPullRequests", input: { headSelector: "feature/4", state: "open", limit: 100 } },
  { name: "any of a branch", method: "listPullRequests", input: { headSelector: "acme:feature/5", state: "all", limit: 100 } },
  { name: "a number", method: "getPullRequest", input: { reference: "#4" } },
  { name: "an address", method: "getPullRequest", input: { reference: "https://bitbucket.org/acme/web/pull-requests/5/overview" } },
  { name: "a missing number", method: "getPullRequest", input: { reference: "9" } },
  { name: "check out a branch of the repository", method: "checkoutPullRequest", input: { reference: "4" }, held: ["main"] },
  { name: "check out one already held", method: "checkoutPullRequest", input: { reference: "4" }, held: ["main", "feature/4"] },
  { name: "check out a fork's", method: "checkoutPullRequest", input: { reference: "3" }, held: ["main"] },
];
for (const test of ASKED_OF_A_BRANCH) {
  const ran = [];
  const layers = upstreamLayers({ git: checkoutGit(ran, test.held ?? []) });
  const runtime = ManagedRuntime.make(layers.api);
  const said = await runtime.runPromise(
    Effect.gen(function* () {
      const api = yield* Api.BitbucketApi;
      return yield* outcome(api[test.method]({ cwd: "/work/app", ...test.input }));
    }),
  );
  await runtime.dispose();
  branches.push({ ...test, answer: said, asked: layers.taken(), git: ran });
  console.log(test.name, said.error ? JSON.stringify(said.error).slice(0, 200) : "ok");
}

// What the pages write. Bitbucket takes every change unless the case says
// otherwise, and each case starts with nothing held.
const failingPost = (code, on, headers) => (url, method) =>
  method !== "GET" && (on === undefined || url.pathname.endsWith(on))
    ? { status: code, body: { type: "error", error: { message: "No" } }, ...(headers ? { headers } : {}) }
    : undefined;
const permission = (reply) => (url) => (url.pathname.endsWith("/permissions/repositories") ? reply : undefined);
const reading = permission({ body: { values: [{ permission: "read" }] } });
const said_ = 'Say "more" — à é\n\n`code`';
const writing = (name, method, more, options = {}) => ({ name, method, input: { ...reference, ...more }, ...options });
const review = (name, verdict, more, options) => writing(name, "submitReview", { verdict, body: "", comments: [], ...more }, options);
const run = (name, action, more, options) => writing(name, "runAction", { action, ...more }, options);
// Two pages of a workspace; the first says where the second is.
const members = (url) => {
  if (!url.pathname.endsWith("/members")) return undefined;
  const listed = (...names) => names.map((name) => ({ user: user(name) }));
  return url.searchParams.get("page") === "2"
    ? { body: { values: [...listed("newcomer"), { user: { display_name: "No Uuid" } }] } }
    : { body: { values: listed("author-one", "author-two", "octo"), next: `${API}/workspaces/acme/members?pagelen=50&page=2` } };
};
const WRITES = [
  writing("a comment", "comment", { body: said_ }),
  writing("an empty comment", "comment", { body: "  \n " }),
  writing("a comment with a refused token", "comment", { body: "a" }, { change: status(401) }),
  writing("a comment the token may not write", "comment", { body: "a" }, { change: failingPost(403) }),
  writing("a comment that fails", "comment", { body: "a" }, { change: failingPost(500) }),
  writing("a comment when too much was asked", "comment", { body: "a" }, { change: failingPost(429) }),
  writing("a comment redirected elsewhere", "comment", { body: "a" }, { change: failingPost(307, "/comments", { location: "https://elsewhere.example.test/2.0/c" }) }),
  writing("a comment where permissions are not told", "comment", { body: "a" }, { change: permission({ status: 410, body: {} }) }),
  writing("a comment where permissions cannot be read", "comment", { body: "a" }, { change: permission({ status: 500, body: {} }) }),
  writing("a comment with no token", "comment", { body: "a" }, { env: {}, change: status(401) }),
  review("an approval", "approve"),
  review("an approval with a summary", "approve", { body: said_ }),
  review("changes asked for", "request-changes", { body: "Not yet." }),
  review("a review that only comments", "comment", { body: "  Seen. " }),
  review("a comment review with nothing said", "comment", { body: " " }),
  review("changes asked for with nothing said", "request-changes"),
  review("an approval of the head that was read", "approve", { expectedHeadSha: sha("b") }),
  review("an approval of a head that moved", "approve", { expectedHeadSha: sha("c") }),
  review("an approval whose summary fails", "approve", { body: "a" }, { change: failingPost(500, "/comments") }),
  review("an approval that is refused", "approve", {}, { change: failingPost(400, "/approve") }),
  run("merge", "merge"),
  run("squash and merge", "merge", { mergeMethod: "squash" }),
  run("rebase and merge", "merge", { mergeMethod: "rebase" }),
  run("a merge commit", "merge", { mergeMethod: "merge" }),
  run("merge of the head that was read", "merge", { expectedHeadSha: sha("b") }),
  run("merge of a head that moved", "merge", { expectedHeadSha: sha("c") }),
  run("merge with only reading", "merge", {}, { change: reading }),
  run("merge that conflicts", "merge", {}, { change: failingPost(400, "/merge") }),
  run("merge that runs long", "merge", {}, { change: (url, method) => (url.pathname.endsWith("/merge") ? { status: 202, body: "" } : undefined) }),
  run("merge that is gone", "merge", {}, { change: failingPost(404, "/merge") }),
  run("decline", "close"),
  run("decline with only reading", "close", {}, { change: reading }),
  run("ready for review", "ready"),
  run("reopen", "reopen"),
  run("delete the branch", "delete-branch"),
  run("merge of a stack", "merge", { stackNumber: 1, expectedStackHeads: [] }),
  run("merge after an update", "merge", { updateMethod: "rebase" }),
  review("comments on lines", "comment", {
    comments: [
      { path: "src/a.ts", body: "added", position: { kind: "added", newLine: 3 } },
      { path: "src/a.ts", body: "deleted", position: { kind: "deleted", oldLine: 4 } },
      { path: "src/a.ts", body: "left of context", position: { kind: "context", oldLine: 5, newLine: 6, side: "left" } },
      { path: "src/b c.ts", body: said_, position: { kind: "context", oldLine: 5, newLine: 6, side: "right" } },
    ],
  }),
  review("an approval with comments and a summary", "approve", { body: "Good.", comments: [{ path: "src/a.ts", body: "nit", position: { kind: "added", newLine: 3 } }] }),
  review("an approval whose line comment fails", "approve", { body: "Good.", comments: [{ path: "src/a.ts", body: "nit", position: { kind: "added", newLine: 3 } }] }, { change: failingPost(400, "/comments") }),
  writing("a reply", "replyToThread", { threadId: "2", body: said_ }),
  writing("an empty reply", "replyToThread", { threadId: "2", body: " " }),
  writing("a reply that is refused", "replyToThread", { threadId: "2", body: "a" }, { change: failingPost(403) }),
  writing("resolve", "setThreadResolution", { threadId: "2", resolved: true }),
  writing("unresolve", "setThreadResolution", { threadId: "2", resolved: false }),
  writing("resolve a thread named oddly", "setThreadResolution", { threadId: "2/3?x", resolved: true }),
  writing("resolve that is gone", "setThreadResolution", { threadId: "2", resolved: true }, { change: failingPost(404) }),
  writing("a new title", "update", { title: said_ }),
  writing("a new description", "update", { body: "" }),
  writing("both", "update", { title: "T", body: said_ }),
  writing("nothing to change", "update", {}),
  writing("maintainer edits", "update", { title: "T", maintainerCanModify: true }),
  writing("a title that is refused", "update", { title: "T" }, { change: failingPost(403) }),
  writing("a comment rewritten", "updateComment", { commentId: "1", kind: "issue-comment", body: said_ }),
  writing("a line comment rewritten", "updateComment", { commentId: "2", kind: "review-comment", body: "b" }),
  writing("a comment rewritten to nothing", "updateComment", { commentId: "1", kind: "issue-comment", body: " " }),
  writing("somebody else's comment", "updateComment", { commentId: "1", kind: "issue-comment", body: "b" }, { change: failingPost(403) }),
  writing("ask for a review", "requestReviewers", { reviewers: [{ id: "{uuid-new}", kind: "user" }, { id: "{uuid-octo}", kind: "user" }], requested: true }),
  writing("ask no longer", "requestReviewers", { reviewers: [{ id: "{uuid-octo}", kind: "user" }], requested: false }),
  writing("asking is refused", "requestReviewers", { reviewers: [{ id: "{uuid-new}", kind: "user" }], requested: true }, { change: failingPost(400) }),
  writing("asking where the pull request cannot be read", "requestReviewers", { reviewers: [{ id: "{uuid-new}", kind: "user" }], requested: true }, { change: (url) => (url.pathname.endsWith("/pullrequests/4") ? { status: 500, body: {} } : undefined) }),
  writing("who to ask", "reviewerCandidates", { query: "" }, { change: members }),
  writing("who to ask, by name", "reviewerCandidates", { query: " Person " }, { change: members }),
  writing("who to ask, by login", "reviewerCandidates", { query: "OCTO" }, { change: members }),
  writing("who to ask, by account id", "reviewerCandidates", { query: "id-newcomer" }, { change: members }),
  writing("who to ask, by uuid", "reviewerCandidates", { query: "{uuid-newcomer}" }, { change: members }),
  writing("who to ask, without an account to hold them by", "reviewerCandidates", { query: "new" }, { change: (url) => (url.pathname.endsWith("/user") ? { status: 403, body: {} } : members(url)) }),
  writing("who to ask cannot be read", "reviewerCandidates", { query: "" }, { change: status(403, "/members") }),
  writing("label choices", "labelCandidates", {}),
  writing("a reaction", "setReaction", { content: "heart", reacted: true }),
  writing("a label", "setLabels", { labels: ["bug"], applied: true }),
];
const writes = [];
for (const test of WRITES) {
  const writer = pages({ change: test.change, ...(test.env ? { env: test.env } : {}) });
  const answered = await writer.call(test.method, test.input);
  await writer.dispose();
  const { change: _change, env, ...rest } = test;
  if (answered.error) delete answered.error.cause;
  writes.push({ ...rest, ...(env ? { credentialed: false } : {}), answer: answered, asked: writer.taken() });
  console.log(test.name, answered.error ? answered.error.detail ?? answered.error.requirement : "ok");
}

const limited = [];
for (const { name, env, change, steps } of LIMITED) {
  const server = pages({ change, ...(env ? { env } : {}) });
  const done = [];
  for (const step of steps) {
    const answered = await server.call(step.method, step.input, step.options, step.waited);
    if (answered.error) delete answered.error.cause;
    done.push({ ...step, answer: answered, asked: server.taken() });
    console.log(name, step.method, answered.error ? (answered.error.detail ?? answered.error.requirement ?? answered.error.reason) : "ok", done.at(-1).asked.length);
  }
  await server.dispose();
  limited.push({ name, ...(env ? { credentialed: false } : {}), steps: done });
}

// The logs of checks and running their pipelines again, which the agents' tools
// ask for. Each case says what the statuses, pipelines, steps and logs are.
const result = (number) => `https://bitbucket.org/acme/web/pipelines/results/${number}`;
const stated = (key, state, url, hash = sha("b")) => ({ key, name: key, state, url, ...(hash ? { commit: { hash } } : {}) });
const refTarget = { type: "pipeline_ref_target", ref_type: "branch", ref_name: "feature/4", commit: { hash: sha("b") } };
const built = (number, over = {}) => ({ uuid: `{p-${number}}`, state: { name: "COMPLETED" }, target: refTarget, ...over });
const stepped = (uuid, name, outcome, over = {}) => ({ uuid: `{${uuid}}`, name, started_on: "2026-01-01T10:00:00Z", state: { result: { name: outcome } }, ...over });
const LINES = "one\ntwo\nthree\nfour\n\n";
const scene =
  ({ statuses, pipelines = {}, steps = {}, logs = {}, posted, refuse }) =>
  (url, method) => {
    const path = decodeURIComponent(url.pathname.slice("/2.0".length));
    const refused = refuse?.(path, method);
    if (refused !== undefined) return { status: refused, body: { type: "error" } };
    if (method === "POST") return path === `${REPO}/pipelines/` ? (posted ?? { status: 201, body: {} }) : undefined;
    if (path === `${REPO}/pullrequests/4/statuses`) return { body: { values: statuses } };
    const log = new RegExp(`^${REPO}/pipelines/[^/]+/steps/([^/]+)/log$`).exec(path);
    if (log) return { body: logs[log[1]] ?? LINES };
    const listed = new RegExp(`^${REPO}/pipelines/([^/]+)/steps$`).exec(path);
    if (listed) return { body: { values: steps[listed[1]] ?? [stepped("s1", "Build", "SUCCESSFUL"), stepped("s2", "Test", "FAILED")] } };
    const one = new RegExp(`^${REPO}/pipelines/(\\d+)$`).exec(path);
    if (one) return pipelines[one[1]] === undefined ? { status: 404, body: { type: "error" } } : { body: pipelines[one[1]] };
    return undefined;
  };
const MIXED = [
  stated("tests", "FAILED", result(1)),
  stated("lint", "SUCCESSFUL", result(2)),
  stated("outside", "FAILED", "https://ci.example.test/7"),
  stated("another-repository", "FAILED", "https://bitbucket.org/acme/other/pipelines/results/1"),
  stated("another-commit", "FAILED", result(3)),
  stated("in-the-fragment", "STOPPED", "https://bitbucket.org/Acme/Web/addon/pipelines/home#!/results/1/steps"),
  stated("no-commit", "FAILED", result(1), null),
];
const MIXED_PIPELINES = {
  1: built(1),
  2: built(2),
  3: built(3, { target: { ...refTarget, commit: { hash: sha("7") } } }),
};
const mixed = (over = {}) => scene({ statuses: MIXED, pipelines: MIXED_PIPELINES, ...over });
const failing = (steps, logs) => scene({ statuses: [stated("tests", "FAILED", result(1))], pipelines: MIXED_PIPELINES, steps: { "{p-1}": steps }, logs });
const four = ["a", "b", "c", "d"].map((name) => stepped(name, `Step ${name}`, "FAILED"));
const TARGETS = {
  11: built(11),
  12: built(12, { target: { ...refTarget, ref_type: "tag", ref_name: "v1", selector: { type: "custom", pattern: "nightly" } } }),
  13: built(13, { target: { type: "pipeline_pullrequest_target", source: "feature/4", destination: "main", destination_commit: { hash: sha("a") }, commit: { hash: sha("b") }, pullrequest: { id: 4 }, selector: { type: "pull-requests", pattern: "**" } } }),
  14: built(14, { target: { type: "pipeline_commit_target", commit: { hash: sha("b") }, selector: { type: "custom", pattern: "deploy" } } }),
  15: built(15, { target: { type: "pipeline_commit_target", commit: { hash: sha("b") }, selector: { type: "default" } } }),
  16: built(16, { has_variables: true }),
  17: built(17, { state: { name: "IN_PROGRESS" } }),
  18: built(18, { target: { type: "pipeline_something_else", commit: { hash: sha("b") } } }),
  19: built(19, { target: { type: "pipeline_pullrequest_target", source: "feature/4", commit: { hash: sha("b") } } }),
};
const targets = (over = {}) =>
  scene({ statuses: Object.keys(TARGETS).map((number) => stated(`run-${number}`, "FAILED", result(number))), pipelines: TARGETS, ...over });
const shared = (over = {}) =>
  scene({ statuses: [stated("first", "FAILED", result(1)), stated("second", "FAILED", result(1))], pipelines: MIXED_PIPELINES, ...over });
const on = (suffix, code, verb = "GET") => (path, method) => (method === verb && path.endsWith(suffix) ? code : undefined);
const logs = (input = {}) => ({ method: "checkLogs", input: { ...reference, tailLines: 200, ...input } });
const rerun = (input = {}) => ({ method: "rerunChecks", input: { ...reference, ...input } });
const RUNS = [
  { name: "the logs of what failed", ...logs(), change: mixed() },
  { name: "the log of one that passed", ...logs({ check: "Lint" }), change: mixed({ steps: { "{p-2}": [stepped("s1", "Build", "SUCCESSFUL"), stepped("s3", "Lint", "SUCCESSFUL"), stepped("s4", "Later", "NOT_RUN")] } }) },
  { name: "a check that is not there", ...logs({ check: "nothing" }), change: mixed() },
  { name: "nothing failed", ...logs(), change: scene({ statuses: [stated("lint", "SUCCESSFUL", result(2))] }) },
  { name: "more failures than are read", ...logs(), change: scene({ statuses: [1, 2, 3, 4, 5, 6, 7].map((n) => stated(`outside-${n}`, "FAILED", `https://ci.example.test/${n}`)) }) },
  { name: "more failed steps than fit", ...logs(), change: failing(four) },
  { name: "fewer lines than failed steps", ...logs({ tailLines: 2 }), change: failing(four) },
  { name: "no step has run", ...logs(), change: failing([stepped("s1", "Build", "SKIPPED"), { uuid: "{s2}", name: "Waiting" }]) },
  { name: "a step with no log, a blank one and a nameless one", ...logs(), change: failing([stepped("a", "Gone", "ERROR"), stepped("b", "Empty", "FAILED"), stepped("c", " ", "FAILED")], { "{b}": "" }) },
  { name: "a long line is cut", ...logs(), change: failing([stepped("s1", "Build", "FAILED")], { "{s1}": `${"x".repeat(40_000)}\n` }) },
  { name: "a log that is refused", ...logs(), change: mixed({ refuse: on("/log", 403) }) },
  { name: "a log that is not there", ...logs(), change: mixed({ refuse: on("/log", 404) }) },
  { name: "a log that fails", ...logs(), change: mixed({ refuse: on("/log", 500) }) },
  { name: "a log the token may not ask for", ...logs(), change: mixed({ refuse: on("/log", 401) }) },
  { name: "steps that are refused", ...logs(), change: mixed({ refuse: on("/steps", 403) }) },
  { name: "steps that are not there", ...logs(), change: mixed({ refuse: on("/steps", 404) }) },
  { name: "a pipeline that is refused", ...logs(), change: mixed({ refuse: on("/pipelines/1", 403) }) },
  { name: "a pipeline that is not there", ...logs(), change: mixed({ refuse: on("/pipelines/1", 404) }) },
  { name: "too many requests for a pipeline", ...logs(), change: mixed({ refuse: on("/pipelines/1", 429) }) },
  { name: "statuses that are refused", ...logs(), change: mixed({ refuse: on("/statuses", 403) }) },
  { name: "without a token, a log is not there", ...logs(), change: mixed({ refuse: on("/log", 404) }), env: {} },
  { name: "every kind of pipeline runs again", ...rerun(), change: targets() },
  { name: "one pipeline for two checks", ...rerun(), change: shared() },
  { name: "what is not a pipeline", ...rerun(), change: mixed() },
  { name: "a named check runs again", ...rerun({ check: "lint" }), change: mixed() },
  { name: "nothing failed to run again", ...rerun(), change: scene({ statuses: [] }) },
  { name: "running is refused", ...rerun(), change: shared({ refuse: on("/pipelines/", 403, "POST") }) },
  { name: "running is not there", ...rerun(), change: shared({ refuse: on("/pipelines/", 404, "POST") }) },
  { name: "running is turned down", ...rerun(), change: shared({ refuse: on("/pipelines/", 400, "POST") }) },
  { name: "running fails", ...rerun(), change: shared({ refuse: on("/pipelines/", 500, "POST") }) },
  { name: "too many requests to run", ...rerun(), change: shared({ refuse: on("/pipelines/", 429, "POST") }) },
  { name: "the pipeline to run cannot be read", ...rerun(), change: shared({ refuse: on("/pipelines/1", 500) }) },
];
const runs = [];
for (const test of RUNS) {
  const runner = pages({ change: test.change, ...(test.env ? { env: test.env } : {}) });
  const answered = await runner.call(test.method, test.input);
  await runner.dispose();
  const { change: _change, env, ...rest } = test;
  if (answered.error) delete answered.error.cause;
  runs.push({ ...rest, ...(env ? { credentialed: false } : {}), answer: answered, asked: runner.taken() });
  console.log(test.name, answered.error ? (answered.error.detail ?? answered.error.requirement) : JSON.stringify(answered.ok).slice(0, 160));
}

// Files ticked as viewed, which Bitbucket does not keep, so the server does.
// The store is a list of rows here; what is in it at the end is recorded.
const SCOPE = ["provider", "host", "repository", "number", "viewer"];
const tickStore = (rows) => {
  const same = (scope) => (row) => SCOPE.every((field) => row[field] === scope[field]);
  return {
    list: (scope) =>
      Effect.sync(() => ({
        files: rows.filter(same(scope)).map(({ path, revision }) => ({ path, revision })).sort((a, b) => (a.path < b.path ? -1 : 1)),
        truncated: false,
      })),
    set: ({ files, viewedAt: _at, ...scope }) =>
      Effect.sync(() => {
        for (const file of files) {
          const at = rows.findIndex((row) => same(scope)(row) && row.path === file.path);
          if (at !== -1) rows.splice(at, 1);
          if (file.viewed) rows.push({ ...scope, path: file.path, revision: file.revision });
        }
      }),
  };
};
const VIEW_DIFF = [
  "diff --git a/src/a.ts b/src/a.ts\nindex 1111111..2222222 100644\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-one\n+two\nindex 9999999..8888888\n",
  "diff --git a/src/gone.ts b/src/gone.ts\ndeleted file mode 100644\nindex 3333333..0000000\n--- a/src/gone.ts\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\n",
  "diff --git a/old name.ts b/new name.ts\nsimilarity index 90%\nrename from old name.ts\nrename to new name.ts\nindex 4444444..5555555 100644\n--- a/old name.ts\t\n+++ b/new name.ts\t\n@@ -1 +1 @@\n-a\n+b\n",
  'diff --git "a/\\303\\251.ts" "b/\\303\\251.ts"\nindex 6666666..7777777 100644\n--- "a/\\303\\251.ts"\n+++ "b/\\303\\251.ts"\n@@ -1 +1 @@\n-a\n+b\n',
  "diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n",
].join("");
const viewDiff = (over) => (url, method) => (url.pathname.endsWith("/diff") ? { body: VIEW_DIFF } : over?.(url, method));
const mark = (path, revision, viewer = "octo") => ({ provider: "bitbucket", host: "bitbucket.org", repository: "bitbucket.org/acme/web", number: 4, viewer, path, revision });
const MARKS = [
  mark("src/a.ts", "1111111"),
  mark("src/gone.ts", "0000000"),
  mark("new name.ts", "5555555"),
  mark("é.ts", "7777777"),
  mark("run.sh", "1234567"),
  mark("not-in-it.ts", ""),
  mark("unknown.ts", null),
  mark("another.ts", "1", "somebody"),
];
const seen = { method: "filesViewed", input: reference };
const tick = (files) => ({ method: "setFilesViewed", input: { ...reference, files } });
const unshown = (path) => ({ path, viewed: true });
const refusedOn = (suffix, code) => viewDiff(status(code, suffix));
const failingOn = (suffix, code) => (url, method) => status(code, suffix)(url) ?? viewDiff()(url, method);
const VIEWED = [
  { name: "nothing ticked", steps: [seen], change: viewDiff() },
  {
    name: "ticked and unticked",
    steps: [
      tick([unshown("src/a.ts"), { path: "src/shown.ts", viewed: true, revision: "abc1234" }, unshown("src/gone.ts"), unshown("not-in-it.ts"), unshown("new name.ts"), unshown("é.ts"), unshown("run.sh")]),
      seen,
      tick([{ path: "src/a.ts", viewed: false }, { path: "never.ts", viewed: false }]),
      seen,
    ],
    change: viewDiff(),
  },
  { name: "the head moved", marks: MARKS, steps: [seen], change: viewDiff() },
  { name: "the patch cannot be read", marks: MARKS, steps: [seen, tick([unshown("src/b.ts")]), seen], change: failingOn("/diff", 500) },
  { name: "the reader cannot be told", marks: MARKS, steps: [seen, tick([unshown("src/b.ts")])], change: failingOn("/user", 401) },
];
const viewed = [];
for (const { change, marks = [], ...test } of VIEWED) {
  const rows = structuredClone(marks);
  const reader = pages({ change, viewed: tickStore(rows) });
  const steps = [];
  for (const step of test.steps) {
    const answered = await reader.call(step.method, step.input);
    if (answered.error) delete answered.error.cause;
    steps.push({ ...step, answer: answered.error ? answered : { ok: answered.ok ?? null } });
    console.log(test.name, step.method, JSON.stringify(steps.at(-1).answer).slice(0, 300));
  }
  await reader.dispose();
  viewed.push({ ...test, marks, steps, rows, asked: reader.taken() });
}

// What the git actions ask of the provider to open a pull request.
const creation = [];
const temporary = mkdtempSync(join(tmpdir(), "bitbucket-"));
const bodyFile = join(temporary, "body.md");
const BODY = "Why it is changed.\n\n- one \"thing\"\n";
writeFileSync(bodyFile, BODY);
const model = (development) => (url) => (url.pathname.endsWith("/branching-model") ? { body: { development } } : undefined);
const open = { headSelector: "feature/4", baseRefName: "main", title: 'Say "more"', bodyFile };
const fork = { ...open, headSelector: "fork-owner:feature/3", baseRefName: "release" };
const refusedOnWrite = (code, body = { type: "error", error: { message: "No" } }, headers) => (url, method) =>
  method === "POST" ? { status: code, body, ...(headers ? { headers } : {}) } : undefined;
const CREATION = [
  { name: "no branching model", method: "getDefaultBranch", input: {} },
  { name: "a development branch", method: "getDefaultBranch", input: {}, change: model({ branch: { name: " develop " }, is_valid: true, use_mainbranch: false }) },
  { name: "a model that uses the main branch", method: "getDefaultBranch", input: {}, change: model({ branch: { name: "develop" }, use_mainbranch: true }) },
  { name: "a model that is not valid", method: "getDefaultBranch", input: {}, change: model({ branch: { name: "develop" }, is_valid: false }) },
  { name: "a development branch by name only", method: "getDefaultBranch", input: {}, change: model({ branch: null, name: "next" }) },
  { name: "a name that says null", method: "getDefaultBranch", input: {}, change: model({ name: "null" }) },
  { name: "a branch with a blank name", method: "getDefaultBranch", input: {}, change: model({ branch: { name: " " }, name: "next" }) },
  { name: "no repository", method: "getDefaultBranch", input: {}, change: status(404, "/repositories/acme/web") },
  { name: "open one", method: "createChangeRequest", input: open },
  { name: "open one from a fork", method: "createChangeRequest", input: fork },
  { name: "opening is refused", method: "createChangeRequest", input: open, change: refusedOnWrite(400) },
  { name: "opening with a refused token", method: "createChangeRequest", input: open, change: refusedOnWrite(401) },
  { name: "opening without permission", method: "createChangeRequest", input: open, change: refusedOnWrite(403) },
  { name: "opening when too much was asked", method: "createChangeRequest", input: open, change: refusedOnWrite(429) },
  { name: "opening and an answer that is no pull request", method: "createChangeRequest", input: open, change: refusedOnWrite(200, {}) },
  { name: "the open ones of a branch cannot be listed", method: "listChangeRequests", input: { headSelector: "feature/4", state: "open" }, change: status(500) },
];
const said = ({ error }) => ({
  provider: error.provider,
  operation: error.operation,
  reference: error.reference ?? null,
  detail: error.detail,
  cause: error.cause?._tag ?? null,
});
for (const test of CREATION) {
  const layers = upstreamLayers({ change: test.change, git: checkoutGit([], []) });
  const runtime = ManagedRuntime.make(layers.api);
  const answered = await runtime.runPromise(
    Effect.gen(function* () {
      const provider = yield* Forge.make;
      return yield* outcome(provider[test.method]({ cwd: "/work/app", ...test.input }));
    }),
  );
  await runtime.dispose();
  const { change: _change, ...rest } = test;
  const { bodyFile: _file, ...input } = rest.input;
  creation.push({
    ...rest,
    input,
    answer: answered.error ? { error: said(answered) } : answered,
    asked: layers.taken(),
  });
  console.log(test.name, answered.error ? answered.error.detail : "ok");
}
rmSync(temporary, { recursive: true });

writeExpected("bitbucket", { api: API, body: BODY, pages: recorded, branches, creation, writes, runs, viewed, limited });
