// What publishing asks Bitbucket: upstream's `BitbucketApi.createRepository`.
// Accounts, projects and answers are invented; the script answers every request.

import { Effect, Layer, ManagedRuntime, RateLimit } from "./harness.mjs";
import { file, pkg, writeExpected } from "./lib.mjs";

const ConfigProvider = await pkg("effect/ConfigProvider");
const { HttpClient, HttpClientResponse } = await pkg("effect/http");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const Api = await file("packages/source-control-bitbucket/src/server/BitbucketApi.ts");
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");

const API = "https://api.bitbucket.org/2.0";
const made = {
  full_name: "acme/made",
  links: {
    html: { href: "https://bitbucket.org/acme/made" },
    clone: [
      { name: "https", href: "https://bitbucket.org/acme/made.git" },
      { name: "ssh", href: "git@bitbucket.org:acme/made.git" },
    ],
  },
};

const on = (name, over) => ({ name, repository: "acme/made", visibility: "private", ...over });
const CASES = [
  on("a project of a workspace", {}),
  on("public, written as a path with .git", { repository: " team space/acme/made.git ", visibility: "public" }),
  on("no workspace", { repository: "made" }),
  on("the name is taken", { status: 400 }),
  on("the token is refused", { status: 401 }),
  on("the server fails", { status: 500 }),
  on("an answer that cannot be read", { text: "<html>" }),
];

const recorded = [];
for (const test of CASES) {
  const asked = [];
  const http = Layer.succeed(
    HttpClient.HttpClient,
    HttpClient.make((request, url) => {
      const body = request.body?.body ? JSON.parse(new TextDecoder().decode(request.body.body)) : undefined;
      const reply = test.status
        ? { status: test.status, body: { error: { message: "no" } } }
        : test.text
          ? { status: 200, text: test.text }
          : { status: 200, body: made };
      asked.push({ method: request.method, path: url.href.slice(API.length), body, reply });
      return Effect.succeed(
        HttpClientResponse.fromWeb(request, new Response(reply.text ?? JSON.stringify(reply.body), { status: reply.status })),
      );
    }),
  );
  const runtime = ManagedRuntime.make(
    Api.layer.pipe(
      Layer.provide(RateLimit.layer),
      Layer.provide(http),
      Layer.provideMerge(TestHost.layer({ git: {} })),
      Layer.provide(NodeServices.layer),
      Layer.provideMerge(
        ConfigProvider.layer(ConfigProvider.fromEnv({ env: { T3CODE_BITBUCKET_ACCESS_TOKEN: "invented" } })),
      ),
    ),
  );
  const { repository, visibility } = test;
  const published = await runtime.runPromise(
    Effect.flatMap(Api.BitbucketApi, (api) =>
      api.createRepository({ cwd: "/work/app", repository, visibility }),
    ).pipe(
      Effect.match({
        onSuccess: (urls) => ({ ok: urls }),
        onFailure: (error) => ({ refused: error.userFacingDetail ?? null }),
      }),
    ),
  );
  await runtime.dispose();
  recorded.push({ ...test, published, asked });
  console.log(test.name, JSON.stringify(published), asked.map((one) => `${one.method} ${one.path} ${JSON.stringify(one.body)}`).join(", "));
}
writeExpected("publish_bitbucket", recorded);
