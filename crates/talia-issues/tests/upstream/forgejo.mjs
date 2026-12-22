// Upstream's `IssueService` over its Forgejo tracker, the CLI mocked at `api`:
// what each step answers, as it goes on the wire, and what was asked of the
// server with what it said. Projects, people and answers are invented.

import { file, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const Option = await pkg("effect/Option");
const Schema = await pkg("effect/Schema");
const ManagedRuntime = await pkg("effect/ManagedRuntime");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const Spawner = await pkg("effect/process");

const server = "apps/server/src";
const Service = await file(`${server}/issue/IssueService.ts`);
const Registry = await file(`${server}/issue/IssueTrackerRegistry.ts`);
const Secrets = await file(`${server}/auth/ServerSecretStore.ts`);
const Bindings = await file(`${server}/persistence/IssueTrackerBindings.ts`);
const Projects = await file(`${server}/project/ProjectService.ts`);
const Identities = await file(`${server}/project/RepositoryIdentityResolver.ts`);
const Cli = await file("packages/source-control-forgejo/src/server/ForgejoCli.ts");
const ForgejoIssues = await file("packages/source-control-forgejo/src/server/ForgejoIssueTracker.ts");
const Contracts = await file("packages/contracts/src/issue.ts");

const HOST = "forgejo.example.test";
const identity = (path) => ({
  canonicalKey: `${HOST}/${path}`,
  locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://${HOST}/${path}.git` },
  provider: "forgejo",
  owner: path.split("/")[0],
  name: path.split("/")[1],
  displayName: path,
});
const project = (id, path) => ({
  id,
  title: `Project ${id}`,
  workspaceRoot: `/work/${id}`,
  repositoryIdentity: identity(path),
  defaultModelSelection: null,
  scripts: [],
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-01T00:00:00.000Z",
});
// `acme` is an organization; `solo` a person, who has no labels of its own.
const projects = [project("p1", "acme/app"), project("p2", "solo/tool")];

const me = { login: "octo", full_name: "", avatar_url: "" };
const ada = { login: "ada", full_name: "Ada Lee", avatar_url: "https://example.test/ada.png" };
const bob = { login: "bob" };
const bug = { id: 1, name: "bug", color: "d73a4a", description: "" };
const docs = { id: 2, name: "docs", color: "0075ca", description: "Words" };
const team = { id: 9, name: "team/alpha", color: "ededed", description: "Whose it is" };

const issue = (number, over = {}) => ({
  number,
  title: `Issue ${number}`,
  body: `Body ${number}.`,
  html_url: `https://${HOST}/acme/app/issues/${number}`,
  user: ada,
  state: "open",
  created_at: "2026-03-01T01:00:00+02:00",
  updated_at: `2026-03-0${number % 9}T10:00:00Z`,
  closed_at: null,
  assignees: [bob],
  labels: [bug],
  comments: 2,
  ...over,
});
const SEVEN = issue(7, { labels: [bug, docs], assignees: [bob, me] });
const EIGHT = issue(8, { state: "closed", closed_at: "2026-03-08T12:00:00+01:00", user: null, assignees: null, labels: null, comments: undefined, body: null });
const MINE = issue(6, { user: me, is_locked: true });
const PULL = issue(5, { pull_request: { merged: false } });

const comment = (id, body, over = {}) => ({
  id,
  body,
  user: ada,
  created_at: new Date(Date.UTC(2026, 2, 2, 10, 0, id % 1000)).toISOString(),
  html_url: `https://${HOST}/acme/app/issues/7#issuecomment-${id}`,
  ...over,
});
const conversation = [comment(11, "First."), comment(12, "Second.", { user: null, html_url: "" })];
const long = Array.from({ length: 53 }, (_, index) => comment(100 + index, `Note ${index}`));

const entry = (id, type, over = {}) => ({ id, type, user: ada, created_at: "2026-03-02T00:00:00Z", ...over });
const cites = (number, repository, over = {}) => ({ number, html_url: `https://${HOST}/x/pulls/${number}`, repository: repository === null ? null : { full_name: repository }, ...over });
const timeline = [
  entry(1, "label", { body: "1", label: bug }),
  entry(2, "label", { body: "", label: docs }),
  entry(3, "close"),
  entry(4, "reopen", { user: null }),
  null,
  entry(5, "assignees", { assignee: bob }),
  entry(6, "assignees", { assignee: bob, removed_assignee: true }),
  entry(7, "change_title", { new_title: "New title" }),
  entry(8, "comment", { body: "not an event" }),
  entry(9, "pull_ref", { ref_issue: cites(21, "acme/app", { pull_request: { merged: false } }) }),
  entry(10, "pull_ref", { ref_issue: cites(21, "acme/app", { pull_request: { merged: false } }) }),
  entry(11, "pull_ref", { ref_issue: cites(50, "acme/api", { pull_request: { merged: true } }) }),
  entry(12, "pull_ref", { ref_issue: cites(22, null, { pull_request: { merged: false } }) }),
  entry(13, "pull_ref", { ref_issue: cites(23, "acme/gone", { pull_request: { merged: false } }) }),
  entry(14, "issue_ref", { ref_issue: cites(3, "acme/app") }),
  entry(15, "commit_ref"),
];

const pull = (number, over = {}) => ({ number, title: `Change ${number}`, html_url: `https://${HOST}/acme/app/pulls/${number}`, state: "open", merged: false, ...over });

const templates = [
  { file_name: ".forgejo/ISSUE_TEMPLATE/bug.md", name: " Bug report ", about: "Something broke", title: "[Bug] ", content: "Steps:", labels: ["bug"], assignees: null },
  { file_name: ".forgejo/ISSUE_TEMPLATE/idea.MD", name: "  ", content: null },
  { file_name: ".forgejo/ISSUE_TEMPLATE/form.yaml", name: "Form" },
];

/** What the next answers are like, for the cases that need it. */
let mood = {};

const answer = (method, path) => {
  const [at, query = ""] = path.split("?");
  const params = new URLSearchParams(query);
  const page = Number(params.get("page") ?? "1");
  const rows = (items, more = false) => ({ body: items, more });
  if (mood.fail !== undefined) return { fail: mood.fail };
  if (method !== "GET") {
    if (at === "repos/acme/app/issues" && method === "POST") return { status: 201, body: issue(31) };
    return { status: method === "DELETE" ? 204 : 201, body: null };
  }
  if (at === "user") return { body: me };
  const found = at.match(/^repos\/([^/]+\/[^/]+)(.*)$/);
  if (at === "orgs/acme/labels") return rows([team, { id: 10, name: "docs", color: "000000" }]);
  if (found === null) return { status: 404 };
  const [, repository, rest] = found;
  if (rest === "") {
    return {
      body: {
        full_name: repository,
        permissions: { push: repository === "acme/app", admin: false },
        ...(mood.issuesOff ? { has_issues: false } : {}),
        ...(mood.archived ? { archived: true } : {}),
        ...(mood.external ? { external_tracker: { external_tracker_url: "https://example.test" } } : {}),
      },
    };
  }
  if (rest === "/issues") {
    if (mood.noIssues) return { status: 404 };
    if (repository === "solo/tool") return rows([issue(2, { html_url: `https://${HOST}/solo/tool/issues/2`, updated_at: "2026-03-03T00:00:00Z" })]);
    if (params.get("q") === "paged") return page === 1 ? rows([SEVEN], true) : rows([EIGHT]);
    return rows([SEVEN, PULL, EIGHT, MINE]);
  }
  if (rest === "/issues/7") return { body: SEVEN };
  if (rest === "/issues/6") return { body: MINE };
  if (rest === "/issues/5") return { body: PULL };
  if (rest === "/issues/7/timeline") return page === 1 ? { body: timeline, total: timeline.length } : rows([]);
  if (rest === "/issues/6/timeline") return { body: null };
  if (rest === "/issues/7/reactions") return rows([{ content: "heart", user: me }, { content: "heart", user: ada }, { content: "+1", user: null }, { content: "confused", user: bob }, { content: "nothing", user: bob }]);
  if (rest === "/issues/6/reactions") return rows([]);
  if (rest === "/issues/7/comments") return { body: mood.long ? long : conversation };
  if (rest === "/issues/6/comments") return { body: null };
  if (rest === "/issues/comments/11/reactions") return rows([{ content: "laugh", user: ada }]);
  if (/^\/issues\/comments\/\d+\/reactions$/.test(rest)) return { body: null };
  if (rest === "/pulls/21") return { body: pull(21, { title: "WIP: Change 21" }) };
  if (rest === "/pulls/22") return { body: pull(22, { state: "closed", draft: false }) };
  if (rest === "/pulls/50") return { body: pull(50, { state: "closed", merged: true, draft: true }) };
  if (rest === "/issue_templates") return rows(templates);
  if (rest === "/issue_config") return mood.config ?? { body: { blank_issues_enabled: false } };
  if (rest === "/labels") return rows(repository === "acme/app" ? [bug, docs] : [bug]);
  if (rest === "/assignees") return rows([ada, me, { login: "" }]);
  return { status: 404 };
};

let asked = [];
/** `ForgejoCli.api`'s own words and reasons for what a server refuses. */
const SAID = {
  missing: { detail: "Install Forgejo CLI (`fj` 0.6 or later) or Gitea CLI (`gt` 2.0 or later) and retry.", reason: "missing-cli" },
  signedOut: { detail: "Forgejo denied access. Check this server's `gt auth status` credentials and permissions.", reason: "authentication", status: 401 },
  limited: { detail: "Forgejo API rate limit exceeded.", reason: "rate-limit", status: 429 },
  down: { detail: "Forgejo API request failed (HTTP 503): {\"message\":\"down\"}", status: 503, body: { message: "down" } },
};

const api = (input) => {
  const method = input.method ?? "GET";
  const reply = answer(method, input.path);
  asked.push({ method, path: input.path, ...(input.body === undefined ? {} : { body: input.body }), reply });
  const refuse = (detail, reason, httpStatus) =>
    Effect.fail(
      new Cli.ForgejoCliError({
        command: "gt",
        cwd: input.cwd,
        detail,
        ...(reason === undefined ? {} : { reason }),
        ...(httpStatus === undefined ? {} : { httpStatus }),
      }),
    );
  if (reply.fail !== undefined) {
    const said = SAID[reply.fail];
    reply.status = said.status;
    reply.body = said.body;
    return refuse(said.detail, said.reason, said.status);
  }
  const status = reply.status ?? 200;
  if (status === 404) return refuse("Forgejo repository or pull request was not found.", "not-found", 404);
  const total = reply.total === undefined ? "" : `x-total-count: ${reply.total}\n`;
  const link = reply.more === undefined ? "" : `link: <x>; rel=${reply.more ? "next" : "last"}\n`;
  return Effect.succeed({
    exitCode: Spawner.ChildProcessSpawner.ExitCode(0),
    stdout: JSON.stringify(reply.body ?? null),
    stderr: `HTTP/1.1 ${status}\n${link}${total}`,
    stdoutTruncated: false,
    stderrTruncated: false,
    stdoutInvalidUtf8: false,
  });
};

const registry = Layer.effect(
  Registry.IssueTrackerRegistry,
  Effect.gen(function* () {
    return Registry.fromTrackers([yield* ForgejoIssues.make]);
  }),
).pipe(Layer.provide(Layer.mock(Cli.ForgejoCli)({ api })));

const layer = Service.layer.pipe(
  Layer.provide(registry),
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

const steps = [];
// Each step starts with nothing held.
const step = async (method, input, like = {}) => {
  mood = like;
  asked = [];
  const runtime = ManagedRuntime.make(layer);
  const answer = await runtime.runPromise(
    Effect.gen(function* () {
      const issues = yield* Service.IssueService;
      return yield* issues[method](input);
    }).pipe(
      Effect.match({
        onSuccess: (value) => ({ ok: ANSWERS[method] === undefined ? null : plain(Schema.encodeSync(ANSWERS[method])(value)) }),
        onFailure: (error) => ({ error: plain(Schema.encodeSync(IssueFailure)(error)) }),
      }),
    ),
  );
  await runtime.dispose();
  steps.push({ method, input, answer, asked });
  console.log(method, JSON.stringify(input).slice(0, 90), answer.error ? JSON.stringify(answer.error).slice(0, 200) : "ok");
};

const ref = (projectId = "p1") => ({
  projectId,
  tracker: "forgejo",
  host: HOST,
  scope: projectId === "p1" ? "acme/app" : "solo/tool",
});
const at = (key, projectId) => ({ ...ref(projectId), key });
const only = { projectId: "p1" };
const cursors = (cursor) => ({ ...only, state: "open", cursors: { [`${HOST} acme/app`]: cursor } });

await step("list", { state: "open" });
await step("list", { ...only, state: "closed", involvement: "assigned", assignee: "bob", query: " fix it ", labels: ["bug", "docs"], sort: "created" });
await step("list", { ...only, state: "all", involvement: "assigned" });
await step("list", { ...only, state: "open", involvement: "authored", limit: 100 });
await step("list", { ...only, state: "open", involvement: "mentioned", query: "a&b c" });
await step("list", { ...only, state: "open", limit: 2 });
await step("list", { ...only, state: "open", limit: 2, cursors: { [`${HOST} acme/app`]: "1:0:7,8" } });
await step("list", { ...only, state: "open", query: "paged" });
await step("list", { ...only, state: "open", query: "paged", cursors: { [`${HOST} acme/app`]: "2:1" } });
await step("list", cursors("02"));
await step("list", { ...only, state: "open" }, { noIssues: true, issuesOff: true });
await step("list", { ...only, state: "open" }, { noIssues: true, external: true });
await step("list", { ...only, state: "open" }, { noIssues: true });
for (const fail of ["missing", "signedOut", "limited", "down"]) await step("list", { ...only, state: "open" }, { fail });

await step("detail", at("7"));
await step("detail", at("6"));
await step("detail", at("6"), { archived: true });
await step("detail", at("7"), { long: true });
await step("detail", at("5"));
for (const key of ["404", "abc", "07"]) await step("detail", at(key));
await step("detail", at("7"), { fail: "down" });

await step("comments", { ...at("7"), cursor: `${Date.UTC(2026, 2, 2, 10, 0, 103)}.103` }, { long: true });
await step("comments", { ...at("7"), cursor: `${Date.UTC(2026, 2, 2, 10, 0, 12)}.999` });
await step("comments", { ...at("7"), cursor: "x" });

await step("templates", ref());
await step("templates", ref(), { config: { status: 404 } });
await step("templates", ref(), { config: { body: "no" } });
await step("candidates", ref());
await step("candidates", ref("p2"));

await step("create", { ...ref(), title: "New", body: "Words", labels: ["docs", "team/alpha", "bug"], assignees: ["ada"] });
await step("create", { ...ref(), title: "New", body: "", labels: ["nothing"], assignees: [] });
await step("comment", { ...at("7"), body: "Said" });
await step("comment", { ...at("x"), body: "Said" });
await step("update", { ...at("7"), title: "Renamed", labels: ["bug"], assignees: ["ada"] });
await step("update", { ...at("7"), body: "" });
await step("update", { ...at("7"), labels: [] });
await step("update", { ...at("7"), title: "Not written", labels: ["nothing"] });
await step("setState", { ...at("7"), state: "Closed" });
await step("setState", { ...at("7"), state: "Open" });
await step("setState", { ...at("7"), state: "Reopened" });
await step("react", { ...at("7"), content: "hooray", reacted: true });
await step("react", { ...at("7"), content: "thumbs-up", reacted: false });
await step("react", { ...at("7"), subjectId: "11", content: "heart", reacted: true });
await step("react", { ...at("7"), subjectId: "gid://11", content: "laugh", reacted: true });

writeExpected("forgejo", { projects: projects.map(({ id, repositoryIdentity }) => ({ id, repositoryIdentity })), steps });
