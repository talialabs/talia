// What upstream asks GitCafe and answers for the logs of a pull request's
// checks and for running failed ones again (`PullRequestService.checkLogs` and
// `rerunChecks` over the GitCafe provider). Projects, checks and logs are
// invented; every request is answered by the script.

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
const head = "b".repeat(40);
const person = { kind: "local", actorId: "act-a", handle: "author-one", displayName: "Author", avatarUrl: "/avatars/a.png" };

const PULL = {
  id: "pull-4",
  number: 4,
  title: "Change 4",
  state: "open",
  draft: false,
  sourceBranch: "feature/4",
  targetBranch: "main",
  headOid: head,
  author: person,
  createdAt: "2026-01-04T00:00:00.000Z",
  updatedAt: "2026-01-14T00:00:00.000Z",
  version: 3,
  description: "What it does.",
  closedAt: null,
  mergedAt: null,
  sourceRepo: null,
  observedBaseOid: "a".repeat(40),
  mergeRoute: "native",
  lockedAt: null,
  viewerActorId: "act-octo",
  capabilities: { comment: true, review: true, merge: true, edit: true, moderate: true },
};

const run = (id) => `https://git.cafe/acme/web/actions/runs/${id}`;
const mirrored = (id) => `https://github.com/acme/web/runs/${id}`;
const check = (id, name, detailsUrl, conclusion = "failure") => ({ id: String(id), name, status: "completed", conclusion, detailsUrl, provider: "github", githubApp: "actions", summary: `${name} said` });
const CHECKS = [
  check(1, "Test", mirrored(555)),
  check(2, "Test 2", "https://github.com/acme/web/actions/runs/1/job/556"),
  check(3, "Build", run("actwfrun_abc")),
  check(4, "Build arm", run("actwfrun_abc"), "cancelled"),
  check(5, "Release", run("actwfrun_def")),
  check(6, "vercel", "https://ci.example.test/6"),
  check(7, "No address", null),
  check(8, "Lint", mirrored(557), "success"),
];
const LOGS = {
  555: { content: "install\ntest\n\u001b[31mFAIL\u001b[0m a.test.ts\ndone\n", truncated: false },
  556: { content: "only the end\n", truncated: true },
  557: { content: "", truncated: false },
};

const answer = (url, method) => {
  const path = url.pathname;
  if (path === "/api/auth/principal") return { body: { actorId: "act-octo", handle: "octo" } };
  if (method === "POST" && /\/actions\/runs\/[^/]+\/rerun$/.test(path)) return { body: {} };
  if (method !== "GET") return { status: 404, body: { title: "Not recorded" } };
  if (path === `${REPO}/pulls/4`) return { body: PULL };
  if (path === `${REPO}/commits/${head}/checks`) return { body: { items: CHECKS, next: null } };
  if (path === `${REPO}/pulls/4/status`) return { body: { merge: { conflicts: "none", fastForward: true, strategies: ["merge"], permitted: true, reasons: [], blockers: [] }, checks: { pending: 0, failing: 1, total: 1 } } };
  if (path === `${REPO}/pulls/4/changes`) return { body: { version: 3, headOid: head, comparisonBaseOid: "a".repeat(40), items: [], next: null } };
  if (path === `${REPO}/pulls/4/reviewers` || path === `${REPO}/pulls/4/labels`) return { body: { items: [], next: null } };
  const log = new RegExp(`^${REPO}/ci/github/checks/(\\d+)/log$`).exec(path);
  if (log && LOGS[log[1]]) return { body: LOGS[log[1]] };
  return { status: 404, body: { title: "Not found", detail: "GitCafe has no such log." } };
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

const runner = (change) => {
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
          ...(request.body._tag === "Uint8Array" ? { sent: new TextDecoder().decode(request.body.body) } : {}),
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
              onSuccess: (ok) => ({ ok: JSON.parse(JSON.stringify(ok)) }),
              onFailure: (error) => {
                const { cause: _cause, ...rest } = JSON.parse(JSON.stringify(error));
                return { error: rest };
              },
            }),
          );
        }),
      ),
    taken: () => asked,
    dispose: () => runtime.dispose(),
  };
};

const reference = { provider: "gitcafe", host: "git.cafe", projectId: "app", repository: "acme/web", number: 4 };
const logs = (over) => ({ method: "checkLogs", input: { ...reference, tailLines: 3, ...over } });
const rerun = (over) => ({ method: "rerunChecks", input: { ...reference, ...over } });
const status = (code, on, body = { title: "No" }) => (url) => (url.pathname.endsWith(on) ? { status: code, body } : undefined);
const passing = (url) => (url.pathname.endsWith("/checks") ? { body: { items: CHECKS.slice(7), next: null } } : undefined);
const CASES = [
  { name: "the logs of what failed", ...logs() },
  { name: "the whole log", ...logs({ check: "Test", tailLines: 200 }) },
  { name: "a name in another case", ...logs({ check: " TEST 2 " }) },
  { name: "an empty log", ...logs({ check: "Lint" }) },
  { name: "a log of a run of its own", ...logs({ check: "Build" }) },
  { name: "a check elsewhere", ...logs({ check: "vercel" }) },
  { name: "a check without an address", ...logs({ check: "No address" }) },
  { name: "a name that is none", ...logs({ check: "nothing" }) },
  { name: "nothing failed", ...logs(), change: passing },
  { name: "a log that is not there", ...logs({ check: "Test" }), change: status(404, "/555/log", { detail: "Gone." }) },
  { name: "a log that is forbidden", ...logs({ check: "Test" }), change: status(403, "/555/log") },
  { name: "a log the host fails on", ...logs({ check: "Test" }), change: status(500, "/555/log") },
  { name: "an unreadable log", ...logs({ check: "Test" }), change: (url) => (url.pathname.endsWith("/555/log") ? { body: { content: "x" } } : undefined) },
  { name: "a log the token may not ask for", ...logs({ check: "Test" }), change: status(401, "/555/log") },
  { name: "a log that is limited", ...logs({ check: "Test" }), change: status(429, "/555/log") },
  { name: "checks that are refused", ...logs(), change: status(401, "/checks") },
  { name: "what failed runs again", ...rerun() },
  { name: "one run again", ...rerun({ check: "Release" }) },
  { name: "one on the mirror", ...rerun({ check: "Test" }) },
  { name: "one elsewhere", ...rerun({ check: "vercel" }) },
  { name: "nothing to run again", ...rerun(), change: passing },
  { name: "a run that is refused", ...rerun(), change: status(403, "/actwfrun_def/rerun", { detail: "This token cannot re-run." }) },
  { name: "runs that are refused", ...rerun(), change: status(409, "/rerun", { title: "Still running" }) },
  { name: "a token that may not run", ...rerun(), change: status(401, "/rerun") },
  { name: "too many reruns", ...rerun(), change: status(429, "/rerun") },
];

const recorded = [];
for (const { change, ...test } of CASES) {
  const upstream = runner(change);
  const answered = await upstream.call(test.method, test.input);
  await upstream.dispose();
  recorded.push({ ...test, answer: answered, asked: upstream.taken() });
  console.log(test.name, JSON.stringify(answered).slice(0, 200));
}
writeExpected("gitcafe_logs", { cases: recorded });
process.exit(0);
