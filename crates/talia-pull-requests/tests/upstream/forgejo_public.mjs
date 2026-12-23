// A pull request on codeberg.org when no project has a checkout on it:
// upstream's `PullRequestService`, Forgejo provider and `ForgejoCli`, over a
// `gt` and a `git` that this script answers. The selected project is a folder
// of a repository on GitHub. Accounts and answers are invented.

import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { answer, CASES, reference } from "./forgejo.mjs";
import { Effect, Layer, ManagedRuntime, Option, RateLimit } from "./harness.mjs";
import { file, pkg, writeExpected } from "./lib.mjs";

const PubSub = await pkg("effect/PubSub");
const NodeCrypto = await pkg("@effect/platform-node/NodeCrypto");
const Spawner = await pkg("effect/process/ChildProcessSpawner");
const ConfigProvider = await pkg("effect/ConfigProvider");
const { HttpClient, HttpClientResponse } = await pkg("effect/http");
const NodeServices = await pkg("@effect/platform-node/NodeServices");

const server = "apps/server/src";
const Service = await file(`${server}/pullRequest/PullRequestService.ts`);
const Registry = await file(`${server}/pullRequest/PullRequestProviderRegistry.ts`);
const ReadCache = await file(`${server}/pullRequest/PullRequestReadCache.ts`);
const Viewed = await file(`${server}/persistence/PullRequestFilesViewed.ts`);
const Settings = await file(`${server}/serverSettings.ts`);
const Projects = await file(`${server}/project/ProjectService.ts`);
const Identities = await file(`${server}/project/RepositoryIdentityResolver.ts`);
const SourceControl = await file(`${server}/sourceControl/SourceControlProviderRegistry.ts`);
const Contracts = await file("packages/contracts/src/index.ts");
const HostProcess = await file("packages/shared/src/HostProcess.ts");
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");
const Provider = await file("packages/source-control-forgejo/src/server/ForgejoPullRequestProvider.ts");
const Cli = await file("packages/source-control-forgejo/src/server/ForgejoCli.ts");

const HOST = "codeberg.org";
const ELSEWHERE = "https://github.com/acme/tool.git";
const project = {
  id: "app",
  title: "app",
  workspaceRoot: "/work/app",
  repositoryIdentity: {
    canonicalKey: "github.com/acme/tool",
    locator: { source: "git-remote", remoteName: "origin", remoteUrl: ELSEWHERE },
    provider: "github",
    owner: "acme",
    name: "tool",
    displayName: "acme/tool",
  },
  scripts: [],
};

const ran = (stdout = "", exit = 0, stderr = "") => ({
  exitCode: Spawner.ExitCode(exit),
  stdout,
  stderr,
  stdoutTruncated: false,
  stderrTruncated: false,
  stdoutInvalidUtf8: false,
});

/** Upstream's service, and what it asked `gt`. */
const serve = (signedIn) => {
  const asked = [];
  const run = ({ command, args, stdin }) =>
    Effect.sync(() => {
      const line = args.join(" ");
      if (command === "git") return ran(`origin\t${ELSEWHERE} (fetch)\norigin\t${ELSEWHERE} (push)\n`);
      if (command !== "gt") throw new Error(`no answer for ${command} ${line}`);
      if (line.startsWith("auth status"))
        return ran(JSON.stringify(signedIn.map((host) => ({ host: `https://${host}`, user: "octo", active: true, verified: true }))));
      if (args[0] !== "api") throw new Error(`no answer for gt ${line}`);
      const method = args[args.indexOf("--method") + 1];
      const url = new URL(args.at(-1));
      if (url.origin !== `https://${HOST}`) throw new Error(`asked ${url.origin}`);
      const path = `${url.pathname.slice("/api/v1/".length)}${url.search}`;
      const reply = answer(method, path);
      asked.push({ method, path, ...(stdin === undefined ? {} : { body: JSON.parse(stdin) }), reply });
      const status = reply.status ?? 200;
      return ran(
        reply.text ?? JSON.stringify(reply.body),
        status >= 300 ? 1 : 0,
        `HTTP/1.1 ${status}\nLink: <x>; rel=${reply.more ? "next" : "last"}\n`,
      );
    });
  const http = Layer.succeed(
    HttpClient.HttpClient,
    HttpClient.make((request) => Effect.succeed(HttpClientResponse.fromWeb(request, new Response("{}", { status: 404 })))),
  );
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "forgejo-public-"));
  const cli = Cli.layer.pipe(
    Layer.provide(TestHost.layer({ process: { run } })),
    Layer.provide(http),
    Layer.provide(NodeServices.layer),
    Layer.provide(ConfigProvider.layer(ConfigProvider.fromEnv({ env: {} }))),
  );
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
      Layer.provide(cli),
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
      Layer.provide(Layer.mock(Viewed.PullRequestFilesViewedRepository)({})),
      Layer.provide(
        Layer.succeed(ReadCache.PullRequestReadCache, {
          get: (_key, lookup) => lookup,
          invalidate: () => Effect.void,
        }),
      ),
      Layer.provide(NodeCrypto.layerSecureRandom),
    ),
  );
  const call = (method, input, options) =>
    runtime.runPromise(
      Effect.gen(function* () {
        const pullRequests = yield* Service.PullRequestService;
        return yield* pullRequests[method](input, options).pipe(
          Effect.match({
            onSuccess: (ok) => ({ ok: ok === undefined ? null : ok }),
            onFailure: (error) => ({ error: JSON.parse(JSON.stringify(error)) }),
          }),
        );
      }).pipe(
        Effect.provideService(HostProcess.HomeDirectory, root),
        Effect.provideService(HostProcess.Environment, { PATH: root, HOME: root }),
        Effect.provideService(HostProcess.Platform, "linux"),
      ),
    );
  const dispose = async () => {
    await runtime.dispose();
    NodeFS.rmSync(root, { recursive: true, force: true });
  };
  return { call, asked, dispose };
};

const recorded = [];
for (const name of ["one pull request", "its conversation", "its changes", "the summary of 4", "a label put on"]) {
  const test = CASES.find((each) => each.name === name);
  const input = { ...test.input, host: HOST };
  const upstream = serve(["forgejo.example.test", HOST]);
  const said = await upstream.call(test.method, input, test.options);
  if (said.error) delete said.error.cause;
  recorded.push({ ...test, input, answer: said, asked: upstream.asked });
  console.log(name, said.error ? JSON.stringify(said.error).slice(0, 300) : "ok", upstream.asked.length);
  await upstream.dispose();
}
// Without an account on codeberg.org, what a person is told.
{
  const upstream = serve(["forgejo.example.test"]);
  const input = { ...reference, host: HOST };
  const said = await upstream.call("detail", input);
  delete said.error.cause;
  recorded.push({ name: "no account on it", method: "detail", input, answer: said, asked: upstream.asked });
  console.log("no account", JSON.stringify(said).slice(0, 400), upstream.asked.length);
  await upstream.dispose();
}
writeExpected("forgejo_public", recorded);
