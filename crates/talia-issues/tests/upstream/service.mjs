// Upstream's `IssueService` over its GitHub tracker, for the recorders:
// invented projects, and every request to GitHub answered by the recorder.
// Answers are encoded by upstream's own schemas, as they go on the wire.

import { Effect, Layer, layers, ManagedRuntime, Option } from "../../../talia-pull-requests/tests/upstream/harness.mjs";
import { file, pkg } from "./lib.mjs";

const Schema = await pkg("effect/Schema");

const server = "apps/server/src";
const Service = await file(`${server}/issue/IssueService.ts`);
const Registry = await file(`${server}/issue/IssueTrackerRegistry.ts`);
const Bindings = await file(`${server}/persistence/IssueTrackerBindings.ts`);
const Projects = await file(`${server}/project/ProjectService.ts`);
const Identities = await file(`${server}/project/RepositoryIdentityResolver.ts`);
const Tracker = await file("packages/source-control-github/src/server/GitHubIssueTracker.ts");
const Contracts = await file("packages/contracts/src/issue.ts");

const identityOf = (repository, { host = "github.com", provider = "github", origin } = {}) => {
  const [owner, ...name] = repository.split("/");
  return {
    canonicalKey: `${host}/${repository}`.toLowerCase(),
    locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://${host}/${repository}.git` },
    provider,
    owner,
    name: name.join("/"),
    displayName: repository,
    ...(origin === undefined
      ? {}
      : {
          origin: {
            canonicalKey: `${host}/${origin}`.toLowerCase(),
            remoteUrl: `https://${host}/${origin}.git`,
            displayName: origin,
          },
        }),
  };
};

/** A project of the sidebar on `repository`, or on no repository. */
export const project = (id, repository, options) => ({
  id,
  title: id,
  workspaceRoot: `/work/${id}`,
  repositoryIdentity: repository === null ? null : identityOf(repository, options),
  defaultModelSelection: null,
  scripts: [],
  createdAt: "2026-01-01T00:00:00.000Z",
  updatedAt: "2026-01-01T00:00:00.000Z",
});

const SUCCESS = {
  list: Contracts.IssueListResult,
  detail: Contracts.IssueDetail,
  comments: Contracts.IssueCommentsPage,
  summaries: Schema.Array(Contracts.IssueSummary),
  templates: Contracts.IssueTemplateList,
  candidates: Contracts.IssueCandidates,
  create: Contracts.IssueCreateResult,
};
/** What the agents' tools ask: several arguments, and an answer with no schema. */
const PLAIN = new Set(["projectScope", "resolveUrl", "linkMetadata"]);
const Failure = Schema.Union([Contracts.IssueUnavailableError, Contracts.IssueOperationError]);

const plain = (value) => JSON.parse(JSON.stringify(value, (key, each) => (key === "cause" ? undefined : each)));

/**
 * One case: the calls of `steps` (`[method, input]`) on one service, and what
 * each answered. `github(request)` gives the reply.
 */
export const record = async (name, { projects, github, steps }) => {
  const exchanges = [];
  const { layer } = layers((seen) => {
    const reply = github(seen);
    exchanges.push({ request: seen, reply });
    return reply;
  });
  const service = Layer.unwrap(
    Effect.gen(function* () {
      const tracker = yield* Tracker.make;
      return Service.layer.pipe(
        Layer.provide(Layer.succeed(Registry.IssueTrackerRegistry, Registry.fromTrackers([tracker]))),
      );
    }),
  );
  const runtime = ManagedRuntime.make(
    service.pipe(
      Layer.provide(
        Layer.mock(Projects.ProjectService)({
          listShells: () => Effect.succeed(projects),
          getShell: (id) => Effect.succeed(Option.fromNullishOr(projects.find((each) => each.id === id))),
        }),
      ),
      Layer.provide(Layer.mock(Identities.RepositoryIdentityResolver)({ resolve: () => Effect.succeed(null) })),
      Layer.provide(
        Layer.mock(Bindings.IssueTrackerBindingsRepository)({ list: () => Effect.succeed(new Map()) }),
      ),
      Layer.provideMerge(layer),
    ),
  );
  const answers = [];
  for (const [method, input] of steps) {
    const answer = await runtime.runPromise(
      Effect.gen(function* () {
        const issues = yield* Service.IssueService;
        const args = PLAIN.has(method) ? input : [input];
        return yield* issues[method](...args).pipe(
          Effect.match({
            onSuccess: (value) => ({
              ok: PLAIN.has(method)
                ? plain(value)
                : SUCCESS[method] === undefined ? null : plain(Schema.encodeSync(SUCCESS[method])(value)),
            }),
            onFailure: (error) => ({ error: plain(Schema.encodeSync(Failure)(error)) }),
          }),
        );
      }),
    );
    answers.push({ method, input, answer });
  }
  await runtime.dispose();
  // Each distinct request once, with what it was answered.
  const distinct = [...new Map(exchanges.map((each) => [JSON.stringify(each.request), each])).values()];
  return { name, projects, steps: answers, exchanges: distinct };
};

export const graphql = (data) => ({ body: { data: { rateLimit: { cost: 1 }, ...data } } });
export const named = (request) => /^\s*(?:query|mutation)\s+(\w+)/.exec(request.body?.query ?? "")?.[1] ?? null;
export const refusal = (message, type = "FORBIDDEN", path = ["repository", "issue"]) => ({
  body: { errors: [{ type, path, message }], data: null },
});
