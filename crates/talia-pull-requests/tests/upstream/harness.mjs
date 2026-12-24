// Upstream's GitHub API client over a scripted HTTP client: every request is
// noted and answered by the script, so nothing leaves the machine.

import { file, pkg } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const Option = await pkg("effect/Option");
const Redacted = await pkg("effect/Redacted");
const ManagedRuntime = await pkg("effect/ManagedRuntime");
const TestClock = await pkg("effect/testing/TestClock");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const NodeCrypto = await pkg("@effect/platform-node/NodeCrypto");
const { HttpClient, HttpClientResponse } = await pkg("effect/http");

const github = "packages/source-control-github/src/server";
const Api = await file(`${github}/GitHubPullRequestApi.ts`);
const AppAccess = await file(`${github}/GitHubAppAccess.ts`);
const Policy = await file(`${github}/GitHubRequestPolicy.ts`);
const Rest = await file(`${github}/GitHubRest.ts`);
const Quota = await file(`${github}/GitHubQuota.ts`);
const Credentials = await file(`${github}/GitHubCredentials.ts`);
const AppSignIn = await file(`${github}/GitHubAppSignIn.ts`);
const RateLimit = await file("packages/source-control-core/src/server/SourceControlRateLimit.ts");
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");

export { Effect, Layer, ManagedRuntime, Option, RateLimit };

/**
 * Upstream's store of files ticked as viewed, as a list of rows, which the
 * scripts record as it is left.
 */
export const tickStore = (rows) => {
  const fields = ["provider", "host", "repository", "number", "viewer"];
  const same = (scope) => (row) => fields.every((field) => row[field] === scope[field]);
  return {
    list: (scope) =>
      Effect.sync(() => ({
        files: rows.filter(same(scope)).map(({ path, revision }) => ({ path, revision })).sort((a, b) => (a.path < b.path ? -1 : 1)),
        truncated: false,
      })),
    set: ({ files, viewedAt: _at, ...scope }) =>
      Effect.sync(() => {
        for (const file of files) {
          const at = rows.findIndex((row) => same(scope)(row) && row.path === file.path);
          if (at !== -1) rows.splice(at, 1);
          if (file.viewed) rows.push({ ...scope, path: file.path, revision: file.revision });
        }
      }),
  };
};
export const now = 1_700_000_000_000;

/**
 * `answer(request)` gets `{method, path, body}` and returns `{status?, headers?,
 * body}`. Returns `{run, requests, dispose}`; `run` runs an effect over the
 * API client. `login(host, repository)` names whose token is handed out at each
 * moment, for a repository or, without one, for the host; without it, always
 * `octo`'s.
 */
export const layers = (answer, { login } = {}) => {
  const requests = [];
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
        requests.push(seen);
        const reply = answer(seen, request.headers);
        const status = reply.status ?? 200;
        return HttpClientResponse.fromWeb(
          request,
          new Response(
            status === 304 ? null : typeof reply.body === "string" ? reply.body : JSON.stringify(reply.body),
            { status, headers: { "content-type": "application/json", ...reply.headers } },
          ),
        );
      }),
    ),
  );
  const account = (host, repository) => login?.(host, repository) ?? "octo";
  const credentials = Layer.succeed(Credentials.GitHubCredentials, {
    get: (host, repository) =>
      Effect.sync(() => {
        const name = account(host, repository);
        return {
          host: "github.com",
          token: Redacted.make(login === undefined ? "test-token" : `token-${name}`),
          source: "gh",
          account: name,
          fingerprint: login === undefined ? "github.com:f" : `github.com:${name}`,
        };
      }),
    saved: () => Effect.succeed(Option.none()),
    fingerprint: (_host, token) =>
      Effect.succeed(login === undefined ? "github.com:f" : `github.com:${token.replace("token-", "")}`),
    invalidate: () => Effect.void,
  });
  const signedOut = Layer.mock(AppSignIn.GitHubAppSignIn)({
    token: () => Effect.succeed(Option.none()),
    invalidate: () => Effect.void,
  });
  const layer = Api.layer.pipe(
    Layer.provideMerge(AppAccess.layer),
    Layer.provideMerge(Rest.layer),
    Layer.provideMerge(Policy.layer),
    Layer.provideMerge(signedOut),
    Layer.provideMerge(Quota.layer),
    Layer.provideMerge(RateLimit.layer),
    Layer.provideMerge(http),
    Layer.provideMerge(credentials),
    Layer.provide(NodeCrypto.layer),
    Layer.provide(TestHost.layer()),
    Layer.provide(NodeServices.layer),
  );
  return { requests, layer };
};

export const api = async (answer) => {
  const { requests, layer } = layers(answer);
  const runtime = ManagedRuntime.make(layer);
  return {
    requests,
    run: (use) =>
      runtime.runPromise(
        Effect.gen(function* () {
          const client = yield* Api.GitHubPullRequestApi;
          return yield* use(client).pipe(
            Effect.match({
              onSuccess: (value) => ({ ok: value }),
              onFailure: (error) => ({ error: { tag: error._tag, message: error.message } }),
            }),
          );
        }),
      ),
    dispose: () => runtime.dispose(),
  };
};
