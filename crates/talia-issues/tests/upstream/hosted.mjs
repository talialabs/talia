// Upstream's `IssueService` over its GitCafe and TanStack Source trackers, with
// their own API clients and logins. Only the network, the two CLIs, the
// settings and the environment are made up here: each step records what was
// answered as it goes on the wire, every request with its token and what the
// host said, and every CLI run. Hosts are never reached; every token, person
// and project is invented.

import { file, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const Option = await pkg("effect/Option");
const Schema = await pkg("effect/Schema");
const ManagedRuntime = await pkg("effect/ManagedRuntime");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const PlatformError = await pkg("effect/PlatformError");
const HttpClient = await pkg("effect/http/HttpClient");
const HttpClientResponse = await pkg("effect/http/HttpClientResponse");

const server = "apps/server/src";
const Service = await file(`${server}/issue/IssueService.ts`);
const Registry = await file(`${server}/issue/IssueTrackerRegistry.ts`);
const Secrets = await file(`${server}/auth/ServerSecretStore.ts`);
const Bindings = await file(`${server}/persistence/IssueTrackerBindings.ts`);
const Projects = await file(`${server}/project/ProjectService.ts`);
const Identities = await file(`${server}/project/RepositoryIdentityResolver.ts`);
const Host = await file("packages/source-control-core/src/server/SourceControlHost.ts");
const HostProcess = await file("packages/shared/src/HostProcess.ts");
const gitcafe = "packages/source-control-gitcafe/src/server";
const CafeCredentials = await file(`${gitcafe}/GitCafeCredentials.ts`);
const CafeApi = await file(`${gitcafe}/GitCafeApi.ts`);
const CafeIssues = await file(`${gitcafe}/GitCafeIssueTracker.ts`);
const tanstack = "packages/source-control-tanstack-source/src/server";
const SrcCredentials = await file(`${tanstack}/TanStackSourceCredentials.ts`);
const SrcApi = await file(`${tanstack}/TanStackSourceApi.ts`);
const SrcIssues = await file(`${tanstack}/TanStackSourceIssueTracker.ts`);
const Contracts = await file("packages/contracts/src/issue.ts");

const CAFE = "git.cafe";
const SOURCE = "source.tanstack.com";

const identity = (provider, host, path) => ({
  canonicalKey: `${host}/${path}`,
  locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://${host}/${path}.git` },
  provider,
  owner: path.split("/")[0],
  name: path.split("/")[1],
  displayName: path,
});
const project = (id, repositoryIdentity) => ({
  id,
  title: `Project ${id}`,
  workspaceRoot: `/work/${id}`,
  repositoryIdentity,
  defaultModelSelection: null,
  scripts: [],
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-01T00:00:00.000Z",
});
const projects = [
  project("cafe", identity("gitcafe", CAFE, "acme/app")),
  project("src", identity("tanstack-source", SOURCE, "acme/app")),
  project("stage", identity("gitcafe", "staging.git.cafe", "acme/app")),
];

// ---- what GitCafe answers ----

const local = { kind: "local", actorId: "a-1", handle: "octo", displayName: "Oc To", avatarUrl: "/avatars/octo.png" };
const mirrored = { kind: "github", actorId: "g-2", login: "ada", avatarUrl: "https://example.test/ada.png", accountType: "User" };
const robot = { kind: "github", actorId: "g-3", login: "builder", avatarUrl: null, accountType: "bot" };
const nobody = { kind: "unavailable", actorId: "x-4" };
const cafeBot = { kind: "local", actorId: "a-5", handle: "helper", displayName: null, avatarUrl: null, bot: true };

const cafeIssue = (number, over = {}) => ({
  number,
  title: `  Issue ${number} `,
  description: `Body ${number}.`,
  stateType: "started",
  author: mirrored,
  createdAt: "2026-03-01T01:00:00+02:00",
  updatedAt: `2026-03-0${number % 9}T10:00:00.000Z`,
  closedAt: null,
  labels: [{ name: "bug", color: "d73a4a" }],
  assignees: [{ actor: local }, { actor: nobody }],
  extra: true,
  ...over,
});
const cafeIssues = [
  cafeIssue(7, { labels: [{ name: "Bug", color: "d73a4a" }, { name: "docs", color: null }] }),
  cafeIssue(8, { stateType: "canceled", closedAt: "2026-03-08T12:00:00+01:00", author: nobody, assignees: [{ actor: cafeBot }], labels: [], description: null }),
  cafeIssue(9, { stateType: "completed", closedAt: "2026-03-09T00:00:00Z", author: robot, assignees: [{ actor: mirrored }] }),
];
const cafeComment = (id, body, author = local) => ({ id, author, body, createdAt: "2026-03-02T10:00:00.000Z" });

const cafeAnswer = (method, url, mood) => {
  const at = url.pathname.slice("/api".length);
  const after = url.searchParams.get("after");
  if (at === "/auth/principal") return { body: { actorId: "a-1", handle: "octo" } };
  if (at === "/repos/acme/app/issues/") {
    if (mood.loop) return { body: { items: [cafeIssues[0]], next: after ?? "again" } };
    if (after === "p2") return { body: { items: [cafeIssues[2]], next: null } };
    return { body: { items: cafeIssues, next: mood.more ? "p2" : null } };
  }
  if (at === "/repos/acme/app/labels") {
    if (mood.noLabels) return { status: 500, body: { title: "Labels are away" } };
    if (after === "l2") return { body: { items: [{ id: "L2", name: "Docs", color: null }], next: null } };
    return { body: { items: [{ id: "L1", name: "bug", color: "d73a4a" }], next: "l2" } };
  }
  if (at === "/repos/acme/app/issues/7") return { body: cafeIssues[0] };
  if (at === "/repos/acme/app/issues/8") return { body: cafeIssues[1] };
  if (at === "/repos/acme/app/issues/7/comments/") {
    if (mood.noComments) return { status: 403, body: { detail: "Not yours." } };
    if (after === "c2") return { body: { items: [cafeComment("c-3", "Third.", nobody)], next: null } };
    return { body: { items: [cafeComment("c-1", "First."), cafeComment("c-2", "Second.", mirrored)], next: "c2" } };
  }
  if (at === "/repos/acme/app/issues/8/comments/") return { body: { items: [], next: null } };
  return { status: 404, body: { detail: "No such thing." } };
};

// ---- what TanStack Source answers ----

const day = (number) => Date.UTC(2026, 2, number, 12, 0, 0);
const row = (number, state, over = {}) => ({
  number,
  title: `Issue ${number}`,
  state,
  author: "ada",
  labels: ["bug"],
  assignees: ["octo"],
  comments: 1,
  createdAt: day(number),
  ...over,
});
/** Two pages of each state, newest first. */
const LISTED = {
  open: {
    "": { items: [row(20, "open", { labels: ["bug", "docs"] }), row(17, "open", { moderation: "hidden" }), row(15, "open", { assignees: [{ username: "Octo" }, "bob"], title: "  " })], next: "open two/+" },
    "open two/+": { items: [row(11, "open", { author: "helper[bot]", assignees: [], comments: undefined }), row(3, "open", { author: null, labels: undefined, assignees: undefined })], next: null },
  },
  closed: {
    "": { items: [row(19, "closed", { moderation: "visible" }), row(16, "closed", { labels: ["docs", "bug"], author: "  " })], next: "c2" },
    c2: { items: [row(12, "closed"), row(4, "closed")], next: null },
  },
};

const timeline = [
  { id: 101, comment: "First.", author: "bob", at: day(2) },
  { event: "labeled", actor: "octo", at: day(3) },
  { event: "head_updated", actor: "octo", at: day(3) },
  { event: "linked_from", at: day(4) },
  { event: "referenced", actor: null, at: day(5) },
  { event: "closed", actor: "ada", at: day(6) },
  { id: 102, comment: null, author: null, at: day(7), moderation: "visible" },
  { id: 103, comment: "Hidden.", author: "eve", at: day(30), moderation: "spam" },
  { comment: "No id.", at: day(8) },
];
const detail = (number, over = {}) => ({
  ...row(number, "open"),
  kind: "issue",
  body: `Body ${number}.`,
  timeline,
  next: "t2",
  fixedBy: [
    { number: 31, title: "Fix it", state: "merged" },
    { number: 32, title: " ", state: "draft" },
    { number: 33, title: "Given up", state: "closed" },
  ],
  ...over,
});

const srcAnswer = (method, url, mood) => {
  const at = url.pathname.slice("/api/v1".length);
  if (at === "/user") return mood.stranger ? { status: 401, body: { message: "Who?" } } : { body: { username: "octo" } };
  if (method !== "GET") {
    if (mood.refused) return { status: 403, body: { error: "You may not." } };
    if (at === "/repos/acme/app/issues" && method === "POST") return { status: 201, body: { number: 41 } };
    return { status: 204 };
  }
  if (at === "/repos/acme/app/issues") {
    const page = url.searchParams.get("cursor") ?? "";
    return { body: LISTED[url.searchParams.get("state")][page] };
  }
  if (at === "/repos/acme/app/labels") return { body: [{ name: "bug", color: "d73a4a", description: "Broken" }, { name: "docs", color: null }] };
  if (at === "/repos/acme/app/issues/7") {
    if (url.searchParams.get("cursor") === "t2") return { body: detail(7, { timeline: [{ id: 104, comment: "Later.", author: "octo", at: day(9) }], next: null }) };
    return { body: detail(7, mood.locked ? { locked: true, body: null, comments: undefined, fixedBy: undefined, next: null } : {}) };
  }
  if (at === "/repos/acme/app/issues/8") return { body: detail(8, { kind: "pull" }) };
  if (at === "/repos/acme/app/issues/9") return { status: 301, headers: { location: "/api/v1/repos/acme/app/issues/7" } };
  if (at === "/repos/acme/app/issues/10") return { status: 301, headers: { location: "https://elsewhere.example.test/api/v1/issues/7" } };
  if (at === "/repos/acme/app/issues/11") return { status: 302, headers: { location: "/login" } };
  if (at === "/repos/acme/app/issues/12") return { body: { number: 12 } };
  return { status: 404, body: { error: "No such thing." } };
};

// ---- the run ----

let asked = [];
let ran = [];
let mood = {};
/** The environment, the settings and the CLIs of the step being run. */
let env = {};
let settings = {};
let clis = {};

const http = Layer.succeed(
  HttpClient.HttpClient,
  HttpClient.make((request, url) =>
    Effect.sync(() => {
      const method = request.method;
      const forced = mood.status === undefined ? undefined : { status: mood.status, body: mood.body, headers: mood.headers };
      const reply = forced ?? (url.hostname === SOURCE ? srcAnswer : cafeAnswer)(method, url, mood);
      const status = reply.status ?? 200;
      const body = request.body._tag === "Uint8Array" ? JSON.parse(new TextDecoder().decode(request.body.body)) : undefined;
      const text = reply.text ?? (reply.body === undefined ? "" : JSON.stringify(reply.body));
      asked.push({
        method,
        url: url.href,
        authorization: request.headers.authorization,
        ...(body === undefined ? {} : { body }),
        reply: { status, ...(reply.headers === undefined ? {} : { headers: reply.headers }), body: text },
      });
      return HttpClientResponse.fromWeb(
        request,
        new Response(status === 204 ? null : text, { status, headers: reply.headers ?? {} }),
      );
    }),
  ),
);

const run = (input) => {
  const said = clis[input.command] ?? { missing: true };
  // The account asked for may be signed out while the CLI's own is not.
  const account = input.args[input.args.indexOf("--user") + 1];
  const reply = input.args.includes("--user") ? (said.accounts?.[account] ?? { exit: 1 }) : said;
  ran.push({
    program: input.command,
    args: input.args,
    env: input.env,
    ...(input.stdin === undefined ? {} : { stdin: input.stdin }),
    reply,
  });
  if (reply.missing)
    return Effect.fail({
      _tag: "VcsProcessSpawnError",
      cause: PlatformError.systemError({ _tag: "NotFound", module: "ChildProcess", method: "spawn" }),
    });
  if (reply.exit !== undefined) return Effect.fail({ _tag: "VcsProcessExitError" });
  if (reply.late) return Effect.fail({ _tag: "VcsProcessTimeoutError", timeoutMs: 10_000 });
  if (reply.broken) return Effect.fail({ _tag: "VcsProcessStdinWriteError" });
  return Effect.succeed({ exitCode: 0, stdout: reply.stdout, stderr: "", stdoutTruncated: false, stderrTruncated: false });
};

const host = Layer.mock(Host.SourceControlHost)({
  process: { run },
  settings: {
    get: Effect.sync(() => settings),
    getWithSecrets: () => Effect.sync(() => settings),
  },
});

const registry = () =>
  Layer.effect(
    Registry.IssueTrackerRegistry,
    Effect.gen(function* () {
      return Registry.fromTrackers([yield* CafeIssues.make, yield* SrcIssues.make]);
    }),
  ).pipe(
    Layer.provide(Layer.mergeAll(CafeApi.layer, SrcApi.layer)),
    Layer.provide(Layer.mergeAll(CafeCredentials.layer, SrcCredentials.layer)),
    Layer.provide(host),
    Layer.provide(http),
    Layer.provide(Layer.succeed(HostProcess.Environment, env)),
    Layer.provide(Layer.succeed(HostProcess.WorkingDirectory, "/work/server")),
  );

const layer = () =>
  Service.layer.pipe(
    Layer.provide(registry()),
    Layer.provide(Layer.mock(Secrets.ServerSecretStore)({ get: () => Effect.succeed(Option.none()) })),
    Layer.provide(
      Layer.mock(Bindings.IssueTrackerBindingsRepository)({
        list: () => Effect.succeed(new Map()),
        listAccounts: Effect.succeed([]),
      }),
    ),
    Layer.provide(
      Layer.mock(Projects.ProjectService)({
        listShells: () => Effect.succeed(projects),
        getShell: (id) => Effect.succeed(Option.fromNullishOr(projects.find((each) => each.id === id))),
      }),
    ),
    Layer.provide(Layer.mock(Identities.RepositoryIdentityResolver)({ resolve: () => Effect.succeed(null) })),
    Layer.provide(NodeServices.layer),
  );

const ANSWERS = {
  list: Contracts.IssueListResult,
  detail: Contracts.IssueDetail,
  comments: Contracts.IssueCommentsPage,
  templates: Contracts.IssueTemplateList,
  candidates: Contracts.IssueCandidates,
  create: Contracts.IssueCreateResult,
};
const IssueFailure = Schema.Union([Contracts.IssueUnavailableError, Contracts.IssueOperationError]);
const plain = (value) => JSON.parse(JSON.stringify(value, (key, each) => (key === "cause" ? undefined : each)));

const CAFE_CLI = { stdout: "protocol=https\nusername=octo\npassword=cafe-cli-token\r\n" };
const SRC_CLI = { stdout: "src-cli-token\n" };
const SIGNED_IN = { env: {}, settings: { sourceControlHosts: {}, secretProviders: {} }, clis: { cafe: CAFE_CLI, src: SRC_CLI } };

const steps = [];
// Each step starts with nothing held.
const step = async (method, input, like = {}) => {
  mood = like;
  env = like.env ?? SIGNED_IN.env;
  settings = like.settings ?? SIGNED_IN.settings;
  clis = like.clis ?? SIGNED_IN.clis;
  asked = [];
  ran = [];
  const runtime = ManagedRuntime.make(layer());
  const answer = await runtime.runPromise(
    Effect.gen(function* () {
      const issues = yield* Service.IssueService;
      // What only the agents' tools ask takes its arguments one by one.
      return yield* Array.isArray(input) ? issues[method](...input) : issues[method](input);
    }).pipe(
      Effect.match({
        onSuccess: (value) => ({
          ok: ANSWERS[method] !== undefined ? plain(Schema.encodeSync(ANSWERS[method])(value)) : value === undefined ? null : plain(value),
        }),
        onFailure: (error) => ({ error: plain(Schema.encodeSync(IssueFailure)(error)) }),
      }),
    ),
  );
  await runtime.dispose();
  steps.push({ method, input, env, settings, answer, asked, ran });
  console.log(method, JSON.stringify(input).slice(0, 90), answer.error ? JSON.stringify(answer.error).slice(0, 220) : "ok", asked.length, ran.length);
  return answer;
};

const hostOf = { cafe: CAFE, src: SOURCE, stage: "staging.git.cafe" };
const trackerOf = { cafe: "gitcafe", src: "tanstack-source", stage: "gitcafe" };
const ref = (projectId) => ({ projectId, tracker: trackerOf[projectId], host: hostOf[projectId], scope: "acme/app" });
const at = (projectId, key) => ({ ...ref(projectId), key });
const list = (projectId, over = {}) => ({ projectId, state: "open", ...over });
const next = (projectId, answer) => ({ cursors: { [`${hostOf[projectId]} acme/app`]: answer.ok.nextCursors[`${hostOf[projectId]} acme/app`] } });

// GitCafe's lists.
await step("list", list("cafe"));
await step("list", list("cafe", { state: "closed", involvement: "assigned", assignee: "octo", query: " fix a&b ", labels: ["bug", "docs"], sort: "created", limit: 2 }));
await step("list", list("cafe", { state: "all", involvement: "authored", limit: 100 }));
await step("list", list("cafe", { involvement: "mentioned" }));
await step("list", list("cafe", { labels: ["bug", "nothing"] }));
await step("list", list("cafe", { labels: ["docs"] }), { noLabels: true });
const first = await step("list", list("cafe"), { more: true });
await step("list", { ...list("cafe"), ...next("cafe", first) });
await step("list", { ...list("cafe"), cursors: { [`${CAFE} acme/app`]: "again" } }, { loop: true });
await step("list", list("stage"));

// Its one issue, and what it will not do.
await step("detail", at("cafe", "7"));
await step("detail", at("cafe", "8"));
await step("detail", at("cafe", "7"), { noComments: true });
for (const key of ["404", "abc", "07", "12345678901"]) await step("detail", at("cafe", key));
await step("comments", { ...at("cafe", "7"), cursor: "c2" });
await step("create", { ...ref("cafe"), title: "New", body: "Words", labels: [], assignees: [] });
await step("comment", { ...at("cafe", "7"), body: "Said" });
await step("update", { ...at("cafe", "7"), title: "Renamed" });
await step("update", { ...at("cafe", "7"), labels: ["bug"] });
await step("setState", { ...at("cafe", "7"), state: "Closed" });
await step("react", { ...at("cafe", "7"), content: "heart", reacted: true });
await step("templates", ref("cafe"));
await step("candidates", ref("cafe"));

// TanStack Source's lists: two states, merged, a page at a time.
let page = await step("list", list("src", { state: "all", limit: 3 }));
for (let turn = 0; turn < 4 && page.ok?.nextCursors?.[`${SOURCE} acme/app`] !== undefined; turn++)
  page = await step("list", { ...list("src", { state: "all", limit: 3 }), ...next("src", page) });
await step("list", list("src"));
await step("list", list("src", { state: "closed", query: " a&b c ", labels: ["bug", "docs"], involvement: "assigned", limit: 1 }));
await step("list", list("src", { involvement: "assigned", assignee: "bob" }));
await step("list", list("src", { involvement: "authored", assignee: "bob" }));
await step("list", list("src", { involvement: "mentioned" }));
await step("list", { ...list("src"), cursors: { [`${SOURCE} acme/app`]: "nonsense" } });
await step("list", { ...list("src", { state: "all" }), cursors: { [`${SOURCE} acme/app`]: "_~open:-~closed:pYzI" } });

// Its issue.
await step("detail", at("src", "7"));
await step("detail", at("src", "7"), { locked: true });
await step("detail", at("src", "7"), { stranger: true });
await step("detail", at("src", "8"));
for (const key of ["9", "10", "11", "12", "404", "abc", "07"]) await step("detail", at("src", key));
await step("comments", { ...at("src", "7"), cursor: "t2" });
await step("candidates", ref("src"));
await step("templates", ref("src"));
await step("create", { ...ref("src"), title: "New", body: "Words", labels: ["bug"], assignees: ["ada"] });
await step("create", { ...ref("src"), title: "New", body: " ", labels: [], assignees: [] });
await step("comment", { ...at("src", "7"), body: "Said" });
await step("comment", { ...at("src", "x"), body: "Said" });
await step("update", { ...at("src", "7"), title: "Renamed", body: "", labels: [], assignees: ["ada"] });
await step("update", { ...at("src", "7"), labels: ["bug"] });
await step("setState", { ...at("src", "7"), state: "Closed" });
await step("setState", { ...at("src", "7"), state: "Open" });
await step("setState", { ...at("src", "7"), state: "Done" });
await step("comment", { ...at("src", "7"), body: "Said" }, { refused: true });
await step("react", { ...at("src", "7"), content: "heart", reacted: true });

// What the hosts refuse.
for (const [project, key] of [["cafe", "7"], ["src", "7"]]) {
  for (const refusal of [
    { status: 401, body: { detail: "Bad token", error: "Bad token" } },
    { status: 403, body: { title: "Forbidden here", message: "Forbidden here" } },
    { status: 429, body: {}, headers: { "retry-after": "30" } },
    { status: 404, body: undefined },
    { status: 500, body: { detail: `  a\n  long ${"x".repeat(400)}`, error: `  a\n  long ${"x".repeat(400)}` } },
    { status: 502, body: { detail: 5, error: 5 } },
  ]) await step("detail", at(project, key), refusal);
  await step("list", list(project), { status: 200, body: { items: "none" } });
}

// The logins.
const cli = (cafe, src) => ({ cafe, src });
const saved = (hosts) => ({ sourceControlHosts: hosts, secretProviders: { vault: { kind: "x", label: " The vault " } } });
for (const project of ["cafe", "src", "stage"]) {
  for (const clis of [
    cli({ missing: true }, { missing: true }),
    cli({ exit: 1 }, { exit: 1 }),
    cli({ late: true }, { late: true }),
    cli({ broken: true }, { broken: true }),
    cli({ stdout: "username=octo\n" }, { stdout: " \n" }),
  ]) await step("list", list(project), { clis });
  await step("list", list(project), { env: { CAFE_TOKEN: " cafe-env ", SRC_TOKEN: "src-env" }, clis: cli({ missing: true }, { missing: true }) });
  await step("list", list(project), { env: { CAFE_TOKEN: "cafe-env", CAFE_HOST: "https://staging.git.cafe/api", SRC_TOKEN: "src-env", SRC_HOST: "Elsewhere.example.test" } });
  await step("list", list(project), { env: { CAFE_TOKEN: "cafe-env", CAFE_HOST: "GIT.cafe", SRC_TOKEN: "src-env", SRC_HOST: " SOURCE.tanstack.com " } });
}
const tokens = saved({ gitcafe: { token: " cafe-saved " }, "tanstack-source": { tokens: { [SOURCE]: " src-saved " } } });
for (const project of ["cafe", "src", "stage"]) await step("list", list(project), { settings: tokens, env: { CAFE_TOKEN: "cafe-env", SRC_TOKEN: "src-env" } });
const references = saved({ gitcafe: { token: { provider: "vault", reference: "a/b" } }, "tanstack-source": { tokens: { [SOURCE]: { provider: "gone", reference: "a/b" } } } });
await step("list", list("cafe"), { settings: references });
await step("list", list("src"), { settings: references });
await step("list", list("src"), { settings: saved({ "tanstack-source": { hosts: { [SOURCE]: { enabled: false } } } }) });
const chosen = saved({ "tanstack-source": { hosts: { [SOURCE]: { account: "work" } } } });
await step("list", list("src"), { settings: chosen, clis: cli(CAFE_CLI, { ...SRC_CLI, accounts: { work: { stdout: "src-work-token\n" } } }) });
await step("list", list("src"), { settings: chosen });
await step("list", list("src"), { settings: chosen, clis: cli(CAFE_CLI, { exit: 1 }) });

// What the agents' tools ask: which tracker holds a key, the issue a URL
// names and what a link keeps.
await step("projectScope", ["cafe", {}]);
await step("projectScope", ["src", { key: "7", scope: " ACME/app " }]);
await step("resolveUrl", ["https://git.cafe/Acme/App/issues/7"]);
await step("resolveUrl", ["https://staging.git.cafe/acme/app/issues/7#comment-1", "cafe"]);
await step("resolveUrl", ["https://git.cafe/other/lib/issues/3", "cafe"]);
await step("resolveUrl", ["https://source.tanstack.com/@acme/app/issues/7", "src"]);
await step("resolveUrl", ["https://source.tanstack.com/%40other/lib/issues/3"]);
await step("linkMetadata", [at("cafe", "7")]);
await step("linkMetadata", [at("src", "7")]);
await step("linkMetadata", [at("src", "404")]);

writeExpected("hosted", { projects, steps });
