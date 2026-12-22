// The pull request upstream's status shows for a branch: its `GitManager` with
// its own GitHub provider, on real repositories made by the `git` commands
// recorded with each case. GitHub is the answers recorded with the case, so
// nothing leaves the machine.

import { execFileSync } from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { file, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Logger = await pkg("effect/Logger");
const Layer = await pkg("effect/Layer");
const Option = await pkg("effect/Option");
const Redacted = await pkg("effect/Redacted");
const ManagedRuntime = await pkg("effect/ManagedRuntime");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const NodeCrypto = await pkg("@effect/platform-node/NodeCrypto");
const { HttpClient, HttpClientResponse } = await pkg("effect/http");

const github = "packages/source-control-github/src/server";
const server = "apps/server/src";
const Provider = await file(`${github}/GitHubSourceControlProvider.ts`);
const Policy = await file(`${github}/GitHubRequestPolicy.ts`);
const Rest = await file(`${github}/GitHubRest.ts`);
const Quota = await file(`${github}/GitHubQuota.ts`);
const Credentials = await file(`${github}/GitHubCredentials.ts`);
const AppSignIn = await file(`${github}/GitHubAppSignIn.ts`);
const core = "packages/source-control-core/src/server";
const RateLimit = await file(`${core}/SourceControlRateLimit.ts`);
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");
const GitManager = await file(`${server}/git/GitManager.ts`);
const Registry = await file(`${server}/sourceControl/SourceControlProviderRegistry.ts`);
const definitions = await file(`${server}/sourceControl/sourceControlDefinitions.ts`);
const Driver = await file(`${server}/vcs/GitVcsDriver.ts`);
const VcsProcess = await file(`${server}/vcs/VcsProcess.ts`);
const ServerConfig = await file(`${server}/config.ts`);
const ServerSettings = await file(`${server}/serverSettings.ts`);
const TextGeneration = await file(`${server}/textGeneration/TextGeneration.ts`);
const Providers = await file(`${server}/provider/ProviderRegistry.ts`);
const SetupScripts = await file(`${server}/project/ProjectSetupScriptRunner.ts`);
const PullRequests = await file(`${server}/pullRequest/PullRequestService.ts`);
const ProjectionStore = await file(`${server}/orchestration-v2/ProjectionStore.ts`);
const ProjectStore = await file(`${server}/orchestration-v2/ProjectStore.ts`);
const Sqlite = await file(`${server}/persistence/Sqlite.ts`);

// --- repositories ---

const gitEnvironment = {
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_AUTHOR_NAME: "Sam Example",
  GIT_AUTHOR_EMAIL: "sam@example.com",
  GIT_AUTHOR_DATE: "2023-11-14T00:00:00Z",
  GIT_COMMITTER_NAME: "Sam Example",
  GIT_COMMITTER_EMAIL: "sam@example.com",
  GIT_COMMITTER_DATE: "2023-11-14T00:00:00Z",
};
Object.assign(process.env, gitEnvironment);

const origin = (url = "https://github.com/acme/widget.git") => [
  ["init", "--quiet", "-b", "main"],
  ["commit", "--quiet", "--allow-empty", "-m", "start"],
  ["remote", "add", "origin", url],
  ["update-ref", "refs/remotes/origin/main", "HEAD"],
  ["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"],
  ["config", "branch.main.remote", "origin"],
  ["config", "branch.main.merge", "refs/heads/main"],
];
const branch = (name) => [
  ["checkout", "--quiet", "-b", name],
  ["commit", "--quiet", "--allow-empty", "-m", "work"],
];
const track = (name, remote, merge = name) => [
  ["config", `branch.${name}.remote`, remote],
  ["config", `branch.${name}.merge`, `refs/heads/${merge}`],
];
const pushed = (name, remote = "origin", url) => [
  ["update-ref", `refs/remotes/${remote}/${name}`, "HEAD"],
  ...track(name, remote),
];
const feature = (url) => [...origin(url), ...branch("feature"), ...pushed("feature")];
const fork = [
  ...origin("https://github.com/me/widget.git"),
  ["remote", "add", "upstream", "https://github.com/acme/widget.git"],
];

// --- what GitHub answers ---

/** A GraphQL node; `$HEAD` stands for the checkout's commit. */
const node = (number, head, extra = {}) => {
  const { owner = "acme", repository = "widget", ...rest } = extra;
  return {
    number,
    title: `Change ${number}`,
    url: `https://github.com/acme/widget/pull/${number}`,
    baseRefName: "main",
    headRefName: head,
    headRefOid: "0".repeat(40),
    state: "OPEN",
    isDraft: false,
    mergedAt: null,
    closedAt: null,
    updatedAt: "2023-11-10T08:00:00Z",
    isCrossRepository: owner !== "acme",
    headRepository: { name: repository, nameWithOwner: `${owner}/${repository}` },
    headRepositoryOwner: { __typename: "Organization", login: owner },
    ...rest,
  };
};
const merged = (number, head, extra = {}) =>
  node(number, head, {
    state: "MERGED",
    mergedAt: "2023-11-11T08:00:00Z",
    closedAt: "2023-11-11T08:00:00Z",
    updatedAt: "2023-11-11T08:00:00Z",
    ...extra,
  });

/** The same pull request as REST lists it. */
const rest = (found) => ({
  number: found.number,
  title: found.title,
  html_url: found.url,
  state: found.state === "OPEN" ? "open" : "closed",
  draft: found.isDraft,
  merged_at: found.mergedAt,
  closed_at: found.closedAt,
  updated_at: found.updatedAt,
  base: { ref: found.baseRefName, repo: { full_name: "acme/widget" } },
  head: {
    ref: found.headRefName,
    sha: found.headRefOid,
    repo: {
      name: found.headRepository.name,
      full_name: found.headRepository.nameWithOwner,
      owner: { login: found.headRepositoryOwner.login, type: "Organization" },
    },
  },
});

// --- cases ---

const cases = [
  {
    name: "default branch, only a merged pull request from it",
    git: origin(),
    rest: { "acme/widget acme:main": [rest(merged(4, "main"))] },
  },
  {
    name: "default branch with an open pull request from it",
    git: origin(),
    rest: { "acme/widget acme:main": [rest(node(5, "main", { baseRefName: "release" }))] },
  },
  {
    name: "pushed branch with an open and a closed pull request",
    git: feature(),
    graphql: {
      "acme/widget feature": [
        node(9, "feature", { state: "CLOSED", updatedAt: "2023-11-12T08:00:00Z" }),
        node(10, "feature"),
      ],
    },
  },
  {
    name: "none open: the one updated last",
    git: feature(),
    graphql: {
      "acme/widget feature": [
        node(7, "feature", { state: "CLOSED", updatedAt: "2023-11-01T08:00:00Z" }),
        merged(8, "feature"),
      ],
    },
  },
  {
    name: "merged into the default branch at the checked-out commit",
    git: feature(),
    graphql: { "acme/widget feature": [merged(11, "feature", { headRefOid: "$HEAD" })] },
  },
  {
    name: "merged elsewhere at the checked-out commit",
    git: feature(),
    graphql: {
      "acme/widget feature": [merged(12, "feature", { headRefOid: "$HEAD", baseRefName: "next" })],
    },
  },
  {
    name: "a draft",
    git: feature(),
    graphql: { "acme/widget feature": [node(13, "feature", { isDraft: true })] },
  },
  {
    name: "a fork reusing the branch name",
    git: feature(),
    graphql: { "acme/widget feature": [node(14, "feature", { owner: "stranger" })] },
  },
  { name: "a branch never pushed", git: [...origin(), ...branch("local")] },
  {
    name: "pushed without an upstream",
    git: [...origin(), ...branch("topic"), ["update-ref", "refs/remotes/origin/topic", "HEAD"]],
    graphql: { "acme/widget topic": [node(15, "topic")] },
  },
  {
    name: "cut from the default branch and tracking it",
    git: [...origin(), ...branch("topic"), ...track("topic", "origin", "main")],
    graphql: { "acme/widget main": [node(16, "main")] },
  },
  {
    name: "cut from the default branch and pushed under its own name",
    git: [
      ...origin(),
      ...branch("topic"),
      ["update-ref", "refs/remotes/origin/topic", "HEAD"],
      ...track("topic", "origin", "main"),
    ],
    graphql: { "acme/widget topic": [node(17, "topic")] },
  },
  {
    name: "a fork with its parent as upstream",
    git: [...fork, ...branch("feature"), ...pushed("feature")],
    graphql: {
      "acme/widget feature": [
        node(18, "feature", { owner: "stranger" }),
        node(19, "feature", { owner: "me" }),
      ],
    },
  },
  {
    name: "the default branch of a fork",
    git: fork,
    rest: { "acme/widget me:main": [rest(node(20, "main", { owner: "me" }))] },
  },
  {
    name: "a fork told to use itself",
    git: [
      ...fork,
      ["config", "remote.origin.gh-resolved", "base"],
      ...branch("feature"),
      ...pushed("feature"),
    ],
    graphql: { "me/widget feature": [node(21, "feature", { owner: "me" })] },
  },
  {
    name: "a contributor's branch checked out to review",
    git: [
      ...origin(),
      ["remote", "add", "contributor", "https://github.com/contributor/widget.git"],
      ...branch("patch-1"),
      ...pushed("patch-1", "contributor"),
    ],
    graphql: {
      "acme/widget patch-1": [
        node(22, "patch-1"),
        node(23, "patch-1", { owner: "contributor" }),
      ],
    },
  },
  {
    name: "an SSH alias of github.com",
    git: feature("git@github.com-work:acme/widget.git"),
    graphql: { "acme/widget feature": [node(24, "feature")] },
  },
  {
    name: "a branch that tracks a local branch",
    git: [...origin(), ...branch("feature"), ...track("feature", ".", "main")],
    graphql: { "acme/widget feature": [node(25, "feature")] },
  },
  { name: "a repository GitHub does not show", git: feature(), graphql: {} },
  {
    name: "GH_REPO names another repository",
    environment: { GH_REPO: "other/thing" },
    git: feature(),
    graphql: { "other/thing feature": [node(26, "feature")] },
  },
  {
    name: "GH_REPO names the repository by a new name",
    environment: { GH_REPO: "acme/renamed" },
    git: feature(),
    repositories: { "acme/renamed": { id: 7 }, "acme/widget": { id: 7 } },
    graphql: { "acme/renamed feature": [node(28, "feature")] },
  },
  {
    name: "an HTTPS remote with a port on an enterprise host",
    git: feature("https://github.acme.test:8443/acme/widget.git"),
    graphql: { "acme/widget feature": [node(27, "feature")] },
  },
  { name: "another forge", git: feature("https://gitlab.com/acme/widget.git") },
];

// --- run ---

const answers = (found, head, seen) => {
  const fill = (value) => JSON.parse(JSON.stringify(value).replaceAll("$HEAD", head));
  if (seen.body !== null) {
    const { _0_owner, _0_name, _0_head, _0_states } = seen.body.variables;
    const nodes = found.graphql?.[`${_0_owner}/${_0_name} ${_0_head}`];
    if (nodes === undefined) {
      return {
        data: { rateLimit: { cost: 1 }, _0_repository: null },
        errors: [{ type: "NOT_FOUND", path: ["_0_repository"], message: "Could not resolve" }],
      };
    }
    const wanted = fill(nodes).filter((entry) => _0_states.includes(entry.state));
    return {
      data: { rateLimit: { cost: 1 }, _0_repository: { pullRequests: { nodes: wanted } } },
    };
  }
  const url = new URL(`https://host${seen.path}`);
  if (!url.pathname.endsWith("/pulls")) {
    return found.repositories?.[url.pathname.split("/repos/")[1]] ?? {};
  }
  const repository = /\/repos\/([^/]+\/[^/]+)\/pulls$/.exec(url.pathname)?.[1];
  return fill(found.rest?.[`${repository} ${url.searchParams.get("head")}`] ?? []);
};

const run = async (found) => {
  const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-branch-"));
  const git = (args) => execFileSync("git", args, { cwd: directory, encoding: "utf8" });
  for (const args of found.git) git(args);
  const head = git(["rev-parse", "HEAD"]).trim();
  const requests = [];
  Object.assign(process.env, found.environment ?? {});

  const http = Layer.succeed(
    HttpClient.HttpClient,
    HttpClient.make((request) =>
      Effect.sync(() => {
        const url = new URL(request.url);
        const params = [...request.urlParams];
        const query = params.length === 0 ? url.search : `?${new URLSearchParams(params)}`;
        const body =
          request.body._tag === "Uint8Array"
            ? JSON.parse(new TextDecoder().decode(request.body.body))
            : null;
        const seen = { method: request.method, path: `${url.pathname}${query}`, body };
        requests.push({
          host: url.host,
          path: seen.path.replace(/^\/api(\/v3)?/, ""),
          ...(body === null ? {} : { variables: body.variables }),
        });
        return HttpClientResponse.fromWeb(
          request,
          new Response(JSON.stringify(answers(found, head, seen)), {
            headers: { "content-type": "application/json" },
          }),
        );
      }),
    ),
  );
  const credentials = Layer.succeed(Credentials.GitHubCredentials, {
    get: (host) =>
      Effect.succeed({
        host,
        token: Redacted.make("test-token"),
        source: "gh",
        fingerprint: `${host}:f`,
      }),
    saved: () => Effect.succeed(Option.none()),
    fingerprint: (host) => Effect.succeed(`${host}:f`),
    invalidate: () => Effect.void,
  });
  const signedOut = Layer.mock(AppSignIn.GitHubAppSignIn)({
    token: () => Effect.succeed(Option.none()),
    invalidate: () => Effect.void,
  });
  const host = TestHost.layer({
    process: {
      run: (input) =>
        Effect.sync(() => {
          try {
            const stdout = execFileSync(input.command, input.args, {
              cwd: input.cwd,
              encoding: "utf8",
              stdio: ["ignore", "pipe", "ignore"],
            });
            return TestHost.processOutput(stdout);
          } catch (error) {
            return TestHost.processOutput("", error.status ?? 1);
          }
        }),
    },
  });
  const provider = Provider.make.pipe(
    Effect.provide(
      Layer.mergeAll(Rest.layer, signedOut, host).pipe(
        Layer.provideMerge(Policy.layer),
        Layer.provideMerge(Layer.mergeAll(credentials, Quota.layer, RateLimit.layer, signedOut)),
        Layer.provideMerge(http),
        Layer.provideMerge(NodeServices.layer),
        Layer.provide(NodeCrypto.layer),
      ),
    ),
  );

  /** The registry's choice of remote (`selectProviderContext`). */
  const contextOf = () => {
    const listed = git(["remote", "-v"])
      .split("\n")
      .map((line) => /^(\S+)\s+(\S+)\s+\(fetch\)/.exec(line))
      .filter((match) => match !== null)
      .flatMap(([, remoteName, remoteUrl]) => {
        const recognized = definitions.sourceControlDefinitions.recognizeRemote(remoteUrl);
        return recognized ? [{ provider: recognized, remoteName, remoteUrl }] : [];
      });
    return (
      listed.find((entry) => entry.remoteName === "origin") ??
      listed.find((entry) => entry.provider.kind !== "unknown") ??
      listed[0] ??
      null
    );
  };
  const registry = Layer.effect(
    Registry.SourceControlProviderRegistry,
    Effect.map(provider, (gh) => {
      const bound = (context) =>
        context?.provider.kind !== "github"
          ? {
              ...gh,
              kind: context?.provider.kind ?? "unknown",
              headBranchProbe: undefined,
              listChangeRequests: () => Effect.fail(new Error("no login for this forge")),
            }
          : {
              ...gh,
              listChangeRequests: (input) => gh.listChangeRequests({ ...input, context }),
            };
      return Registry.SourceControlProviderRegistry.of({
        resolveLink: () => Effect.succeed(undefined),
        get: (kind) => Effect.succeed(kind === "github" ? gh : bound(null)),
        resolveHandle: (input) => {
          const context = input.context ?? contextOf();
          return Effect.succeed({ provider: bound(context), context });
        },
        resolve: () => Effect.sync(() => bound(contextOf())),
        discover: Effect.succeed([]),
      });
    }),
  );
  const driver = Driver.layer.pipe(
    Layer.provideMerge(VcsProcess.layer),
    Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
    Layer.provideMerge(ServerConfig.layerTest(directory, { prefix: "talia-state-" })),
  );
  const layers = Layer.mergeAll(
    Layer.mock(TextGeneration.TextGeneration)({}),
    Layer.mock(PullRequests.PullRequestService)({}),
    Providers.layerEmpty,
    Layer.mock(SetupScripts.ProjectSetupScriptRunner)({}),
    ServerSettings.ServerSettingsService.layerTest(),
    registry,
    ProjectionStore.layer,
    ProjectStore.layer,
  ).pipe(
    Layer.provideMerge(Sqlite.layerMemory),
    Layer.provideMerge(driver),
    Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
    // The database migrations and the failed lookups are told at length.
    Layer.provideMerge(Logger.layer([])),
  );
  const runtime = ManagedRuntime.make(layers);
  try {
    const status = await runtime.runPromise(
      Effect.gen(function* () {
        const manager = yield* GitManager.make;
        return yield* manager.remoteStatus({ cwd: directory }, { refreshUpstream: false });
      }).pipe(Effect.scoped),
    );
    return {
      name: found.name,
      environment: found.environment ?? {},
      git: found.git,
      graphql: found.graphql,
      rest: found.rest,
      repositories: found.repositories,
      requests,
      status,
    };
  } finally {
    await runtime.dispose();
    NodeFS.rmSync(directory, { recursive: true, force: true });
    for (const name of Object.keys(found.environment ?? {})) delete process.env[name];
  }
};

const results = [];
for (const found of cases) results.push(await run(found));
writeExpected("branch", results);
