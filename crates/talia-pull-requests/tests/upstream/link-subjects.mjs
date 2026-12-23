// Records what upstream's registry makes of an address out of a message: whether
// its GitHub or GitLab provider reads it (`resolveLink`), what it asks `gh`'s
// API or `glab` for, and what it takes out of the answer. Run by record.sh.
import { file, pkg, writeExpected } from "./lib.mjs";

const [NodeServices, NodeCrypto, Effect, Layer, HttpClient] = await Promise.all(
  [
    "@effect/platform-node/NodeServices",
    "@effect/platform-node/NodeCrypto",
    "effect/Effect",
    "effect/Layer",
    "effect/http/HttpClient",
  ].map(pkg),
);
const [ServerConfig, ServerSettings, Registry, VcsDriverRegistry, VcsProcess, Host] = await Promise.all(
  [
    "apps/server/src/config.ts",
    "apps/server/src/serverSettings.ts",
    "apps/server/src/sourceControl/SourceControlProviderRegistry.ts",
    "apps/server/src/vcs/VcsDriverRegistry.ts",
    "apps/server/src/vcs/VcsProcess.ts",
    "packages/source-control-testing/src/TestSourceControlHost.ts",
  ].map(file),
);
const [GitHub, GitHubRest, GitHubAppSignIn, GitHubRequestPolicy, GitLab, GitLabCli] = await Promise.all(
  [
    "packages/source-control-github/src/server/GitHubSourceControlProvider.ts",
    "packages/source-control-github/src/server/GitHubRest.ts",
    "packages/source-control-github/src/server/GitHubAppSignIn.ts",
    "packages/source-control-github/src/server/GitHubRequestPolicy.ts",
    "packages/source-control-gitlab/src/server/GitLabSourceControlProvider.ts",
    "packages/source-control-gitlab/src/server/GitLabCli.ts",
  ].map(file),
);

/** What the fake `gh` API or `glab` answers, and what was asked of it. */
let answer;
let asked;
const answered = (value) =>
  answer === undefined ? Effect.fail(new Error("no answer")) : Effect.succeed(value(answer));

const host = Host.layer({ git: {}, process: { run: () => Effect.die("no command") } });
const githubLayer = Layer.mergeAll(
  host,
  Layer.mock(GitHubAppSignIn.GitHubAppSignIn)({}),
  Layer.mock(GitHubRequestPolicy.GitHubRequestPolicy)({}),
  Layer.succeed(HttpClient.HttpClient, HttpClient.make(() => Effect.die("no network"))),
  Layer.mock(GitHubRest.GitHubRest)({
    withRepositoryAccount: (input, effect) =>
      Effect.suspend(() => {
        asked = { account: input };
        return effect;
      }),
    rest: (input) =>
      Effect.suspend(() => {
        asked.rest = input;
        return answered((body) => ({ status: 200, body, headers: {} }));
      }),
  }),
  NodeServices.layer,
);
const gitlabLayer = Layer.mergeAll(
  host,
  Layer.mock(GitLabCli.GitLabCli)({
    execute: (input) =>
      Effect.suspend(() => {
        const { cwd, ...rest } = input;
        asked = { cwd, ...rest };
        return answered((stdout) => ({ stdout, stderr: "", exitCode: 0 }));
      }),
  }),
  NodeServices.layer,
);

const ok = (value) => JSON.stringify(value);
const hub = (path) => `https://github.com/${path}`;
const lab = (path) => `https://gitlab.com/${path}`;
const subject = ok({ title: "Pairing expiry", body: "Preserve remote access", number: 42 });
const request = ok({ title: "Widen the gate", description: "It sticks.", iid: 7 });

const cases = [
  [hub("owner/repo/pull/42"), subject],
  [hub("owner/repo/issues/42"), ok({ title: "An issue", body: null })],
  [hub("own-er/re.po_2/pull/1/files"), ok({ title: "No body key" })],
  [hub("owner/repo/pull/42/"), ok({ title: 7, body: "x" })],
  [hub("owner/repo/pull/43"), ok({ body: "no title" })],
  [hub("owner/repo/pull/44"), ok({ title: "t", body: 7 })],
  [hub("owner/repo/pull/45"), "not json"],
  [hub("owner/repo/pull/46"), undefined],
  [hub("owner/repo"), subject],
  [hub("owner/repo/pull/0"), subject],
  [hub("owner/repo/pull/042"), subject],
  [hub("owner/repo/pull/42x"), subject],
  [hub("owner/repo/pulls/42"), subject],
  [hub("owner/repo/discussions/42"), subject],
  [hub("owner/%C3%A9/pull/42"), subject],
  ["https://github.com:8443/owner/repo/pull/42", subject],
  ["https://www.github.com/owner/repo/pull/42", subject],
  ["https://github.attacker.test/owner/repo/pull/42", subject],
  ["https://github.com.attacker.test/owner/repo/pull/42", subject],
  ["https://user:secret@github.com/owner/repo/pull/42", subject],
  ["https://user@github.com/owner/repo/pull/42", subject],
  ["https://github.acme.test/owner/repo/pull/42", subject],
  [lab("group/app/-/merge_requests/7"), request],
  [lab("group/sub/app/-/issues/7/designs"), ok({ title: "An issue", description: null })],
  [lab("group/~a!'()*b%20c/-/issues/8"), request],
  [lab("group/app/-/merge_requests/9"), ok({ title: "No description key" })],
  [lab("group/app/-/merge_requests/10"), undefined],
  [lab("group/app/merge_requests/7"), request],
  [lab("group/app/-/work_items/7"), request],
  ["https://altssh.gitlab.com/group/app/-/issues/7", request],
  ["https://gitlab.acme.test/group/app/-/issues/7", request],
  ["https://bitbucket.org/owner/repo/pull-requests/1", subject],
  ["https://dev.azure.com/org/project/_git/repo/pullrequest/1", subject],
  ["https://codeberg.org/owner/repo/pulls/1", subject],
];

const node = Layer.mergeAll(NodeServices.layer, NodeCrypto.layer);
const registryLayer = Layer.mergeAll(
  VcsDriverRegistry.layer.pipe(Layer.provide(VcsProcess.layer)),
  Host.layer(),
  ServerSettings.layerTest(),
).pipe(
  Layer.provideMerge(ServerConfig.layerTest(process.cwd(), { prefix: "talia-link-subjects-" })),
  Layer.provideMerge(node),
);

const recorded = await Effect.runPromise(
  Effect.gen(function* () {
    const github = yield* GitHub.make.pipe(Effect.provide(githubLayer));
    const gitlab = yield* GitLab.make.pipe(Effect.provide(gitlabLayer));
    const registry = yield* Registry.makeWithProviders([
      { kind: "github", provider: github, discovery: {} },
      { kind: "gitlab", provider: gitlab, discovery: {} },
    ]);
    const results = [];
    for (const [url, given] of cases) {
      answer = given;
      asked = undefined;
      const lookup = yield* registry.resolveLink({ cwd: "/work", url: new URL(url) });
      const read =
        lookup === undefined
          ? null
          : yield* lookup.pipe(Effect.orElseSucceed(() => null));
      results.push({
        url,
        answer: given ?? null,
        reads: lookup !== undefined,
        asked: asked ?? null,
        subject: read,
      });
    }
    return results;
  }).pipe(Effect.scoped, Effect.provide(registryLayer)),
);

writeExpected("link-subjects", recorded);
