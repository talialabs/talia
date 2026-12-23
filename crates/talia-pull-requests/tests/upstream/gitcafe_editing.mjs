// What upstream asks GitCafe and answers for the edits of a pull request there
// (its title, body and comments, its reviewers, labels and reactions) and for
// the menus of labels, authors and reviewers (`PullRequestService` over the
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
const Json = await file(`${gitcafe}/gitCafePullRequestJson.ts`);
const Api = await file(`${gitcafe}/GitCafeApi.ts`);
const Credentials = await file(`${gitcafe}/GitCafeCredentials.ts`);
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");

const REPO = "/api/repos/acme/web";
const sha = (digit) => digit.repeat(40);

const local = (handle, over = {}) => ({ kind: "local", actorId: `act-${handle}`, handle, displayName: `${handle} Person`, avatarUrl: `/avatars/${handle}.png`, ...over });
const github = (login, over = {}) => ({ kind: "github", actorId: `gh-${login}`, login, avatarUrl: `https://example.test/${login}.png`, ...over });
const label = (name, color = "ff0000", over = {}) => ({ id: `lab-${name}`, name, color, ...over });

const PULL = {
  id: "pull-4",
  number: 4,
  title: "Change 4",
  state: "open",
  draft: false,
  sourceBranch: "feature/4",
  targetBranch: "main",
  headOid: sha("b"),
  author: local("author-one"),
  createdAt: "2026-01-04T00:00:00.000Z",
  updatedAt: "2026-01-14T00:00:00.000Z",
  version: 3,
  description: "What change 4 does.",
  closedAt: null,
  mergedAt: null,
  sourceRepo: null,
  observedBaseOid: sha("a"),
  mergeRoute: "native",
  lockedAt: null,
  viewerActorId: "act-octo",
  capabilities: { comment: true, review: true, merge: true, edit: true, moderate: true },
};

const LABELS = [label("bug"), label("chore", null), label("Äpfel", "00ff00", { description: "fruit" })];
const REVIEWERS = [
  { id: "act-octo", actor: local("octo") },
  { id: "gh-x", actor: github("x", { accountType: "bot" }) },
];
const CANDIDATES = [
  ...REVIEWERS,
  { id: "act-author-one", actor: local("author-one") },
  { id: "act-two", actor: local("author-two", { avatarUrl: null }) },
  { id: "gone", actor: { kind: "unavailable", actorId: "gone" } },
];
const reaction = (kind, id, value, viewerReactionId = null) => ({ subject: { kind, id }, emoji: { kind: "unicode", value }, count: 1, viewerReactionId, reactors: [local("author-two")] });
const REACTIONS = [
  reaction("pull_request", "pull-4", "👍", "rx1"),
  reaction("pull_request", "pull-4", "👀"),
  reaction("pull_request_comment", "c1", "\u2764", "rx3"),
  reaction("pull_request_comment", "c2", "\u2764\ufe0f"),
  reaction("pull_request_comment", "c3", "🚀", "../../x"),
];
const PEOPLE = [
  { handle: "octo", displayName: "Octo Person", avatarUrl: "/avatars/octo.png" },
  { handle: "author-two", displayName: null, avatarUrl: null },
  { handle: "Zed", avatarUrl: "https://example.test/zed.png" },
];

/** What GitCafe holds, by path and query. */
const answer = (url, method) => {
  const path = url.pathname;
  if (path === "/api/auth/principal") return { body: { actorId: "act-octo", handle: "octo" } };
  if (method !== "GET") {
    if (path === `${REPO}/pulls/4` || path.endsWith("/reviewers") || path.endsWith("/labels")) return { body: { version: 4 } };
    if (path.endsWith("/reactions/") || path.includes("/reactions/")) return { status: method === "POST" ? 201 : 204, body: method === "POST" ? { id: "rx9" } : "" };
    if (path.includes("/comments/")) return { body: { id: "c1" } };
    return { status: 404, body: { title: "Not recorded" } };
  }
  if (path === `${REPO}/labels`) return { body: { items: LABELS, next: null } };
  if (path === `${REPO}/collaborators`) return { body: { items: PEOPLE, next: "more" } };
  if (path === "/api/users") return { body: { items: url.searchParams.get("q") === "nobody" ? [] : PEOPLE, next: null } };
  if (path === `${REPO}/pulls/4`) return { body: PULL };
  if (path === `${REPO}/pulls/4/reviewers`) return { body: { items: REVIEWERS, next: null } };
  if (path === `${REPO}/pulls/4/reviewer-candidates`) return { body: { items: CANDIDATES, next: null } };
  if (path === `${REPO}/pulls/4/labels`) return { body: { items: [label("bug")], next: null } };
  if (path === `${REPO}/pulls/4/reactions/`) return { body: { items: REACTIONS, next: null } };
  if (path.startsWith(`${REPO}/pulls/4/comments/`) && path.endsWith("/detail")) return { body: { id: "c1", version: 7 } };
  return { status: 404, body: { title: "Not found", detail: "No such thing." } };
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

const pages = (change) => {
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
          ...(request.body._tag === "Uint8Array" ? { sent: new TextDecoder().decode(request.body.body) } : {}),
          reply: { status: reply.status ?? 200, body },
        });
        return HttpClientResponse.fromWeb(request, new Response(reply.status === 204 ? null : body, { status: reply.status ?? 200 }));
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
    call: (method, input) =>
      runtime.runPromise(
        Effect.gen(function* () {
          const pullRequests = yield* Service.PullRequestService;
          return yield* pullRequests[method](input).pipe(
            Effect.match({
              onSuccess: (ok) => ({ ok: ok === undefined ? null : JSON.parse(JSON.stringify(ok)) }),
              onFailure: (error) => ({ error: JSON.parse(JSON.stringify(error)) }),
            }),
            Effect.provideService(RateLimit.Interactive, true),
          );
        }),
      ),
    taken: () => asked,
    dispose: () => runtime.dispose(),
  };
};

const reference = { provider: "gitcafe", host: "git.cafe", projectId: "app", repository: "acme/web", number: 4 };
const on = (path, reply, method = "GET") => (url, asked) => (asked === method && url.pathname === path ? reply : undefined);
const pulled = (over) => on(`${REPO}/pulls/4`, { body: { ...PULL, ...over } });
const may = (over) => pulled({ capabilities: { ...PULL.capabilities, ...over } });
const no = (status, detail) => ({ status, body: detail === undefined ? { title: "No" } : { detail } });
const person = (id) => ({ id, kind: "user" });
const react = (content, reacted, subjectId) => ({ ...reference, content, reacted, ...(subjectId === undefined ? {} : { subjectId }) });
const options = (kind, query) => ({ kind, ...(query === undefined ? {} : { query }) });
const CASES = [
  ["a new title", "update", { ...reference, title: "Say more" }],
  ["a new body", "update", { ...reference, body: "Why it is changed." }],
  ["both", "update", { ...reference, title: "Say more", body: "" }],
  ["nothing to change", "update", reference],
  ["maintainer edits", "update", { ...reference, maintainerCanModify: true }],
  ["a title somebody else changed", "update", { ...reference, title: "Say more" }, on(`${REPO}/pulls/4`, no(409, "The pull request changed."), "PATCH")],
  ["a title of one not there", "update", { ...reference, title: "Say more" }, on(`${REPO}/pulls/4`, no(404))],
  ["a comment rewritten", "updateComment", { ...reference, commentId: "c1", kind: "issue-comment", body: "Better." }],
  ["an empty comment", "updateComment", { ...reference, commentId: "c1", kind: "issue-comment", body: "  " }],
  ["a comment id with a slash", "updateComment", { ...reference, commentId: "../../x", kind: "review-comment", body: "Better." }],
  ["a comment not there", "updateComment", { ...reference, commentId: "c99", kind: "issue-comment", body: "Better." }, on(`${REPO}/pulls/4/comments/c99/detail`, no(404))],
  ["a reaction", "setReaction", react("heart", true)],
  ["a reaction already given", "setReaction", react("thumbs-up", true)],
  ["a reaction taken back", "setReaction", react("thumbs-up", false)],
  ["one never given taken back", "setReaction", react("eyes", false)],
  ["a reaction to a comment", "setReaction", react("rocket", true, "c1")],
  ["a heart taken off a comment", "setReaction", react("heart", false, "c1")],
  ["a heart written with its selector", "setReaction", react("heart", false, "c2")],
  ["an unreadable reaction id", "setReaction", react("rocket", false, "c3")],
  ["a reaction refused", "setReaction", react("laugh", true), on(`${REPO}/pulls/4/reactions/`, no(403, "No reactions."), "POST")],
  ["reactions unread", "setReaction", react("laugh", true), on(`${REPO}/pulls/4/reactions/`, no(403))],
  ["who may review", "reviewerCandidates", reference],
  ["more who may review", "reviewerCandidates", reference, on(`${REPO}/pulls/4/reviewer-candidates`, { body: { items: CANDIDATES.slice(3), next: "n" } })],
  ["candidates refused", "reviewerCandidates", reference, on(`${REPO}/pulls/4/reviewer-candidates`, no(403, "scope"))],
  ["candidates of one who may not edit", "reviewerCandidates", reference, may({ edit: false })],
  ["candidates of a closed one", "reviewerCandidates", reference, pulled({ state: "closed" })],
  ["a review asked for", "requestReviewers", { ...reference, reviewers: [person("act-two")], requested: true }],
  ["a request taken back", "requestReviewers", { ...reference, reviewers: [person("act-octo")], requested: false }],
  ["one already asked", "requestReviewers", { ...reference, reviewers: [person("act-octo")], requested: true }],
  ["a review by one who may not edit", "requestReviewers", { ...reference, reviewers: [person("act-two")], requested: true }, may({ edit: false })],
  ["a token without the scope", "requestReviewers", { ...reference, reviewers: [person("act-two")], requested: true }, on(`${REPO}/pulls/4/reviewers`, no(403, "scope"), "PUT")],
  ["reviewers somebody else changed", "requestReviewers", { ...reference, reviewers: [person("act-two")], requested: true }, on(`${REPO}/pulls/4/reviewers`, no(409, "The pull request changed."), "PUT")],
  ["the labels to choose", "labelCandidates", reference],
  ["labels of one who may not edit", "labelCandidates", reference, may({ edit: false })],
  ["labels unread", "labelCandidates", reference, on(`${REPO}/labels`, no(500))],
  ["a label put on", "setLabels", { ...reference, labels: ["chore"], applied: true }],
  ["a label taken off", "setLabels", { ...reference, labels: ["bug"], applied: false }],
  ["a label already on", "setLabels", { ...reference, labels: ["bug"], applied: true }],
  ["a label nobody has", "setLabels", { ...reference, labels: ["nope"], applied: true }],
  ["labels set by one who may not", "setLabels", { ...reference, labels: ["chore"], applied: true }, may({ edit: false })],
  ["labels somebody else changed", "setLabels", { ...reference, labels: ["chore"], applied: true }, on(`${REPO}/pulls/4/labels`, no(409, "The pull request changed."), "PUT")],
  ["the labels of a filter", "filterOptions", options("labels")],
  ["labels matching", "filterOptions", options("labels", " AP ")],
  ["labels refused", "filterOptions", options("labels"), on(`${REPO}/labels`, no(403))],
  ["the authors of a filter", "filterOptions", options("authors")],
  ["one letter", "filterOptions", options("authors", " o ")],
  ["a search for authors", "filterOptions", options("authors", " au ")],
  ["nobody found", "filterOptions", options("authors", "nobody")],
  ["authors unread", "filterOptions", options("authors", "au"), on("/api/users", no(500))],
  ["references", "filterOptions", { kind: "references", sigil: "#" }],
];

const recorded = [];
for (const [name, method, input, change] of CASES) {
  const runner = pages(change);
  const answered = await runner.call(method, input);
  await runner.dispose();
  if (answered.error) delete answered.error.cause;
  recorded.push({ name, method, input, answer: answered, asked: runner.taken() });
  console.log(name, answered.error ? JSON.stringify(answered.error).slice(0, 200) : JSON.stringify(answered.ok).slice(0, 100));
}

// What the pages offer of the edits to each viewer.
const viewers = Object.entries({
  open: {},
  draft: { draft: true },
  closed: { state: "closed" },
  merged: { state: "merged" },
  reader: { capabilities: { comment: false, review: false, merge: false, edit: false, moderate: false } },
  editor: { capabilities: { comment: false, review: false, merge: false, edit: true, moderate: false } },
}).map(([name, over]) => {
  const { requestReviewers, labels, editChangeRequest } = Json.toViewerPermissions({ ...PULL, ...over });
  return { name, over, permissions: { requestReviewers, labels, editChangeRequest } };
});
writeExpected("gitcafe_editing", { cases: recorded, viewers });
process.exit(0);
