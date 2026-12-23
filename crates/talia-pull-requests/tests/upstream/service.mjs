// Upstream's `PullRequestService` over the GitHub provider, for the recorders:
// invented projects, and every request to GitHub answered by the recorder.

import { Effect, Layer, layers, ManagedRuntime, Option } from "./harness.mjs";
import { file, pkg } from "./lib.mjs";

const PubSub = await pkg("effect/PubSub");
const NodeCrypto = await pkg("@effect/platform-node/NodeCrypto");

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
const Provider = await file("packages/source-control-github/src/server/GitHubPullRequestProvider.ts");

export const project = (id, repository) => ({
  id,
  title: id,
  workspaceRoot: `/work/${id}`,
  repositoryIdentity: {
    canonicalKey: `github.com/${repository}`.toLowerCase(),
    locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://github.com/${repository}.git` },
    provider: "github",
    owner: repository.split("/")[0],
    name: repository.split("/")[1],
    displayName: repository,
  },
  scripts: [],
});
/**
 * The service over `answer`, noting each distinct exchange. With `media`, a
 * request for something else than JSON is noted with its `accept`, for a
 * recorder that reads one path both ways. The rest is for a recorder that
 * switches accounts, changes settings, moves the clock or restarts: `login`
 * (see `layers`), `settings` (a `get` and a `changes` effect), `readCache` (a
 * layer in place of one that keeps nothing) and `under` (layers beneath all).
 */
export const serve = (answer, projects, { media = false, login, settings, readCache, under } = {}) => {
  const exchanges = [];
  const { layer } = layers((seen, headers) => {
    const accept = headers.accept ?? "";
    const request = media && /\.(?:diff|raw\+json)$/.test(accept) ? { ...seen, accept } : seen;
    const reply = answer(request, headers);
    exchanges.push({ request, reply });
    return reply;
  }, { login });
  const service = Layer.unwrap(
    Effect.gen(function* () {
      const provider = yield* Provider.make;
      return Service.layer.pipe(
        Layer.provide(Layer.succeed(Registry.PullRequestProviderRegistry, Registry.fromProviders([provider]))),
      );
    }),
  );
  const listed = (filter) =>
    projects.filter((each) => filter?.projectIds === undefined || filter.projectIds.includes(each.id));
  const assembled = service.pipe(
      Layer.provide(
        Layer.mock(Settings.ServerSettingsService)({
          getSettings: settings?.get ?? Effect.succeed(Contracts.DEFAULT_SERVER_SETTINGS),
          subscribeChanges:
            settings?.changes ?? PubSub.unbounded().pipe(Effect.flatMap(PubSub.subscribe)),
        }),
      ),
      Layer.provide(
        Layer.mock(Projects.ProjectService)({
          listShells: (filter) => Effect.succeed(listed(filter)),
          getShell: (id) => Effect.succeed(Option.fromNullishOr(listed({ projectIds: [id] })[0])),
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
      Layer.provide(Layer.mock(Viewed.PullRequestFilesViewedRepository)({})),
      Layer.provide(
        readCache ??
          Layer.succeed(ReadCache.PullRequestReadCache, {
            get: (_key, lookup) => lookup,
            invalidate: () => Effect.void,
          }),
      ),
      Layer.provide(NodeCrypto.layerSecureRandom),
      Layer.provideMerge(layer),
    );
  const runtime = ManagedRuntime.make(under === undefined ? assembled : assembled.pipe(Layer.provideMerge(under)));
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
    runtime,
    call,
    /** Each distinct request once, with what it was answered. */
    // A request is recorded once, unless GitHub answered it differently the
    // times it was asked: then every time, in order.
    exchanges: () => {
      const replies = new Map();
      for (const { request, reply } of exchanges) {
        const key = JSON.stringify(request);
        replies.set(key, (replies.get(key) ?? new Set()).add(JSON.stringify(reply)));
      }
      const kept = new Set();
      return exchanges.filter(({ request }) => {
        const key = JSON.stringify(request);
        const again = kept.has(key) && replies.get(key).size === 1;
        kept.add(key);
        return !again;
      });
    },
    dispose: () => runtime.dispose(),
  };
};

export const graphql = (data) => ({ body: { data: { rateLimit: { cost: 1 }, ...data } } });
export const named = (body) => /^\s*(?:query|mutation)\s+(\w+)/.exec(body?.query ?? "")?.[1] ?? null;
