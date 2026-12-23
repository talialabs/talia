// What upstream asks GitCafe and answers for a project there: the pages and
// the first writes (`PullRequestService` over the GitCafe provider), and the
// branch's pull request, one by name, a repository and a checkout
// (`GitCafeSourceControlProvider`). Projects, people and answers are invented;
// every request is answered by the script.

import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Effect, Layer, ManagedRuntime, Option, RateLimit, tickStore } from "./harness.mjs";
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
const Forge = await file(`${gitcafe}/GitCafeSourceControlProvider.ts`);
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");

export const ORIGIN = "https://git.cafe";
const REPO = "/api/repos/acme/web";
const sha = (digit) => digit.repeat(40);

const local = (handle, over = {}) => ({ kind: "local", actorId: `act-${handle}`, handle, displayName: `${handle} Person`, avatarUrl: `/avatars/${handle}.png`, ...over });
const github = (login, over = {}) => ({ kind: "github", actorId: `gh-${login}`, login, avatarUrl: `https://example.test/${login}.png`, ...over });
const label = (name, color = "ff0000") => ({ id: `lab-${name}`, name, color });

const pull = (number, over = {}) => ({
  id: `pull-${number}`,
  number,
  title: `Change ${number}`,
  state: "open",
  draft: false,
  sourceBranch: `feature/${number}`,
  targetBranch: "main",
  headOid: sha("b"),
  author: local("author-one"),
  createdAt: `2026-01-0${number}T00:00:00.000Z`,
  updatedAt: `2026-01-1${number}T00:00:00.000Z`,
  version: 3,
  ...over,
});
const detail = (number, over = {}) => ({
  ...pull(number),
  description: `What change ${number} does.`,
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
  3: detail(3, { draft: true, sourceRepo: { owner: "fork-owner", name: "web" }, author: github("gh-author", { linkedProfile: { handle: "linked", actorId: "act-linked" } }) }),
  4: detail(4),
  5: detail(5, { state: "merged", mergedAt: "2026-01-15T00:00:00.000Z", closedAt: "2026-01-15T00:00:00.000Z", mergeResultOid: sha("e"), author: { kind: "unavailable", actorId: "gone" } }),
  6: detail(6, { state: "closed", closedAt: "2026-01-16T00:00:00.000Z", headOid: null, description: null }),
  7: detail(7, { providerMerge: { mergedAt: "2026-01-17T00:00:00.000Z", mergeCommitOid: sha("f") } }),
};
const listed = ({ description, closedAt, mergedAt, sourceRepo, observedBaseOid, mergeRoute, lockedAt, viewerActorId, mergeResultOid, providerMerge, capabilities, ...row }) => ({
  ...row,
  reviewers: row.number === 4 ? [{ actorId: "act-octo", actor: local("octo") }] : [],
  labels: row.number === 4 ? [label("bug")] : [],
});

const CHANGES = [
  { path: "src/a.ts", oldPath: null, status: "modified", binary: false, tooLarge: false },
  { path: "new name.ts", oldPath: "old name.ts", status: "renamed", binary: false, tooLarge: false },
  { path: "added.ts", oldPath: null, status: "added", binary: false, tooLarge: false },
  { path: "gone.ts", oldPath: null, status: "deleted", binary: false, tooLarge: false },
  { path: "logo.png", oldPath: null, status: "added", binary: true, tooLarge: false },
  { path: "huge.txt", oldPath: null, status: "modified", binary: false, tooLarge: true },
  { path: "vendor", oldPath: null, status: "modified", binary: false, tooLarge: false, isSubmodule: true },
];
const line = (origin, content) => ({ origin, content });
const hunk = (oldStart, oldLines, newStart, newLines, lines) => ({ oldStart, oldLines, newStart, newLines, lines });
const HUNKS = {
  "src/a.ts": [hunk(1, 2, 1, 2, [line(" ", "same\n"), line("-", "one\n"), line("+", "two"), line("<", "")])],
  "new name.ts": [],
  "added.ts": [hunk(0, 0, 1, 1, [line("+", "new\n")])],
  "gone.ts": [hunk(1, 1, 0, 0, [line("-", "gone\n")])],
  vendor: [hunk(1, 1, 1, 1, [line("-", `Subproject commit ${sha("1")}\n`), line("+", `Subproject commit ${sha("2")}\n`)])],
};
const diffFile = (change) => ({
  ...change,
  additions: change.path === "src/a.ts" || change.path === "added.ts" ? 1 : 0,
  deletions: change.path === "src/a.ts" || change.path === "gone.ts" ? 1 : 0,
  hunks: HUNKS[change.path] ?? [],
  hunksOmitted: false,
});

const check = (id, name, conclusion, status = "completed") => ({ id: String(id), name, status, conclusion, detailsUrl: `https://ci.example.test/${id}`, provider: "github", githubApp: "actions", summary: `${name} said` });
const CHECKS = [check(11, "Build", "success"), check(12, "Lint", null, "in_progress"), check(9, "Build", "failure"), check(13, "Deploy", "skipped"), check(14, "Gate", "action_required")];

const comment = (id, over = {}) => ({
  id: `c${id}`,
  author: local("author-two"),
  body: `Comment ${id}.`,
  createdAt: `2026-01-01T12:00:0${id}.000Z`,
  path: null,
  line: null,
  side: null,
  commitOid: null,
  threadId: `c${id}`,
  resolvedAt: null,
  version: 1,
  ...over,
});
const COMMENTS = [
  comment(1),
  comment(2, { path: "src/a.ts", line: 2, side: "right", commitOid: sha("b"), threadId: "c2" }),
  comment(3, { path: "src/a.ts", line: 2, side: "right", commitOid: sha("b"), threadId: "c2", author: local("octo"), capabilities: { edit: true, hide: false, unhide: false, delete: true, resolve: true, unresolve: true } }),
  comment(4, { path: "src/a.ts", line: 1, side: "left", commitOid: sha("9"), threadId: "c4", resolvedAt: "2026-01-02T00:00:00.000Z", version: 2 }),
];
const REVIEWS = [
  { id: "r1", author: local("author-two"), body: "Looks right.", createdAt: "2026-01-01T13:00:00.000Z", verdict: "approve", commitOid: sha("b"), dismissedAt: null },
  { id: "r2", author: local("octo"), body: "Not yet.", createdAt: "2026-01-01T14:00:00.000Z", verdict: "request_changes", commitOid: sha("b"), dismissedAt: null },
];
const COMMITS = [{ oid: sha("b"), summary: "The change", time: 1767225600 }];
const reaction = (kind, id, value, count, over = {}) => ({ subject: { kind, id }, emoji: { kind: "unicode", value }, count, viewerReactionId: null, reactors: [local("author-two")], ...over });
const REACTIONS = [
  reaction("pull_request", "pull-4", "👍", 2, { viewerReactionId: "rx1", reactors: [local("octo"), local("author-two")] }),
  reaction("pull_request_comment", "c1", "❤️", 1),
  reaction("pull_request_comment", "c1", "🫠", 1),
  reaction("issue", "i1", "👍", 1),
];

/** What GitCafe holds, by path and query. */
const answer = (url, method) => {
  const path = url.pathname;
  const query = url.searchParams;
  if (path === "/api/auth/principal") return { body: { actorId: "act-octo", handle: "octo" } };
  if (method !== "GET") {
    if (path === `${REPO}/pulls/4/comments/`) return { status: 201, body: { id: "c9" } };
    if (path.endsWith("/replies")) return { status: 201, body: { id: "c10" } };
    if (path.endsWith("/resolve") || path.endsWith("/unresolve")) return { body: { id: "c2", version: 2 } };
    return { body: {} };
  }
  if (path === "/api/users/octo") return { body: { actorId: "act-octo", handle: "octo" } };
  if (path === "/api/users/author-one") return { body: { actorId: "act-author-one", handle: "author-one" } };
  if (path.startsWith("/api/users/")) return { status: 404, body: { title: "No such user" } };
  if (path === `${REPO}/labels`) return { body: { items: [label("bug"), label("chore", "00ff00")], next: null } };
  if (path === `${REPO}/pulls`) {
    const state = query.get("state");
    const after = query.get("after");
    const all = [7, 6, 5, 4, 3].map((n) => listed(PULLS[n])).filter((each) => state === null || each.state === state);
    const branch = query.get("sourceBranches");
    const named = branch === null ? all : all.filter((each) => JSON.parse(branch).includes(each.sourceBranch));
    // The first page of the open ones says where the second is.
    if (branch === null && state === "open" && !query.has("authors")) {
      return after === "second"
        ? { body: { items: named.slice(1), next: null } }
        : { body: { items: named.slice(0, 1), next: "second" } };
    }
    return { body: { items: named, next: null } };
  }
  if (path === `${REPO}/blob`) {
    const oid = query.get("oid");
    const at = query.get("path");
    if (at === "huge.txt") return { status: 413, body: { title: "Too large" } };
    return { body: { commit: oid, path: at, size: 4, binary: at === "logo.png", content: at === "logo.png" ? null : `${oid.slice(0, 1)} ${at}\n` } };
  }
  const forked = path === "/api/repos/fork-owner/web/blob";
  if (forked) {
    const oid = query.get("oid");
    const at = query.get("path");
    return { body: { commit: oid, path: at, size: 4, binary: false, content: `fork ${at}\n` } };
  }
  if (path === `${REPO}/commits/${sha("b")}/checks`) return { body: { items: CHECKS, next: null } };
  if (path === `${REPO}/commit`) return { body: { oid: sha("a") } };
  if (path === REPO) return { body: { id: "repo-web", name: "web", defaultBranch: "main" } };
  if (path === "/api/repos/fork-owner/web") return { body: { id: "repo-fork", name: "web", defaultBranch: "main" } };
  const one = new RegExp(`^${REPO}/pulls/(\\d+)(?:/(.+))?$`).exec(path);
  if (one) {
    const [, number, what] = one;
    const found = PULLS[number];
    if (found === undefined) return { status: 404, body: { title: "Not found", detail: "No such pull request." } };
    if (what === undefined) return { body: found };
    if (what === "status") {
      return {
        body: {
          merge: {
            conflicts: number === "3" ? "conflicting" : "none",
            fastForward: number === "3" ? false : true,
            strategies: ["merge", "squash", "rebase"],
            permitted: true,
            reasons: number === "7" ? ["provider-merge-pending"] : [],
            blockers: [{ blockedStrategies: ["rebase"] }],
          },
          checks: { pending: 1, failing: 0, total: 4 },
        },
      };
    }
    if (what === "changes") return { body: { version: 3, headOid: sha("b"), comparisonBaseOid: sha("a"), items: CHANGES, next: null } };
    if (what === "reviewers") return { body: { items: [{ id: "act-octo", actor: local("octo") }, { id: "gh-x", actor: github("x", { accountType: "bot" }) }], next: null } };
    if (what === "labels") return { body: { items: [label("bug")], next: null } };
    if (what === "comments") return { body: { items: COMMENTS, next: null } };
    if (what === "reviews") return { body: { items: REVIEWS, next: null } };
    if (what === "commits") return { body: { items: COMMITS, truncated: false, next: null, headOid: sha("b") } };
    if (what === "reactions/") return { body: { items: REACTIONS, next: null } };
    if (what === "stack") {
      return {
        body: {
          stack:
            number === "4"
              ? { id: "st1", number: 2, revision: 1, landingBase: "main", members: [{ pullRequestNumber: 4, position: 2, title: "Change 4", sourceBranch: "feature/4", state: "open", draft: false }, { pullRequestNumber: 5, position: 1, title: "Change 5", sourceBranch: "feature/5", state: "merged", draft: false }] }
              : null,
        },
      };
    }
  }
  return { status: 404, body: { title: "Not recorded" } };
};

/** `diff-files` answers the files whose paths were asked for. */
const diffFiles = (request, url) => {
  const wanted = JSON.parse(new TextDecoder().decode(request.body.body)).paths;
  return { body: { version: 3, headOid: sha("b"), comparisonBaseOid: sha("a"), items: CHANGES.filter((each) => wanted.includes(each.path)).map(diffFile) } };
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

/** The layers of one GitCafe. `change` stands in for some of its answers. */
const upstreamLayers = ({ change, env = { CAFE_TOKEN: "test-token" }, git = {} } = {}) => {
  let asked = [];
  const http = Layer.succeed(
    HttpClient.HttpClient,
    HttpClient.make((request, url) =>
      Effect.sync(() => {
        const reply =
          change?.(url, request.method) ??
          (url.pathname.endsWith("/diff-files") ? diffFiles(request, url) : answer(url, request.method));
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
  const host = TestHost.layer({ git });
  const api = Api.layer.pipe(
    Layer.provide(Credentials.layer),
    Layer.provide(http),
    Layer.provideMerge(host),
    Layer.provide(Layer.succeed(HostProcess.Environment, env)),
    Layer.provide(Layer.succeed(HostProcess.WorkingDirectory, "/server")),
    Layer.provide(NodeServices.layer),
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

const reference = { provider: "gitcafe", host: "git.cafe", projectId: "app", repository: "acme/web", number: 4 };
const at = (number) => ({ ...reference, number });
const fresh = { bypassCache: true };
const CASES = [
  { name: "its checks", method: "checks", input: reference },
  { name: "the open ones", method: "list", input: { state: "open" } },
  { name: "the merged ones", method: "list", input: { state: "merged" } },
  { name: "all of them", method: "list", input: { state: "all" } },
  { name: "one at a time", method: "list", input: { state: "open", limit: 1 } },
  { name: "a search", method: "list", input: { state: "open", query: " more ", filters: { author: "author-one", draft: "hide" } } },
  { name: "by label", method: "list", input: { state: "all", filters: { labels: [["bug"]], excludedLabels: ["chore"] } } },
  { name: "an author nobody is", method: "list", input: { state: "all", filters: { author: "nobody" } } },
  { name: "an author learned from the rows", method: "list", input: { state: "all", filters: { author: "gh-author" } } },
  { name: "mine", method: "list", input: { state: "open", involvement: "authored" } },
  { name: "to review", method: "list", input: { state: "open", involvement: "reviewing" } },
  { name: "one pull request", method: "detail", input: reference },
  { name: "the preview of one that was read", method: "preview", input: reference },
  { name: "a draft from a fork with conflicts", method: "detail", input: at(3) },
  { name: "a merged one", method: "detail", input: at(5) },
  { name: "a closed one without a head", method: "detail", input: at(6) },
  { name: "one merged on GitHub", method: "detail", input: at(7) },
  { name: "its stack", method: "stack", input: reference },
  { name: "in no stack", method: "stack", input: at(3) },
  { name: "its conversation", method: "activity", input: reference },
  { name: "its changes", method: "diff", input: reference },
  { name: "the changes of a commit", method: "diff", input: { ...reference, commit: sha("b") } },
  { name: "a changed file", method: "diffFileContents", input: { ...reference, oldPath: "old name.ts", newPath: "new name.ts", changeType: "rename-changed" } },
  { name: "an added file", method: "diffFileContents", input: { ...reference, oldPath: "added.ts", newPath: "added.ts", changeType: "new" } },
  { name: "a binary file", method: "diffFileContents", input: { ...reference, oldPath: "logo.png", newPath: "logo.png", changeType: "new" } },
  { name: "a file too large", method: "diffFileContents", input: { ...reference, oldPath: "huge.txt", newPath: "huge.txt", changeType: "change" } },
  { name: "a file of a fork", method: "diffFileContents", input: { ...at(3), oldPath: "src/a.ts", newPath: "src/a.ts", changeType: "change" } },
  { name: "a file it does not change", method: "diffFileContents", input: { ...reference, oldPath: "secret.ts", newPath: "secret.ts", changeType: "change" } },
  ...[3, 4, 5, 6, 7].map((number) => ({ name: `the summary of ${number}`, method: "summary", input: at(number), options: fresh })),
  { name: "one that is not there", method: "detail", input: at(9) },
  { name: "the preview of one that is not there", method: "preview", input: at(9) },
  { name: "a comment", method: "comment", input: { ...reference, body: "Still here." } },
  { name: "an answer to a thread", method: "replyToThread", input: { ...reference, threadId: "c2", body: "Yes." } },
  { name: "resolving a thread", method: "setThreadResolution", input: { ...reference, threadId: "c2", resolved: true } },
  { name: "resolving a resolved one", method: "setThreadResolution", input: { ...reference, threadId: "c4", resolved: true } },
  { name: "unresolving", method: "setThreadResolution", input: { ...reference, threadId: "c4", resolved: false } },
  { name: "a thread id with a slash", method: "replyToThread", input: { ...reference, threadId: "../../x", body: "Yes." } },
  { name: "a thread that is not there", method: "setThreadResolution", input: { ...reference, threadId: "c99", resolved: true } },
];
const status = (code, on, body = { title: "No" }) => (url) => (on === undefined || url.pathname.endsWith(on) ? { status: code, body } : undefined);
const FAILING = [
  { name: "a refused token, the list", method: "list", input: { state: "open" }, change: status(401) },
  { name: "a refused token, one", method: "detail", input: reference, change: status(401) },
  { name: "reviewers refused", method: "detail", input: reference, change: status(403, "/reviewers") },
  { name: "labels refused", method: "detail", input: reference, change: status(403, "/labels") },
  { name: "checks refused", method: "detail", input: reference, change: status(403, "/checks") },
  { name: "no hunks to count", method: "detail", input: reference, change: status(500, "/diff-files") },
  { name: "only reading", method: "detail", input: reference, change: (url) => (url.pathname.endsWith("/pulls/4") ? { body: { ...PULLS[4], capabilities: { comment: false, review: false, merge: false, edit: false, moderate: false } } } : undefined) },
  { name: "ones own", method: "detail", input: reference, change: (url) => (url.pathname.endsWith("/pulls/4") ? { body: { ...PULLS[4], viewerActorId: "act-author-one" } } : undefined) },
  { name: "no commits", method: "activity", input: reference, change: status(404, "/commits") },
  { name: "reactions refused", method: "activity", input: reference, change: status(403, "/reactions/") },
  { name: "too many requests", method: "detail", input: reference, change: status(429) },
  { name: "a detailed problem", method: "detail", input: reference, change: status(500, "/pulls/4", { detail: "The  disk\nis full." }) },
  { name: "a redirect elsewhere", method: "detail", input: reference, change: (url) => (url.pathname.endsWith("/pulls/4") ? { status: 302, headers: { location: "https://elsewhere.example.test/api/x" }, body: "" } : undefined) },
  { name: "a redirect here", method: "preview", input: at(8), change: (url) => (url.pathname.endsWith("/pulls/8") ? { status: 302, headers: { location: "/api/repos/acme/web/pulls/4" }, body: "" } : undefined) },
  { name: "an unreadable answer", method: "detail", input: reference, change: (url) => (url.pathname.endsWith("/pulls/4") ? { body: "<html>" } : undefined) },
  { name: "another revision", method: "diff", input: reference, change: (url) => (url.pathname.endsWith("/changes") ? { body: { version: 4, headOid: sha("c"), comparisonBaseOid: sha("a"), items: CHANGES, next: null } } : undefined) },
  { name: "a comment refused", method: "comment", input: { ...reference, body: "Hi." }, change: (url, method) => (method === "POST" ? { status: 403, body: { detail: "This token cannot comment." } } : undefined) },
];

const recorded = [];
const record = (test, said, asked) => {
  if (said.error) delete said.error.cause;
  recorded.push({ name: test.name, method: test.method, input: test.input, answer: said, asked });
  console.log(test.name, said.error ? JSON.stringify(said.error).slice(0, 200) : JSON.stringify(said.ok).slice(0, 100));
};

const upstream = pages();
for (const test of CASES) {
  record(test, await upstream.call(test.method, test.input, test.options, true), upstream.taken());
}
await upstream.dispose();
const failing = [];
for (const test of FAILING) {
  const runner = pages({ change: test.change });
  const answered = await runner.call(test.method, test.input, undefined, true);
  await runner.dispose();
  if (answered.error) delete answered.error.cause;
  failing.push({ name: test.name, method: test.method, input: test.input, answer: answered, asked: runner.taken() });
  console.log(test.name, answered.error ? JSON.stringify(answered.error).slice(0, 200) : "ok");
}

// What the git actions and publishing ask of the provider.
const ran = [];
const gitOutput = (stdout) => ({ exitCode: 0, stdout, stderr: "", stdoutTruncated: false, stderrTruncated: false });
const git = (local) => {
  const note = (method, input, result) =>
    Effect.sync(() => {
      const { cwd: _cwd, operation: _operation, ...rest } = typeof input === "object" ? input : { input };
      ran.push([method, rest]);
      return result;
    });
  return {
    execute: (input) => note("execute", input, gitOutput("")),
    readConfigValue: (_cwd, key) => note("readConfigValue", { key }, "https://git.cafe/acme/web.git"),
    resolvePrimaryRemoteName: () => note("resolvePrimaryRemoteName", {}, "origin"),
    ensureRemote: (input) => note("ensureRemote", input, input.preferredName),
    listLocalBranchNames: () => note("listLocalBranchNames", {}, local),
    fetchRemoteBranch: (input) => note("fetchRemoteBranch", input),
    fetchRemoteTrackingBranch: (input) => note("fetchRemoteTrackingBranch", input),
    setBranchUpstream: (input) => note("setBranchUpstream", input),
    switchRef: (input) => note("switchRef", input, { refName: input.refName }),
  };
};
const context = { provider: { kind: "gitcafe", name: "GitCafe", baseUrl: "https://git.cafe" }, remoteName: "origin", remoteUrl: "https://git.cafe/acme/web.git" };
const temporary = mkdtempSync(join(tmpdir(), "gitcafe-"));
const bodyFile = join(temporary, "body.md");
writeFileSync(bodyFile, "Why it is changed.\n");
const created = { repoId: "repo-new", state: "complete", owner: "acme", name: "new" };
const creating = (url, method) => (method === "POST" && url.pathname === "/api/orgs/acme/repos" ? { status: 201, body: created } : undefined);
const opening = (url, method) => (method === "POST" && url.pathname === `${REPO}/pulls` ? { status: 201, body: { number: 8 } } : undefined);
const FORGE = [
  { name: "the open ones of a branch", method: "listChangeRequests", input: { context, headSelector: "feature/4", state: "open" } },
  { name: "all of a branch of a fork", method: "listChangeRequests", input: { context, headSelector: "fork-owner:feature/3", state: "all" } },
  { name: "one by number", method: "getChangeRequest", input: { context, reference: "#4" } },
  { name: "one by address", method: "getChangeRequest", input: { context, reference: "https://git.cafe/acme/web/pulls/3" } },
  { name: "one that is no reference", method: "getChangeRequest", input: { context, reference: "latest" } },
  { name: "open one", method: "createChangeRequest", input: { context, headSelector: "feature/4", baseRefName: "main", title: "Say more", bodyFile }, change: opening },
  { name: "open one from a fork", method: "createChangeRequest", input: { context, headSelector: "fork-owner:feature/3", baseRefName: "release", title: "Say more", bodyFile }, change: opening },
  { name: "the default branch", method: "getDefaultBranch", input: { context } },
  { name: "the addresses to clone", method: "getRepositoryCloneUrls", input: { repository: "acme/web" } },
  { name: "no such repository", method: "getRepositoryCloneUrls", input: { repository: "acme/none" } },
  { name: "a new repository", method: "createRepository", input: { repository: "acme/new", visibility: "private" }, change: creating },
  { name: "a repository that is blocked", method: "createRepository", input: { repository: "acme/new", visibility: "public" }, change: (url, method) => (method === "POST" ? { status: 201, body: { ...created, state: "blocked" } } : undefined) },
  { name: "a name that is no repository", method: "createRepository", input: { repository: "just-a-name", visibility: "private" } },
  { name: "a checkout", method: "checkoutChangeRequest", input: { context, reference: "4" } },
  { name: "a checkout of none", method: "checkoutChangeRequest", input: { context, reference: "99" } },
  { name: "a checkout of a fork", method: "checkoutChangeRequest", input: { context, reference: "3" } },
  { name: "a checkout again, forced", method: "checkoutChangeRequest", input: { context, reference: "4", force: true }, local: ["feature/4"] },
];
// `cause` is the message of the host's error, which `JSON.stringify` leaves out.
const said = ({ error }, cause) => ({ operation: error.operation, detail: error.detail, ...(cause === undefined ? {} : { cause }) });
const forge = [];
for (const test of FORGE) {
  ran.length = 0;
  const layers = upstreamLayers({ change: test.change, git: git(test.local ?? []) });
  const runtime = ManagedRuntime.make(layers.api.pipe(Layer.provideMerge(NodeServices.layer), Layer.provideMerge(NodeCrypto.layerSecureRandom)));
  let cause;
  const caused = Effect.tapError((error) => Effect.sync(() => (cause = error.cause?.message)));
  const answered = await runtime.runPromise(
    Effect.gen(function* () {
      const provider = yield* Forge.make;
      return yield* outcome(provider[test.method]({ cwd: "/work/app", ...test.input }).pipe(caused));
    }),
  );
  await runtime.dispose();
  const { change: _change, ...rest } = test;
  const { bodyFile: _file, ...input } = rest.input;
  forge.push({
    ...rest,
    input,
    answer: answered.error ? { error: said(answered, cause) } : answered,
    ran: ran.slice(),
    asked: layers.taken(),
  });
  console.log(test.name, answered.error ? answered.error.detail : JSON.stringify(answered.ok).slice(0, 100));
}
rmSync(temporary, { recursive: true });

// The same pull requests, read and answered through the checkout of another
// repository on the host.
project.repositoryIdentity = {
  ...project.repositoryIdentity,
  canonicalKey: "git.cafe/acme/site",
  locator: { ...project.repositoryIdentity.locator, remoteUrl: "https://git.cafe/acme/site.git" },
  name: "site",
  displayName: "acme/site",
};
const elsewhere = [];
for (const test of CASES.filter(({ name }) => ["one pull request", "its conversation", "its changes", "the summary of 4", "a comment"].includes(name))) {
  const runner = pages();
  const answered = await runner.call(test.method, test.input, test.options, true);
  await runner.dispose();
  elsewhere.push({ name: test.name, method: test.method, input: test.input, answer: answered, asked: runner.taken() });
  console.log("elsewhere:", test.name, answered.error ? JSON.stringify(answered.error).slice(0, 200) : "ok");
}
writeExpected("gitcafe_elsewhere", elsewhere);

writeExpected("gitcafe", { api: ORIGIN, pages: recorded, failing, forge });
process.exit(0);
