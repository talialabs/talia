// What `pullRequests.*` asks `glab` and answers for a project on GitLab
// (`PullRequestService` over the GitLab provider). Projects and answers are
// invented.

import { Effect, Layer, ManagedRuntime, Option, RateLimit } from "./harness.mjs";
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
const Provider = await file("packages/source-control-gitlab/src/server/GitLabPullRequestProvider.ts");
const Cli = await file("packages/source-control-gitlab/src/server/GitLabPullRequestCli.ts");
const GitLab = await file("packages/source-control-gitlab/src/server/GitLabCli.ts");
const Vcs = await file("packages/contracts/src/vcs.ts");

const project = {
  id: "app",
  title: "app",
  workspaceRoot: "/work/app",
  repositoryIdentity: {
    canonicalKey: "gitlab.com/acme/group/app",
    locator: { source: "git-remote", remoteName: "origin", remoteUrl: "git@gitlab.com:acme/group/app.git" },
    provider: "gitlab",
    owner: "acme/group",
    name: "app",
    displayName: "acme/group/app",
  },
  scripts: [],
};
export const PATH = "projects/acme%2Fgroup%2Fapp";
export const author = { id: 2, username: "author-one", name: "Author One", avatar_url: "https://example.test/a.png" };
export const request = (iid, over = {}) => ({
  id: 100 + iid,
  iid,
  title: `Change ${iid}`,
  description: `What change ${iid} does.`,
  web_url: `https://gitlab.com/acme/group/app/-/merge_requests/${iid}`,
  author,
  source_branch: `feature/${iid}`,
  target_branch: "main",
  sha: "b".repeat(40),
  state: "opened",
  draft: false,
  has_conflicts: false,
  merge_status: "can_be_merged",
  detailed_merge_status: "mergeable",
  created_at: "2026-01-01T00:00:00.000Z",
  updated_at: `2026-01-02T00:00:0${iid}.000Z`,
  merged_at: null,
  closed_at: null,
  labels: [],
  reviewers: [],
  assignees: [],
  source_project_id: 7,
  target_project_id: 7,
  project_id: 7,
  diff_refs: { base_sha: "a".repeat(40), start_sha: "a".repeat(40), head_sha: "b".repeat(40) },
  user_notes_count: 1,
  references: { full: `acme/group/app!${iid}` },
  ...over,
});
export const OPEN = [
  request(4, { labels: [{ id: 1, name: "bug", color: "#d73a4a", text_color: "#ffffff" }], reviewers: [{ id: 1, username: "octo" }] }),
  request(3, { draft: true, has_conflicts: true, merge_status: "cannot_be_merged", detailed_merge_status: "draft_status" }),
];

const ENDED = {
  5: { state: "merged", merged_at: "2026-01-03T00:00:00.000Z", detailed_merge_status: "not_open" },
  6: { state: "closed", closed_at: "2026-01-03T00:00:00.000Z", detailed_merge_status: "not_open", changes_count: "1000+" },
};

/** `glab api <path>` and the rest, answered by the recorder. */
const graphql = (query) => {
  const nodes = (more) => ({ data: { metadata: { enterprise: false }, project: { mergeRequests: { nodes: OPEN.map((each) => ({ iid: String(each.iid), ...more(each) })) } } } });
  if (query.includes("headPipeline")) {
    return nodes((each) => ({ approved: false, approvedBy: { nodes: [] }, reviewers: { nodes: each.reviewers.map((r) => ({ username: r.username, mergeRequestInteraction: { reviewState: "UNREVIEWED" } })) }, headPipeline: { status: "SUCCESS" } }));
  }
  if (query.includes("diffStatsSummary")) return nodes(() => ({ diffStatsSummary: { additions: 1, deletions: 1 } }));
  if (query.includes("userPermissions")) return { data: { project: { mergeRequest: { userPermissions: { adminMergeRequest: true }, labels: { nodes: [{ title: "bug", color: "#d73a4a", description: "" }] } } } } };
  if (query.includes("awardEmoji")) {
    return { data: { currentUser: { username: "octo" }, project: { mergeRequest: { awardEmoji: { nodes: [] }, notes: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] } } } } };
  }
  // The version read fails, so lists are read over REST.
  return { data: {} };
};

export const answer = (args, stdin) => {
  const line = args.join(" ");
  if (args[0] !== "api") return { fail: true };
  const path = args[args.findIndex((a, i) => i > 0 && !a.startsWith("-") && args[i - 1] !== "--hostname" && args[i - 1] !== "--method")];
  if (path === "user") return { id: 1, username: "octo", name: "Octo", avatar_url: "" };
  if (path === "version" || path === "metadata") return { version: "14.0.0" };
  if (path.startsWith(`${PATH}/merge_requests?`)) return OPEN;
  const one = /merge_requests\/(\d+)(.*)$/.exec(path);
  if (one) {
    const [, iid, rest] = one;
    if (rest === "" || rest.startsWith("?")) return request(Number(iid), { changes_count: "1", ...ENDED[iid] });
    if (rest.startsWith("/notes")) return [{ id: 1, body: "Looks right.", author, system: false, created_at: "2026-01-01T12:00:00.000Z", updated_at: "2026-01-01T12:00:00.000Z" }];
    if (rest.startsWith("/discussions")) return [{ id: "d1", individual_note: true, notes: [{ id: 1, body: "Looks right.", author, system: false, created_at: "2026-01-01T12:00:00.000Z" }] }];
    if (rest.startsWith("/commits")) return [{ id: "b".repeat(40), short_id: "bbbbbbbb", title: "A change", message: "A change\n", author_name: "Author One", authored_date: "2026-01-01T00:00:00.000Z", committed_date: "2026-01-01T00:00:00.000Z", created_at: "2026-01-01T00:00:00.000Z" }];
    if (rest.startsWith("/diffs") || rest.startsWith("/changes")) return [{ old_path: "src/a.ts", new_path: "src/a.ts", diff: "@@ -1 +1 @@\n-one\n+two\n", new_file: false, renamed_file: false, deleted_file: false }];
    if (rest.startsWith("/pipelines")) return [];
    if (rest.startsWith("/approvals")) return { approved: false, approved_by: [], approvals_required: 0, approvals_left: 0 };
  }
  if (path.split("?")[0] === PATH) return { id: 7, path: "app", path_with_namespace: "acme/group/app", default_branch: "main", merge_method: "merge", squash_option: "default_off", permissions: { project_access: { access_level: 40 } } };
  if (path === "graphql") return graphql(JSON.parse(stdin).query);
  return { fail: true };
};

/**
 * `said` answers `glab`; `signedOut` in an answer is how it says so. `viewed`
 * keeps the files ticked, for the cases that tick any.
 */
export const serve = (said = answer, { viewed = {} } = {}) => {
  let asked = [];
  const execute = (input) => {
    const reply = said(input.args, input.stdin);
    asked.push({ args: input.args, ...(input.stdin === undefined ? {} : { stdin: input.stdin }), reply });
    if (reply.signedOut) {
      return Effect.fail(
        new GitLab.GitLabCliAuthenticationError({ operation: "execute", command: "glab", cwd: input.cwd, cause: "glab auth login" }),
      );
    }
    if (reply.fail) {
      return Effect.fail(
        new GitLab.GitLabCliCommandError({
          operation: "execute",
          command: "glab",
          cwd: input.cwd,
          // What the host says is not there is told from what it refuses.
          cause:
            reply.fail === "not-found"
              ? new Vcs.VcsProcessExitError({ operation: "execute", command: "glab", cwd: input.cwd, exitCode: 1, detail: "404 Not Found", failureKind: "not-found" })
              : "404 Not Found",
        }),
      );
    }
    return Effect.succeed({
      exitCode: Spawner.ChildProcessSpawner.ExitCode(0),
      stdout: JSON.stringify(reply),
      stderr: "",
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
      Layer.provide(Cli.layer),
      Layer.provide(Layer.mock(GitLab.GitLabCli)({ execute })),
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
      Layer.provide(Layer.mock(Viewed.PullRequestFilesViewedRepository)(viewed)),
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

export const reference = { provider: "gitlab", host: "gitlab.com", projectId: "app", repository: "acme/group/app", number: 4 };
const CASES = [
  { name: "the open ones", method: "list", input: { state: "open" } },
  { name: "one merge request", method: "detail", input: reference },
  { name: "its conversation", method: "activity", input: reference },
  { name: "its changes", method: "diff", input: reference },
  ...[4, 5, 6].map((number) => ({ name: `the summary of ${number}`, method: "summary", input: { ...reference, number }, options: { bypassCache: true } })),
];

if (process.argv[1].endsWith("/gitlab.mjs")) {
  const upstream = serve();
  const recorded = [];
  for (const test of CASES) {
    const said = await upstream.call((pullRequests) => pullRequests[test.method](test.input, test.options));
    recorded.push({ ...test, answer: said, asked: upstream.taken() });
    console.log(test.name, said.error ? JSON.stringify(said.error).slice(0, 300) : "ok");
  }
  await upstream.dispose();
  writeExpected("gitlab", recorded);
}
