// Which GitLab a publish goes to: upstream's `publishHost` and
// `createRepository` over its real `GitLabCli`, with `git` and `glab` scripted.
// Each `glab` call is noted with the host and token it would have run with.
// Hosts, projects and answers are invented.

import { file, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const ManagedRuntime = await pkg("effect/ManagedRuntime");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const Spawner = await pkg("effect/process/ChildProcessSpawner");

const gitlab = "packages/source-control-gitlab/src/server";
const Cli = await file(`${gitlab}/GitLabCli.ts`);
const Provider = await file(`${gitlab}/GitLabSourceControlProvider.ts`);
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");
const HostProcess = await file("packages/shared/src/HostProcess.ts");
const Vcs = await file("packages/contracts/src/vcs.ts");

const CORP = "gitlab.corp.example";
const PORTED = "gitlab.corp.example:8443";
const made = { path_with_namespace: "group/made", web_url: "https://host.example/group/made", http_url_to_repo: "https://host.example/group/made.git", ssh_url_to_repo: "git@host.example:group/made.git" };
const signedIn = (...hosts) => hosts.map((host) => `${host}\n  ✓ Logged in to ${host} as someone (config)\n  ✓ Token: ***\n`).join("");

const on = (name, over) => ({ name, env: {}, remotes: [], config: `${CORP}\n`, status: { stderr: signedIn(CORP), code: 0 }, repository: "group/made", visibility: "private", ...over });
const remote = (url, pushUrl = url) => [["upstream", url, pushUrl]];
const CASES = [
  on("no remote, the configured host", { expectedHost: CORP }),
  on("no remote, nothing configured", { config: "\n", expectedHost: "gitlab.com" }),
  on("no remote, a host with a port", { config: `${PORTED}\n`, expectedHost: PORTED }),
  on("no remote, the configuration cannot be read", { config: null, expectedHost: CORP }),
  on("no remote, what is configured is no host", { config: "a host\nand more\n", expectedHost: CORP }),
  on("another host than the one confirmed", { expectedHost: "gitlab.com" }),
  on("one remote, confirmed by glab", { remotes: remote(`git@${CORP}:group/other.git`), expectedHost: CORP }),
  on("one remote over https with a port", { remotes: remote(`https://${PORTED}/group/other.git`), status: { stderr: signedIn(PORTED), code: 0 }, expectedHost: PORTED }),
  on("one remote glab does not name", { remotes: remote("git@github.com:group/other.git"), expectedHost: CORP }),
  on("glab names two hosts", { remotes: remote(`git@${CORP}:group/other.git`), status: { stderr: signedIn(CORP, "gitlab.com"), code: 0 }, expectedHost: CORP }),
  on("glab names no host", { remotes: remote(`git@${CORP}:group/other.git`), status: { stderr: "No GitLab instances have been authenticated with glab.\n", code: 1 }, expectedHost: CORP }),
  on("signed out of the one host", { remotes: remote(`git@${CORP}:group/other.git`), status: { stderr: `${CORP}\n  x No token found\n`, code: 1 }, expectedHost: CORP }),
  on("more from glab than is read", { remotes: remote(`git@${CORP}:group/other.git`), status: { stdout: signedIn(CORP) + "  more\n".repeat(2000), code: 0 }, expectedHost: CORP }),
  on("remotes of two hosts", { remotes: [...remote(`git@${CORP}:group/other.git`), ["second", "git@gitlab.com:group/other.git", "git@gitlab.com:group/other.git"]], expectedHost: CORP }),
  on("a push URL on another host", { remotes: remote(`git@${CORP}:group/other.git`, "git@gitlab.com:group/other.git"), expectedHost: CORP }),
  on("a remote with no host", { remotes: remote("/srv/repos/other.git"), expectedHost: CORP }),
  on("a token of the environment stays home", { env: { GITLAB_TOKEN: "env-token" }, expectedHost: CORP }),
  on("the token's own host", { env: { GITLAB_TOKEN: "env-token" }, config: "gitlab.com\n", expectedHost: "gitlab.com" }),
  on("the environment's own host", { env: { GITLAB_TOKEN: "env-token", GITLAB_HOST: CORP }, expectedHost: CORP }),
  on("nothing confirmed", {}),
  on("a project of its own", { repository: "made", expectedHost: CORP }),
  on("the project is refused", { create: null, expectedHost: CORP }),
];

const output = (stdout, stderr = "", exitCode = 0, stdoutTruncated = false) => ({
  exitCode: Spawner.ExitCode(exitCode),
  stdout,
  stderr,
  stdoutTruncated,
  stderrTruncated: false,
});

const recorded = [];
for (const test of CASES) {
  let asked = [];
  const run = (input) => {
    if (input.command === "git") {
      const lines = test.remotes.map(([name, url, push]) => `${name}\t${url} (fetch)\n${name}\t${push} (push)\n`);
      return Effect.succeed(output(lines.join("")));
    }
    const env = { ...test.env, ...input.env };
    asked.push([input.args.join(" "), env.GITLAB_HOST ?? "", env.GITLAB_TOKEN ?? ""]);
    const fail = () =>
      Effect.fail(new Vcs.VcsProcessExitError({ operation: input.operation, command: "glab", cwd: input.cwd, exitCode: 1, detail: "no", failureKind: "command-failed" }));
    if (input.args[0] === "config") return test.config === null ? fail() : Effect.succeed(output(test.config));
    if (input.args[0] === "auth") {
      const { stdout = "", stderr = "", code } = test.status;
      const limit = input.maxOutputBytes ?? 1_000_000;
      return Effect.succeed(output(stdout.slice(0, limit), stderr, code, Buffer.byteLength(stdout) > limit));
    }
    if (input.args.some((arg) => arg.startsWith("namespaces/"))) return Effect.succeed(output(JSON.stringify({ id: 9 })));
    return test.create === null ? fail() : Effect.succeed(output(JSON.stringify(made)));
  };
  const runtime = ManagedRuntime.make(
    Layer.effectContext(Effect.context()).pipe(
      Layer.provideMerge(Cli.layer),
      Layer.provideMerge(TestHost.layer({ process: { run } })),
      Layer.provideMerge(NodeServices.layer),
      Layer.provideMerge(Layer.succeed(HostProcess.Environment, test.env)),
    ),
  );
  const host = await runtime.runPromise(Effect.flatMap(Provider.make, (provider) => provider.publishHost({ cwd: "/work/app" })));
  const hostAsked = asked;
  asked = [];
  const { repository, visibility, expectedHost } = test;
  const published = await runtime.runPromise(
    Effect.flatMap(Provider.make, (provider) =>
      provider.createRepository({ cwd: "/work/app", repository, visibility, ...(expectedHost ? { expectedHost } : {}) }),
    ).pipe(
      Effect.match({
        onSuccess: (urls) => ({ ok: urls }),
        onFailure: (error) => {
          if (process.env.DEBUG_REC) console.log(String(error.cause));
          return { refused: error.detail.startsWith("The GitLab destination could not be confirmed") ? "unconfirmed" : "failed" };
        },
      }),
    ),
  );
  await runtime.dispose();
  recorded.push({ ...test, host, hostAsked, published, asked });
  console.log(test.name, host, published.refused ?? "ok", asked.length);
}
writeExpected("publish_gitlab", recorded);
