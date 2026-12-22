// Upstream's `IssueTrackerConnections` and `IssueService` over its Linear and
// Jira trackers, on one secret store and one set of bindings: what each step of
// one sitting in Settings and on the issues page answers, as it goes on the
// wire, and what the trackers were asked. Keys, people and sites are invented.

import { adfCases, markdownCases } from "./adf-cases.mjs";
import { file, pkg, writeExpected } from "./lib.mjs";
import { JIRA_KEY, JIRA_SITE, LINEAR_KEY, LINEAR_KEY_2, jira, linear } from "./tracker-fixtures.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const Option = await pkg("effect/Option");
const Schema = await pkg("effect/Schema");
const ManagedRuntime = await pkg("effect/ManagedRuntime");
const NodeCrypto = await pkg("@effect/platform-node/NodeCrypto");
const { HttpClient, HttpClientResponse } = await pkg("effect/http");

const server = "apps/server/src";
const Service = await file(`${server}/issue/IssueService.ts`);
const Connections = await file(`${server}/issue/IssueTrackerConnections.ts`);
const Registry = await file(`${server}/issue/IssueTrackerRegistry.ts`);
const Host = await file(`${server}/issue/IssueTrackerHostLive.ts`);
const Secrets = await file(`${server}/auth/ServerSecretStore.ts`);
const Bindings = await file(`${server}/persistence/IssueTrackerBindings.ts`);
const Projects = await file(`${server}/project/ProjectService.ts`);
const Identities = await file(`${server}/project/RepositoryIdentityResolver.ts`);
const Linear = await file("packages/issue-tracker-linear/src/server/driver.ts");
const Jira = await file("packages/issue-tracker-jira/src/server/driver.ts");
const Adf = await file("packages/issue-tracker-jira/src/server/adf.ts");
const Contracts = await file("packages/contracts/src/issue.ts");

const exchanges = [];
const http = Layer.succeed(
  HttpClient.HttpClient,
  HttpClient.make((request) =>
    Effect.sync(() => {
      const url = new URL(request.url);
      for (const [key, value] of request.urlParams) url.searchParams.append(key, value);
      const seen = {
        method: request.method,
        url: url.href,
        authorization: request.headers["authorization"] ?? null,
        body: request.body._tag === "Uint8Array" ? JSON.parse(new TextDecoder().decode(request.body.body)) : null,
      };
      const reply = (url.hostname === "api.linear.app" ? linear : jira)(seen);
      exchanges.push({ request: seen, reply });
      const status = reply.status ?? 200;
      const text = reply.body === null ? null : typeof reply.body === "string" ? reply.body : JSON.stringify(reply.body);
      return HttpClientResponse.fromWeb(
        request,
        new Response(status === 204 ? null : text, { status, headers: { "content-type": "application/json", ...reply.headers } }),
      );
    }),
  ),
);

const stored = new Map();
const secrets = Layer.mock(Secrets.ServerSecretStore)({
  get: (name) => Effect.succeed(Option.fromNullishOr(stored.get(name))),
  set: (name, value) => Effect.sync(() => void stored.set(name, value)),
  remove: (name) => Effect.sync(() => void stored.delete(name)),
});

const bound = new Map();
const added = [];
const bindings = Layer.mock(Bindings.IssueTrackerBindingsRepository)({
  list: (projectId) =>
    Effect.sync(() => new Map([...bound].filter(([id]) => projectId === undefined || id === projectId).sort())),
  set: ({ projectId, binding }) =>
    Effect.sync(() => void (binding === null ? bound.delete(projectId) : bound.set(projectId, binding))),
  removeAccount: ({ tracker, accountId }) =>
    Effect.sync(() => {
      for (const [id, binding] of bound) {
        if (binding.tracker === tracker && (binding.accountId ?? null) === accountId) bound.delete(id);
      }
      const at = added.findIndex((each) => each.tracker === tracker && each.accountId === accountId);
      if (at >= 0) added.splice(at, 1);
    }),
  listAccounts: Effect.sync(() => [...added]),
  addAccount: ({ tracker, accountId }) => Effect.sync(() => void added.push({ tracker, accountId })),
});

const project = (id) => ({
  id,
  title: `Project ${id}`,
  workspaceRoot: `/work/${id}`,
  repositoryIdentity: null,
  defaultModelSelection: null,
  scripts: [],
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-01T00:00:00.000Z",
});
const projects = [project("p1"), project("p2"), project("p3")];

const registry = Layer.effect(
  Registry.IssueTrackerRegistry,
  Effect.gen(function* () {
    return Registry.fromTrackers([yield* Linear.make, yield* Jira.make]);
  }),
).pipe(Layer.provide(Host.layer), Layer.provide(secrets), Layer.provide(http));

const layer = Layer.merge(Service.layer, Connections.layer).pipe(
  Layer.provide(registry),
  Layer.provide(secrets),
  Layer.provide(bindings),
  Layer.provide(
    Layer.mock(Projects.ProjectService)({
      listShells: () => Effect.succeed(projects),
      getShell: (id) => Effect.succeed(Option.fromNullishOr(projects.find((each) => each.id === id))),
    }),
  ),
  Layer.provide(Layer.mock(Identities.RepositoryIdentityResolver)({ resolve: () => Effect.succeed(null) })),
  Layer.provide(NodeCrypto.layer),
);
const runtime = ManagedRuntime.make(layer);

const ISSUES = {
  list: Contracts.IssueListResult,
  detail: Contracts.IssueDetail,
  comments: Contracts.IssueCommentsPage,
  templates: Contracts.IssueTemplateList,
  candidates: Contracts.IssueCandidates,
  create: Contracts.IssueCreateResult,
};
const IssueFailure = Schema.Union([Contracts.IssueUnavailableError, Contracts.IssueOperationError]);
const plain = (value) => JSON.parse(JSON.stringify(value, (key, each) => (key === "cause" ? undefined : each)));
// A connection failure keeps `cause`: what upstream sends of it is recorded to be seen.
const whole = (value) => (value === undefined ? null : JSON.parse(JSON.stringify(value)));

const answerOf = (effect, ok, failure) =>
  runtime.runPromise(
    effect.pipe(
      Effect.match({
        onSuccess: (value) => ({ ok: ok(value) }),
        onFailure: (error) => ({ error: failure(error) }),
      }),
    ),
  );

const run = (method, input) => {
  if (method.startsWith("trackers.")) {
    const name = method.slice("trackers.".length);
    const schema = { list: Contracts.IssueTrackerConnectionList, connect: Contracts.IssueTrackerConnection }[name];
    return answerOf(
      Effect.gen(function* () {
        const service = yield* Connections.IssueTrackerConnections;
        return yield* name === "list" ? service.list : service[name](input);
      }),
      (value) => (schema === undefined ? null : whole(Schema.encodeSync(schema)(value))),
      (error) => whole(Schema.encodeSync(Contracts.IssueTrackerConnectionError)(error)),
    );
  }
  return answerOf(
    Effect.gen(function* () {
      const issues = yield* Service.IssueService;
      return yield* issues[method](input);
    }),
    (value) => (ISSUES[method] === undefined ? null : plain(Schema.encodeSync(ISSUES[method])(value))),
    (error) => plain(Schema.encodeSync(IssueFailure)(error)),
  );
};

const steps = [];
const step = async (method, input = {}) => {
  const answer = await run(method, input);
  steps.push({ method, input, answer });
  return answer;
};

const ref = (projectId, tracker, scope) => ({ projectId, tracker, host: tracker === "linear" ? "linear.app" : "atlassian.net", scope });
const at = (projectId, tracker, scope, key) => ({ ...ref(projectId, tracker, scope), key });
const jiraFields = { site: "acme", email: "grace@example.com" };

await step("trackers.list");
await step("trackers.connect", { tracker: "trello", token: "x" });
await step("trackers.connect", { tracker: "linear", token: "lin_api_wrong" });
await step("trackers.connect", { tracker: "jira", token: JIRA_KEY });
await step("trackers.connect", { tracker: "jira", token: JIRA_KEY, fields: { site: "http://acme.atlassian.net", email: "grace@example.com" } });
await step("trackers.connect", { tracker: "linear", token: null, addAccount: true });
await step("trackers.connect", { tracker: "linear", accountId: "nobody", token: LINEAR_KEY });
await step("trackers.connect", { tracker: "linear", token: LINEAR_KEY });
await step("trackers.connect", { tracker: "linear", token: LINEAR_KEY, addAccount: true });
const second = await step("trackers.connect", { tracker: "linear", token: LINEAR_KEY_2, addAccount: true });
const accountId = second.ok.accountId;
await step("trackers.connect", { tracker: "jira", token: JIRA_KEY, fields: { ...jiraFields, extra: "dropped" } });
await step("trackers.bindProject", { projectId: "p1", binding: { tracker: "linear", scope: "ENG", additionalScopes: ["OPS"] } });
await step("trackers.bindProject", { projectId: "p2", binding: { tracker: "jira", scope: "ENG" } });
await step("trackers.bindProject", { projectId: "p3", binding: { tracker: "linear", accountId, scope: "ENG" } });
await step("trackers.bindProject", { projectId: "p3", binding: { tracker: "linear", accountId: "nobody", scope: "ENG" } });
await step("trackers.bindProject", { projectId: "p3", binding: { tracker: "github", scope: "a/b" } });
await step("trackers.list");

await step("list", { state: "open" });
await step("list", { state: "closed", involvement: "assigned", query: "ENG-12", labels: ["bug"], assignee: "alan", sort: "created", limit: 2 });
await step("list", { state: "all", involvement: "authored", query: "crash", projectId: "p2" });
await step("list", { state: "all", involvement: "mentioned", query: "ENG-999", projectId: "p2" });
await step("list", { state: "open", host: "linear.app", cursors: { "linear.app eng": "next-eng" } });

await step("detail", at("p1", "linear", "ENG", "ENG-7"));
await step("detail", at("p1", "linear", "OPS", "OPS-1"));
await step("detail", at("p3", "linear", "ENG", "eng-7"));
await step("detail", at("p1", "linear", "ENG", "ENG-404"));
await step("detail", at("p1", "linear", "ENG", "ENG-429"));
await step("detail", at("p1", "linear", "ENG", "seven"));
await step("detail", at("p2", "jira", "ENG", "ENG-3"));
await step("detail", at("p2", "jira", "ENG", "ENG-4"));
await step("detail", at("p2", "jira", "ENG", "ENG-404"));
await step("detail", at("p2", "jira", "ENG", "ENG-403"));
await step("detail", at("p2", "jira", "ENG", "ENG-429"));

await step("comments", { ...at("p1", "linear", "ENG", "ENG-7"), cursor: "c2" });
await step("comments", { ...at("p2", "jira", "ENG", "ENG-3"), cursor: "2" });
await step("templates", ref("p1", "linear", "ENG"));
await step("templates", ref("p1", "linear", "NOPE"));
await step("templates", ref("p2", "jira", "ENG"));
await step("summaries", { ...ref("p1", "linear", "ENG"), keys: ["ENG-7"] });
await step("candidates", ref("p1", "linear", "ENG"));
await step("candidates", ref("p2", "jira", "ENG"));
await step("candidates", { ...ref("p2", "jira", "ENG"), query: "gra" });

await step("create", { ...ref("p1", "linear", "ENG"), title: "New", body: "Words", labels: ["Bug", "infra"], assignees: ["BOB"] });
await step("create", { ...ref("p1", "linear", "ENG"), title: "New", body: "", labels: ["nope"], assignees: [] });
await step("create", { ...ref("p1", "linear", "ENG"), title: "New", body: "", labels: [], assignees: ["u1", "u2"] });
await step("create", { ...ref("p2", "jira", "ENG"), title: "New", body: "Some **bold** words", labels: ["bug"], assignees: ["alan"] });
await step("create", { ...ref("p2", "jira", "ENG"), title: "New", body: " ", labels: ["two words"], assignees: [] });
await step("create", { ...ref("p2", "jira", "ENG"), title: "New", body: "", labels: [], assignees: ["nobody at all"] });
await step("comment", { ...at("p1", "linear", "ENG", "ENG-7"), body: "Said" });
await step("comment", { ...at("p1", "linear", "OPS", "ENG-7"), body: "Said" });
await step("comment", { ...at("p2", "jira", "ENG", "ENG-3"), body: "Said" });
await step("comment", { ...at("p2", "jira", "ENG", "ENG-3"), body: "Said", audience: "internal" });
await step("comment", { ...at("p2", "jira", "ENG", "OPS-3"), body: "Said" });
await step("update", { ...at("p1", "linear", "ENG", "ENG-7"), title: "Renamed", labels: ["UI"], assignees: [] });
await step("update", { ...at("p1", "linear", "ENG", "ENG-7"), title: "refused" });
await step("update", { ...at("p2", "jira", "ENG", "ENG-4"), title: "Renamed", body: "New body", labels: [], assignees: [] });
await step("update", { ...at("p2", "jira", "ENG", "ENG-3"), body: "New body" });
await step("setState", { ...at("p1", "linear", "ENG", "ENG-7"), state: "Done" });
await step("setState", { ...at("p1", "linear", "ENG", "ENG-7"), state: "Nope" });
await step("setState", { ...at("p2", "jira", "ENG", "ENG-3"), state: "In Progress" });
await step("setState", { ...at("p2", "jira", "ENG", "ENG-3"), state: "Cancel" });
await step("setState", { ...at("p2", "jira", "ENG", "ENG-3"), state: "Done" });
await step("setState", { ...at("p2", "jira", "ENG", "ENG-3"), state: "To Do" });
await step("setState", { ...at("p2", "jira", "ENG", "ENG-4"), state: "Gone" });
await step("react", { ...at("p1", "linear", "ENG", "ENG-7"), content: "hooray", reacted: true });
await step("react", { ...at("p1", "linear", "ENG", "ENG-7"), content: "hooray", reacted: false });
await step("react", { ...at("p1", "linear", "ENG", "ENG-7"), subjectId: "c1", content: "thumbs-up", reacted: false });
await step("react", { ...at("p1", "linear", "ENG", "ENG-7"), subjectId: "c1", content: "rocket", reacted: true });
await step("react", { ...at("p2", "jira", "ENG", "ENG-3"), content: "rocket", reacted: true });

await step("trackers.bindProject", { projectId: "p3", binding: null });
await step("trackers.bindProject", { projectId: "p1", binding: null });
await step("trackers.connect", { tracker: "linear", accountId, token: null });
await step("trackers.connect", { tracker: "jira", token: null });
await step("trackers.list");
await step("list", { state: "open" });
await step("trackers.connect", { tracker: "linear", token: null });
await step("trackers.list");
// A project bound to nothing still reads a tracker's issue with its first account.
await step("detail", at("p1", "linear", "ENG", "ENG-7"));
await step("detail", { ...at("p1", "linear", "ENG", "ENG-7"), host: "example.com" });
await runtime.dispose();

// Each distinct request once, with what it was answered.
const distinct = [...new Map(exchanges.map((each) => [JSON.stringify(each.request), each])).values()];
writeExpected("trackers", {
  projects: projects.map((each) => each.id),
  keys: { linear: LINEAR_KEY, linear2: LINEAR_KEY_2, jira: JIRA_KEY, site: JIRA_SITE },
  steps,
  exchanges: distinct,
});

writeExpected("adf", {
  toMarkdown: adfCases.map((document) => ({ document, markdown: Adf.adfToMarkdown(document), unwritable: Adf.hasUnwritableContent(document) })),
  toAdf: markdownCases.map((markdown) => ({ markdown, document: Adf.markdownToAdf(markdown) })),
});
