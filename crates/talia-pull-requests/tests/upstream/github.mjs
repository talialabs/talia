// Records what upstream's GitHub client decides: addresses, tokens, rate
// limits, error texts, and what a run of requests against scripted answers
// comes to. Written to expected/github.json.

import { file, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const Option = await pkg("effect/Option");
const Redacted = await pkg("effect/Redacted");
const ManagedRuntime = await pkg("effect/ManagedRuntime");
const TestClock = await pkg("effect/testing/TestClock");
const { HttpClient, HttpClientResponse } = await pkg("effect/http");

const github = "packages/source-control-github/src/server";
const core = "packages/source-control-core/src";
const Policy = await file(`${github}/GitHubRequestPolicy.ts`);
const Rest = await file(`${github}/GitHubRest.ts`);
const Quota = await file(`${github}/GitHubQuota.ts`);
const Credentials = await file(`${github}/GitHubCredentials.ts`);
const AppSignIn = await file(`${github}/GitHubAppSignIn.ts`);
const RateLimit = await file(`${core}/server/SourceControlRateLimit.ts`);
const definition = await file(`${core}/shared/definition.ts`);

const hosts = ["github.com", "GitHub.com ", "tenant.ghe.com", "git.example.com", "git.example.com:8443"];
const urls = hosts.map((host) => ({ host, ...Policy.gitHubApiUrls(host) }));

const envs = [
  {},
  { GH_TOKEN: " one ", GITHUB_TOKEN: "two" },
  { GITHUB_TOKEN: "two" },
  { GH_TOKEN: "  " },
  { GH_ENTERPRISE_TOKEN: "three", GITHUB_ENTERPRISE_TOKEN: "four" },
  { GH_ENTERPRISE_TOKEN: "three", GH_HOST: " Git.Example.com " },
  { GITHUB_ENTERPRISE_TOKEN: "four", GH_HOST: "git.example.com" },
  { GH_ENTERPRISE_TOKEN: "three", GH_HOST: "other.example.com" },
];
const tokenHosts = ["github.com", "tenant.ghe.com", "git.example.com", "evil.com/path", "a_b.com"];
const tokens = envs.flatMap((env) =>
  tokenHosts.map((host) => ({ env, host, token: Credentials.environmentToken(host, env) })),
);

const choice = {
  account: "base",
  owners: { acme: "octo", base: "base" },
  repositories: { "acme/widgets": "bot", "acme/gears": "base" },
};
const accounts = [null, "acme", "ACME/Widgets ", "acme/gears", "other/thing", "acme/other", ""].map(
  (repository) => ({ choice, repository, accounts: definition.hostAccountsFor(choice, repository) }),
);

const now = 1_700_000_000_000;
const retryAfter = ["30", "0", " 5 ", "-1", "Wed, 15 Nov 2023 00:00:00 GMT", "soon", ""].map(
  (value) => ({ value, at: RateLimit.retryAtFromHeader(value, now) ?? null }),
);

const limitCases = [
  { status: 429, headers: {} },
  { status: 429, headers: { "retry-after": "5" } },
  { status: 403, headers: {} },
  { status: 403, headers: { "retry-after": "5" } },
  { status: 403, headers: { "x-ratelimit-remaining": "0" } },
  { status: 403, headers: {}, body: "You have exceeded a secondary rate limit." },
  { status: 403, headers: {}, body: "API RATE LIMIT EXCEEDED for user" },
  { status: 403, headers: {}, body: "abuse detection mechanism" },
  { status: 403, headers: {}, body: "Resource not accessible by integration" },
  { status: 200, headers: {}, graphqlErrors: [{ type: "RATE_LIMITED", message: "x" }] },
  { status: 200, headers: {}, graphqlErrors: [{ message: "API rate limit already exceeded" }] },
  { status: 200, headers: { "x-ratelimit-remaining": "0" }, graphqlErrors: [] },
  { status: 200, headers: { "x-ratelimit-remaining": "0" } },
  { status: 200, headers: {}, graphqlErrors: [{ type: "NOT_FOUND", message: "no" }] },
  { status: 200, headers: {}, graphqlErrors: [{ message: "secondary rate limit; rate limit exceeded" }] },
  { status: 500, headers: {}, body: "rate limit" },
];
const limits = limitCases.map((input) => ({
  ...input,
  tag: Policy.rateLimitTag(input) ?? null,
}));

const hints = ["gh", "settings", "env", undefined].flatMap((source) =>
  ["octo", undefined].map((account) => ({
    source: source ?? null,
    account: account ?? null,
    text: Credentials.credentialAccessHint({ host: "github.com", source, account }),
  })),
);

const context = { host: "github.com", operation: "op" };
const errors = [
  new Credentials.GitHubCliMissingError({ host: "github.com" }),
  new Credentials.GitHubNotSignedInError({ host: "github.com" }),
  new Credentials.GitHubNotSignedInError({ host: "github.com", account: "octo" }),
  new Credentials.GitHubHostDisabledError({ host: "github.com" }),
  new Credentials.GitHubCliFailedError({ host: "github.com", cause: "x" }),
  new Credentials.GitHubCliTimeoutError({ host: "github.com", timeoutMs: 10_000, cause: "x" }),
  new Policy.GitHubApiRequestError({ ...context, cause: "x" }),
  new Policy.GitHubApiAuthenticationError(context),
  new Policy.GitHubApiRateLimitError(context),
  new Policy.GitHubApiNotFoundError(context),
  new Policy.GitHubApiNotFoundError({ ...context, credential: "gh", account: "octo" }),
  new Policy.GitHubApiNotFoundError({ ...context, githubErrors: ["a", "b"], credential: "env" }),
  new Policy.GitHubApiNotFoundError({ ...context, githubErrors: ["a"], repositoryVisible: true }),
  new Policy.GitHubApiResponseError({ ...context, status: 502 }),
  new Policy.GitHubApiResponseError({ ...context, status: 200, githubErrors: ["a", "b (at c)"] }),
  new RateLimit.SourceControlRateLimitPausedError({
    provider: "github",
    host: "github.com",
    retryAt: now + 1234,
  }),
].map((error) => ({ tag: error._tag, message: error.message }));

// A run of REST requests. Each step answers one request (or none when the
// client refuses to send it), after moving the clock.
const reset = (seconds) => String(Math.floor(now / 1000) + seconds);
const quota = (remaining, seconds = 600) => ({
  "x-ratelimit-resource": "core",
  "x-ratelimit-limit": "5000",
  "x-ratelimit-remaining": String(remaining),
  "x-ratelimit-reset": reset(seconds),
});
const ok = { status: 200, headers: {}, body: "{}" };
const scripts = {
  "low quota keeps the reserve": [
    { answer: { ...ok, headers: quota(100) } },
    { answer: ok },
    { interactive: true, answer: ok },
    { interactive: true, answer: { ...ok, headers: quota(0) } },
    { interactive: true, answer: ok },
    { advance: 601_000, answer: ok },
  ],
  "a confirmed primary limit": [
    { answer: { status: 403, headers: quota(0), body: '{"message":"API rate limit exceeded"}' } },
    { interactive: true, answer: ok },
    { advance: 601_000, answer: ok },
  ],
  "a secondary limit pauses": [
    { answer: { status: 403, headers: { "retry-after": "60" }, body: '{"message":"You have exceeded a secondary rate limit."}' } },
    { answer: ok },
    { interactive: true, answer: ok },
    { answer: ok },
    { advance: 61_000, answer: ok },
  ],
  "cooldown doubles without a hint": [
    { answer: { status: 429, headers: {}, body: "" } },
    { answer: ok },
    { advance: 30_000, answer: { status: 429, headers: {}, body: "" } },
    { answer: ok },
    { advance: 60_000, answer: { status: 429, headers: {}, body: "" } },
    { advance: 119_000, answer: ok },
    { advance: 1_000, answer: ok },
    { answer: { status: 429, headers: {}, body: "" } },
    { answer: ok },
  ],
  "refusals": [
    { answer: { status: 401, headers: {}, body: "" } },
    { answer: { status: 404, headers: {}, body: '{"message":"Not Found"}' } },
    { answer: { status: 422, headers: {}, body: '{"message":"Validation Failed","errors":[{"resource":"PullRequest","code":"custom","message":"A pull request already exists."},{"field":"base","code":"invalid"},"plain",{"code":"missing"}]}' } },
    { answer: { status: 500, headers: {}, body: "<html>" } },
    { answer: { status: 403, headers: {}, body: '{"message":"Resource not accessible by integration"}' } },
    { answer: { status: 304, headers: {}, body: "" } },
    { etag: true, answer: { status: 304, headers: {}, body: "" } },
  ],
};

const runScript = async (steps) => {
  let pending;
  const http = Layer.succeed(
    HttpClient.HttpClient,
    HttpClient.make((request) =>
      Effect.sync(() => {
        const answer = pending;
        pending = undefined;
        return HttpClientResponse.fromWeb(
          request,
          new Response(answer.status === 304 ? null : answer.body, {
            status: answer.status,
            headers: answer.headers,
          }),
        );
      }),
    ),
  );
  const layer = Rest.layer.pipe(
    Layer.provide(http),
    Layer.provide(
      Layer.succeed(Credentials.GitHubCredentials, {
        get: () =>
          Effect.succeed({
            host: "github.com",
            token: Redacted.make("t"),
            source: "gh",
            account: "octo",
            fingerprint: "github.com:f",
          }),
        saved: () => Effect.succeed(Option.none()),
        fingerprint: () => Effect.succeed("github.com:f"),
        invalidate: () => Effect.void,
      }),
    ),
    Layer.provide(
      Layer.mock(AppSignIn.GitHubAppSignIn)({
        token: () => Effect.succeed(Option.none()),
        invalidate: () => Effect.void,
      }),
    ),
    Layer.provide(Quota.layer),
    Layer.provide(RateLimit.layer),
    Layer.provideMerge(TestClock.layer()),
  );
  const runtime = ManagedRuntime.make(layer);
  await runtime.runPromise(TestClock.setTime(now));
  const outcomes = [];
  for (const step of steps) {
    if (step.advance) await runtime.runPromise(TestClock.adjust(step.advance));
    pending = step.answer;
    const outcome = await runtime.runPromise(
      Effect.gen(function* () {
        const rest = yield* Rest.GitHubRest;
        return yield* rest
          .rest({
            host: "github.com",
            operation: "op",
            path: "x",
            ...(step.interactive ? { allowReserve: true } : {}),
            ...(step.etag ? { ifNoneMatch: '"e"' } : {}),
          })
          .pipe(
            Effect.match({
              onSuccess: (response) => ({ status: response.status }),
              onFailure: (error) => ({
                tag: error._tag,
                message: error.message,
                ...(error.retryAt === undefined ? {} : { retryAt: error.retryAt }),
              }),
            }),
          );
      }),
    );
    outcomes.push({ ...outcome, sent: pending === undefined });
  }
  await runtime.dispose();
  return { steps, outcomes };
};

const runs = [];
for (const [name, steps] of Object.entries(scripts)) {
  runs.push({ name, ...(await runScript(steps)) });
}

writeExpected("github", { now, urls, tokens, accounts, retryAfter, limits, hints, errors, runs });
