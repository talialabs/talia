// What publishing asks a Forgejo or Gitea server: upstream's `createRepository`
// with `ForgejoCli` answering. Which server is asked is `ForgejoCli`'s to say and
// not recorded here. Accounts, projects and answers are invented.

import { file, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const ManagedRuntime = await pkg("effect/ManagedRuntime");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const Spawner = await pkg("effect/process/ChildProcessSpawner");

const forgejo = "packages/source-control-forgejo/src/server";
const Cli = await file(`${forgejo}/ForgejoCli.ts`);
const Provider = await file(`${forgejo}/ForgejoSourceControlProvider.ts`);
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");

const made = { full_name: "octo/made", clone_url: "https://forgejo.example.test/octo/made.git", ssh_url: "git@forgejo.example.test:octo/made.git" };

const on = (name, over) => ({ name, repository: "octo/made", visibility: "private", login: "octo", ...over });
const CASES = [
  on("the account's own", {}),
  on("the account's own in other letters, public", { repository: "Octo/made", visibility: "public" }),
  on("an organisation's", { repository: "acme+co/made" }),
  on("the name is taken", { repository: "acme/made", refused: 409 }),
  on("the organisation is not the account's", { repository: "acme/made", refused: 403 }),
  on("the server fails", { refused: 500 }),
  on("an answer that cannot be read", { text: "<html>" }),
  on("the account cannot be read", { userRefused: 401 }),
];

const recorded = [];
for (const test of CASES) {
  const asked = [];
  const api = (input) => {
    const method = input.method ?? "GET";
    const reply =
      input.path === "user"
        ? test.userRefused
          ? { status: test.userRefused, body: {} }
          : { body: { login: test.login } }
        : test.refused
          ? { status: test.refused, body: { message: "no" } }
          : test.text
            ? { status: 201, text: test.text }
            : { status: 201, body: made };
    asked.push({ method, path: input.path, ...(input.body === undefined ? {} : { body: input.body }), reply });
    if ((reply.status ?? 200) >= 300) {
      return Effect.fail(
        new Cli.ForgejoCliError({ command: "gt", cwd: input.cwd, detail: "no", httpStatus: reply.status }),
      );
    }
    return Effect.succeed({
      exitCode: Spawner.ExitCode(0),
      stdout: reply.text ?? JSON.stringify(reply.body),
      stderr: "",
      stdoutTruncated: false,
      stderrTruncated: false,
    });
  };
  const resolveRepository = (input) =>
    Effect.succeed({ command: "gt", login: "octo", repository: input.repository, baseUrl: "https://forgejo.example.test" });
  const runtime = ManagedRuntime.make(
    Layer.effectContext(Effect.context()).pipe(
      Layer.provideMerge(Layer.mock(Cli.ForgejoCli)({ api, resolveRepository })),
      Layer.provideMerge(TestHost.layer({ process: { run: () => Effect.die("no program is run") } })),
      Layer.provideMerge(NodeServices.layer),
    ),
  );
  const { repository, visibility } = test;
  const published = await runtime.runPromise(
    Effect.flatMap(Provider.make, (provider) =>
      provider.createRepository({ cwd: "/work/app", repository, visibility }),
    ).pipe(
      Effect.match({
        onSuccess: (urls) => ({ ok: urls }),
        onFailure: () => ({ refused: true }),
      }),
    ),
  );
  await runtime.dispose();
  recorded.push({ ...test, published, asked });
  console.log(test.name, published.refused ? "refused" : "ok", asked.map((one) => `${one.method} ${one.path}`).join(", "));
}
writeExpected("publish_forgejo", recorded);
