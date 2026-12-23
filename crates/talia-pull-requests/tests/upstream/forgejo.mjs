// What `pullRequests.*` asks a Forgejo server and answers for a project on it
// (`PullRequestService` over the Forgejo provider, its CLI mocked at `api`).
// Projects and answers are invented.

import { Effect, Layer, ManagedRuntime, Option, RateLimit, tickStore } from "./harness.mjs";
import { file, pkg, writeExpected } from "./lib.mjs";

const PubSub = await pkg("effect/PubSub");
const NodeCrypto = await pkg("@effect/platform-node/NodeCrypto");
const Spawner = await pkg("effect/process");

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
const Provider = await file("packages/source-control-forgejo/src/server/ForgejoPullRequestProvider.ts");
const Cli = await file("packages/source-control-forgejo/src/server/ForgejoCli.ts");

const HOST = "forgejo.example.test";
const project = {
  id: "app",
  title: "app",
  workspaceRoot: "/work/app",
  repositoryIdentity: {
    canonicalKey: `${HOST}/acme/app`,
    locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://${HOST}/acme/app.git` },
    provider: "forgejo",
    owner: "acme",
    name: "app",
    displayName: "acme/app",
  },
  scripts: [],
};

export const REPO = "repos/acme/app";
export const HEAD = "b".repeat(40);
export const BASE = "a".repeat(40);
export const author = { login: "author-one", full_name: "Author One", avatar_url: "https://example.test/a.png" };
export const me = { login: "octo", full_name: "", avatar_url: "" };
export const repository = {
  full_name: "acme/app",
  permissions: { push: true, admin: false },
  allow_merge_commits: true,
  allow_squash_merge: false,
  allow_rebase: true,
  allow_rebase_update: false,
};
const bug = { id: 1, name: "bug", color: "d73a4a", description: "" };
const docs = { id: 2, name: "docs", color: "0075ca", description: "Words" };
const team = { id: 9, name: "team/alpha", color: "ededed", description: "Whose it is" };
export const pull = (number, over = {}) => ({
  number,
  title: `Change ${number}`,
  body: `What change ${number} does.`,
  html_url: `https://${HOST}/acme/app/pulls/${number}`,
  user: author,
  state: "open",
  merged: false,
  mergeable: true,
  is_locked: false,
  head: { ref: `feature/${number}`, label: `feature/${number}`, sha: HEAD, repo: repository },
  base: { ref: "main", label: "main", sha: BASE, repo: repository },
  merge_base: BASE,
  created_at: "2026-01-01T01:00:00+01:00",
  updated_at: `2026-01-02T00:00:0${number}Z`,
  closed_at: null,
  merged_at: null,
  merge_commit_sha: null,
  merged_by: null,
  additions: 3,
  deletions: 1,
  changed_files: 2,
  labels: [],
  requested_reviewers: null,
  ...over,
});
export const FOUR = pull(4, { labels: [bug, team], requested_reviewers: [me, null] });
export const THREE = pull(3, {
  title: "WIP: Change 3",
  user: me,
  mergeable: false,
  merge_base: "c".repeat(40),
  head: { ref: "refs/pull/3/head", label: "gone", sha: HEAD, repo: repository },
});
const MERGED = pull(2, {
  state: "closed",
  merged: true,
  merged_by: me,
  merged_at: "2026-01-02T00:00:02Z",
  closed_at: "2026-01-02T00:00:02Z",
});
const CLOSED = pull(1, { state: "closed", closed_at: "2026-01-02T00:00:01Z" });

export const comment = (id, body, over = {}) => ({
  id,
  body,
  user: author,
  created_at: `2026-01-01T12:00:0${id % 10}Z`,
  updated_at: `2026-01-01T12:00:0${id % 10}Z`,
  html_url: `https://${HOST}/acme/app/pulls/4#issuecomment-${id}`,
  ...over,
});

/** The pages of the open list have one row each when `paged`. */
let paged = false;
let broken = false;

export const answer = (method, path) => {
  const [at, query = ""] = path.split("?");
  const params = new URLSearchParams(query);
  const page = Number(params.get("page") ?? "1");
  const rows = (items, more = false) => ({ body: items, more });
  if (method !== "GET") return { body: null, status: method === "DELETE" ? 204 : 201 };
  if (at === "user") return { body: me };
  if (at === REPO) return { body: repository };
  if (at === `${REPO}/pulls`) {
    if (params.get("state") === "closed") return rows([MERGED, CLOSED]);
    if (params.get("poster") === "nobody") return { status: 400, body: { message: "user does not exist" } };
    if (!paged) return rows([FOUR, THREE]);
    if (broken && page === 2) return { status: 503, body: { message: "Temporarily unavailable" } };
    return page === 1 ? rows([FOUR], true) : rows(page === 2 ? [THREE] : []);
  }
  if (at === `${REPO}/pulls/4`) return { body: FOUR };
  if (at === `${REPO}/pulls/3`) return { body: THREE };
  if (at === `${REPO}/pulls/4.diff`) return { text: "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-one\n+two\n" };
  if (at === `${REPO}/statuses/${HEAD}`) {
    return rows([
      { id: 2, context: "ci/build", status: "success", description: "Done", target_url: "/acme/app/actions/1", updated_at: "2026-01-01T02:00:00Z" },
      { id: 1, context: "ci/build", status: "pending", description: null, target_url: null, updated_at: "2026-01-01T01:00:00Z" },
      { id: 3, context: "style", status: "warning", description: "", target_url: "", updated_at: "2026-01-01T02:00:00Z" },
    ]);
  }
  if (at === `${REPO}/branches/main`) return { body: { enable_status_check: true, status_check_contexts: ["ci/*", "deploy"] } };
  if (at === `${REPO}/issues/4/timeline`) return rows([{ type: "comment" }, null, { type: "pull_scheduled_merge" }]);
  if (at === `${REPO}/issues/3/timeline`) return rows([]);
  if (at === `${REPO}/issues/4/comments`) return { body: [comment(11, "Looks right."), comment(15, "Again.", { updated_at: "2026-01-01T13:00:00Z" })] };
  if (at === `${REPO}/pulls/4/reviews`) {
    return rows([
      { id: 7, body: "Fine", user: author, state: "REQUEST_CHANGES", submitted_at: "2026-01-01T12:00:03Z", html_url: `https://${HOST}/acme/app/pulls/4#issuecomment-13`, comments_count: 1 },
      { id: 8, body: "", user: me, state: "PENDING", submitted_at: "2026-01-01T12:00:04Z", comments_count: 1 },
    ]);
  }
  if (at === `${REPO}/pulls/4/reviews/7/comments`) {
    return { body: [comment(12, "This line.", { path: "a", position: 0, original_position: 4, commit_id: HEAD, original_commit_id: BASE, resolver: null })] };
  }
  if (at === `${REPO}/pulls/4/commits`) {
    return rows([
      { sha: HEAD, author: null, commit: { message: "A change\n\nWhy.", author: { name: "Author One" }, committer: { date: "2026-01-01T00:00:00Z" } }, parents: [{ sha: BASE }], stats: { additions: 3, deletions: 1 } },
    ]);
  }
  if (at === `${REPO}/issues/4/reactions`) return rows([{ content: "heart", user: me }, { content: "heart", user: author }]);
  if (at === `${REPO}/issues/comments/11/reactions`) return { body: [{ content: "+1", user: author }] };
  if (/\/issues\/comments\/\d+\/reactions$/.test(at)) return { body: null };
  if (at === `${REPO}/labels`) return rows([bug, docs]);
  if (at === "orgs/acme/labels") return rows([team, { id: 10, name: "docs", color: "000000" }]);
  return { status: 404, body: { message: "not found" } };
};

export const serve = ({ change, viewed } = {}) => {
  let asked = [];
  const api = (input) => {
    const method = input.method ?? "GET";
    const reply = change?.(method, input.path) ?? answer(method, input.path);
    asked.push({ method, path: input.path, ...(input.body === undefined ? {} : { body: input.body }), reply });
    const status = reply.status ?? 200;
    if (status >= 300) {
      const reason = status === 404 ? "not-found" : status === 401 ? "authentication" : undefined;
      return Effect.fail(
        new Cli.ForgejoCliError({
          command: "gt",
          cwd: input.cwd,
          // `ForgejoCli.api`'s own words.
          detail:
            status === 404
              ? "Forgejo repository or pull request was not found."
              : status === 401
                ? "Forgejo denied access. Check this server's `gt auth status` credentials and permissions."
                : `Forgejo API request failed (HTTP ${status}): ${JSON.stringify(reply.body)}`,
          ...(reason === undefined ? {} : { reason }),
          httpStatus: status,
        }),
      );
    }
    return Effect.succeed({
      exitCode: Spawner.ChildProcessSpawner.ExitCode(0),
      stdout: reply.text ?? JSON.stringify(reply.body),
      stderr: `HTTP/1.1 ${status}\nLink: <x>; rel=${reply.more ? "next" : "last"}\n`,
      stdoutTruncated: false,
      stderrTruncated: false,
      stdoutInvalidUtf8: false,
    });
  };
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
      Layer.provide(Layer.mock(Cli.ForgejoCli)({ api })),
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
      Layer.provide(Layer.mock(Viewed.PullRequestFilesViewedRepository)(viewed ?? {})),
      Layer.provide(
        Layer.succeed(ReadCache.PullRequestReadCache, {
          get: (_key, lookup) => lookup,
          invalidate: () => Effect.void,
        }),
      ),
      Layer.provide(NodeCrypto.layerSecureRandom),
    ),
  );
  const call = (use) =>
    runtime.runPromise(
      Effect.gen(function* () {
        const pullRequests = yield* Service.PullRequestService;
        return yield* use(pullRequests).pipe(
          Effect.match({
            onSuccess: (ok) => ({ ok: ok === undefined ? null : ok }),
            onFailure: (error) => ({ error: JSON.parse(JSON.stringify(error)) }),
          }),
        );
      }),
    );
  return {
    call,
    taken: () => {
      const now = asked;
      asked = [];
      return now;
    },
    dispose: () => runtime.dispose(),
  };
};

const listed = { state: "open" };
export const reference = { provider: "forgejo", host: HOST, projectId: "app", repository: "acme/app", number: 4 };
const carried = { ...listed, limit: 1, cursors: { [`${HOST} acme/app`]: "2026-01-02T00:00:04.000Z|1|4" } };
export const CASES = [
  { name: "the open ones", method: "list", input: listed },
  { name: "the merged ones", method: "list", input: { state: "merged" } },
  { name: "filtered by a label and by checks", method: "list", input: { state: "open", filters: { labels: [["BUG"]], checks: "passing", draft: "hide" } } },
  { name: "by someone who is not there", method: "list", input: { state: "open", filters: { author: "nobody" } } },
  { name: "a first slice", method: "list", input: { ...listed, limit: 1 }, paged: true },
  { name: "the slice after it", method: "list", input: carried, paged: true },
  { name: "a slice that fails", method: "list", input: carried, paged: true, broken: true },
  { name: "one pull request", method: "detail", input: reference },
  { name: "the viewer's own draft", method: "detail", input: { ...reference, number: 3 } },
  { name: "one that is not there", method: "detail", input: { ...reference, number: 77 } },
  { name: "its conversation", method: "activity", input: reference },
  { name: "its changes", method: "diff", input: reference },
  { name: "what a hover shows", method: "preview", input: reference },
  { name: "a hover on one that is not there", method: "preview", input: { ...reference, number: 77 } },
  ...[4, 3, 77].map((number) => ({ name: `the summary of ${number}`, method: "summary", input: { ...reference, number }, options: { bypassCache: true } })),
  { name: "the labels to choose from", method: "labelCandidates", input: reference },
  { name: "a label put on", method: "setLabels", input: { ...reference, labels: ["docs"], applied: true } },
  { name: "labels taken off", method: "setLabels", input: { ...reference, labels: ["bug", "team/alpha"], applied: false } },
  { name: "a label that is not there", method: "setLabels", input: { ...reference, labels: ["nothing"], applied: true } },
];

if (process.argv[1].endsWith("/forgejo.mjs")) {
  const recorded = [];
  for (const test of CASES) {
    // Each case starts with nothing held.
    const upstream = serve();
    paged = test.paged === true;
    broken = test.broken === true;
    const said = await upstream.call((pullRequests) => pullRequests[test.method](test.input, test.options));
    recorded.push({ ...test, answer: said, asked: upstream.taken() });
    console.log(test.name, said.error ? JSON.stringify(said.error).slice(0, 300) : "ok");
    await upstream.dispose();
  }
  writeExpected("forgejo", recorded);

  // Files ticked as viewed, which the server keeps for this host.
  const VIEW_DIFF = [
    "diff --git a/src/a.ts b/src/a.ts\nindex 1111111..2222222 100644\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-one\n+two\n",
    "diff --git a/src/b.ts b/src/b.ts\nindex 3333333..4444444 100644\n--- a/src/b.ts\n+++ b/src/b.ts\n@@ -1 +1 @@\n-one\n+two\n",
    "diff --git a/src/gone.ts b/src/gone.ts\ndeleted file mode 100644\nindex 5555555..0000000\n--- a/src/gone.ts\n+++ /dev/null\n@@ -1 +0,0 @@\n-was\n",
  ].join("");
  const scope = { provider: "forgejo", host: HOST, repository: `${HOST}/acme/app`, number: 4, viewer: "octo" };
  const mark = (path, revision) => ({ ...scope, path, revision });
  const MARKS = [mark("src/a.ts", "2222222"), mark("src/b.ts", "3333333"), mark("src/gone.ts", ""), mark("old.ts", null), mark("not-in-it.ts", "7777777")];
  const seen = { method: "filesViewed", input: reference };
  const tick = (files) => ({ method: "setFilesViewed", input: { ...reference, files } });
  const unshown = (path) => ({ path, viewed: true });
  const patched = (reply) => (method, path) => (path === `${REPO}/pulls/4.diff` ? reply : undefined);
  const patch = patched({ text: VIEW_DIFF });
  const VIEWED = [
    { name: "ticked and unticked", change: patch, steps: [tick([unshown("src/a.ts"), { path: "src/b.ts", viewed: true, revision: "abc1234" }, unshown("src/gone.ts"), unshown("not-in-it.ts")]), seen, tick([{ path: "src/a.ts", viewed: false }]), seen] },
    { name: "the head moved", marks: MARKS, change: patch, steps: [seen] },
    { name: "the patch cannot be read", marks: MARKS, change: patched({ status: 500, body: {} }), steps: [seen, tick([unshown("new.ts")]), seen] },
    { name: "the reader cannot be told", change: (method, path) => (path === "user" ? { status: 401, body: {} } : undefined), steps: [seen, tick([unshown("src/a.ts")])] },
  ];
  const viewed = [];
  for (const { change, marks = [], ...test } of VIEWED) {
    const rows = structuredClone(marks);
    const reader = serve({ change, viewed: tickStore(rows) });
    const steps = [];
    for (const step of test.steps) {
      const answered = await reader.call((pullRequests) => pullRequests[step.method](step.input));
      if (answered.error) delete answered.error.cause;
      steps.push({ ...step, answer: answered });
      console.log(test.name, step.method, JSON.stringify(answered).slice(0, 300));
    }
    await reader.dispose();
    viewed.push({ name: test.name, marks, steps, rows, asked: reader.taken() });
  }
  writeExpected("forgejo_viewed", viewed);

  // The same pull requests, read and answered through the checkout of another
  // repository on the host.
  project.repositoryIdentity = JSON.parse(JSON.stringify(project.repositoryIdentity).replaceAll("acme/app", "acme/site").replace('"name":"app"', '"name":"site"'));
  const elsewhere = [];
  for (const test of CASES.filter(({ name }) => ["one pull request", "its conversation", "its changes", "the summary of 4", "a label put on"].includes(name))) {
    const upstream = serve();
    paged = broken = false;
    const said = await upstream.call((pullRequests) => pullRequests[test.method](test.input, test.options));
    elsewhere.push({ ...test, answer: said, asked: upstream.taken() });
    console.log("elsewhere:", test.name, said.error ? JSON.stringify(said.error).slice(0, 300) : "ok");
    await upstream.dispose();
  }
  writeExpected("forgejo_elsewhere", elsewhere);
}
