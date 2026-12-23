// Who discovery says a Bitbucket token is for: upstream's
// `BitbucketApi.probeAuth`. Accounts and answers are invented.

import { Effect, Layer, ManagedRuntime, RateLimit } from "./harness.mjs";
import { file, pkg, writeExpected } from "./lib.mjs";

const ConfigProvider = await pkg("effect/ConfigProvider");
const { HttpClient, HttpClientError, HttpClientResponse } = await pkg("effect/http");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const Api = await file("packages/source-control-bitbucket/src/server/BitbucketApi.ts");
const Option = await pkg("effect/Option");
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");

const ACCESS = { T3CODE_BITBUCKET_ACCESS_TOKEN: "invented" };
const EMAIL = { T3CODE_BITBUCKET_EMAIL: "you@example.test", T3CODE_BITBUCKET_API_TOKEN: "invented" };
const who = { username: "octo", display_name: "Octo", account_id: "1" };
const on = (name, env, status, body) => ({ name, env, status, body });
const CASES = [
  on("an API token of an account", EMAIL, 200, who),
  on("no username", EMAIL, 200, { display_name: "Octo Cat", account_id: "1" }),
  on("an account id alone", ACCESS, 200, { account_id: "1" }),
  on("no name at all", EMAIL, 200, {}),
  on("a blank name", EMAIL, 200, { username: " ", display_name: "Octo" }),
  on("refused", EMAIL, 401, { error: { message: "no" } }),
  on("an access token refused", ACCESS, 403, { error: { message: "no" } }),
  on("unreachable", EMAIL, 0, null),
  on("nothing set up", {}, 200, who),
];

const recorded = [];
for (const test of CASES) {
  const asked = [];
  const http = Layer.succeed(
    HttpClient.HttpClient,
    HttpClient.make((request, url) => {
      asked.push(url.pathname);
      if (!test.status) return Effect.fail(
        new HttpClientError.HttpClientError({ reason: new HttpClientError.TransportError({ request }) }),
      );
      return Effect.succeed(
        HttpClientResponse.fromWeb(request, new Response(JSON.stringify(test.body), { status: test.status })),
      );
    }),
  );
  const runtime = ManagedRuntime.make(
    Api.layer.pipe(
      Layer.provide(RateLimit.layer),
      Layer.provide(http),
      Layer.provideMerge(TestHost.layer({ git: {} })),
      Layer.provide(NodeServices.layer),
      Layer.provideMerge(ConfigProvider.layer(ConfigProvider.fromEnv({ env: test.env }))),
    ),
  );
  const auth = await runtime.runPromise(Effect.flatMap(Api.BitbucketApi, (api) => api.probeAuth));
  await runtime.dispose();
  const value = (option) => (Option.isSome(option) ? option.value : null);
  const said = { status: auth.status, account: value(auth.account), host: value(auth.host), detail: value(auth.detail) };
  recorded.push({ ...test, auth: said, asked });
  console.log(test.name, JSON.stringify(said), asked.join(","));
}
writeExpected("probe_bitbucket", recorded);
