// What publishing asks Azure DevOps: upstream's `createRepository` over its real
// `AzureDevOpsCli`, with `git` and `az` scripted. Organizations, projects and
// answers are invented; the words of the failures are the CLI extension's own.

import { file, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const ManagedRuntime = await pkg("effect/ManagedRuntime");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const Spawner = await pkg("effect/process/ChildProcessSpawner");

const azure = "packages/source-control-azure-devops/src/server";
const Cli = await file(`${azure}/AzureDevOpsCli.ts`);
const Provider = await file(`${azure}/AzureDevOpsSourceControlProvider.ts`);
const Core = await file("packages/source-control-core/src/server/SourceControlProvider.ts");
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");
const HostProcess = await file("packages/shared/src/HostProcess.ts");
const Vcs = await file("packages/contracts/src/vcs.ts");

const made = {
  name: "made",
  project: { name: "Shop", visibility: "private" },
  webUrl: "https://dev.azure.com/acme/Shop/_git/made",
  remoteUrl: "https://acme@dev.azure.com/acme/Shop/_git/made",
  sshUrl: "git@ssh.dev.azure.com:v3/acme/Shop/made",
};
const OTHER = "https://acme@dev.azure.com/acme/Shop%20Two/_git/other";
const NO_ORGANIZATION = "ERROR: --organization must be specified. The value should be the URI of your Azure DevOps organization, for example: https://dev.azure.com/MyOrganization/.";
const NO_PROJECT = "ERROR: --project must be specified. The value should be the ID or name of a team project.";

const on = (name, over) => ({ name, repository: "Shop/made", visibility: "private", remotes: [], replies: [{ stdout: JSON.stringify(made) }], ...over });
const failed = (stderr, code = 1) => ({ replies: [{ stderr, code }] });
const CASES = [
  on("a project's repository", {}),
  on("public asks the same", { visibility: "public" }),
  on("spaces around the parts", { repository: " My Shop / made " }),
  on("in a checkout of the organization", { remotes: [["other", OTHER]] }),
  on("a name alone in a checkout of the organization", { repository: "made", remotes: [["origin", OTHER]] }),
  on("a name alone", { repository: "made" }),
  on("origin is elsewhere", { remotes: [["origin", "git@github.com:octo/other.git"], ["other", OTHER]] }),
  on("by its full URL", { repository: "https://dev.azure.com/acme/My%20Shop/_git/made" }),
  on("by a full URL with a password, which stays here", { repository: "https://octo:hunter2@dev.azure.com/acme/Shop/_git/made" }),
  on("by its URL of a legacy host", { repository: "https://acme.visualstudio.com/DefaultCollection/Shop/_git/made" }),
  on("by its SSH address", { repository: "git@ssh.dev.azure.com:v3/acme/Shop/made" }),
  on("a URL rather than the checkout's organization", { repository: "https://dev.azure.com/zeta/Shop/_git/made", remotes: [["origin", OTHER]] }),
  on("a name that az would read as a file", { repository: "Shop/@made" }),
  on("a project that az would read as a file", { repository: "@Shop/made" }),
  on("both", { repository: "@Shop/@made", replies: [{ stdout: JSON.stringify({ id: "0f0f0f0f-1111-2222-3333-444444444444" }) }, { stdout: JSON.stringify(made) }] }),
  on("both, and the project cannot be read", { repository: "@Shop/@made", replies: [{ stderr: "ERROR: VS800075: The project with id '@Shop' does not exist.", code: 1 }] }),
  on("a name that starts with a dash", { repository: "Shop/-made" }),
  on("the name is taken", failed("ERROR: TF400948: A Git repository with the name made already exists.")),
  on("no such project", failed("ERROR: TF200016: The following project does not exist: Shop. Verify that the name of the project is correct.")),
  on("signed out", failed("ERROR: Before you can run Azure DevOps commands, you need to run the login command (az login if using AAD/MSA identity else az devops login if using PAT token) to setup credentials.")),
  on("throttled", failed("ERROR: TF400733: The request has been canceled: Request was blocked due to exceeding usage of resource.")),
  on("arguments az does not take", failed("ERROR: 'repos' is misspelled or not recognized by the system.", 2)),
  on("no organization is known", failed(NO_ORGANIZATION)),
  on("no project is known", { repository: "made", ...failed(NO_PROJECT) }),
  on("the server fails", failed("ERROR: Operation returned an invalid status code 'Bad Gateway'")),
  on("the server says that it failed", failed("ERROR: TF400898: An Internal Error Occurred. Activity Id: 1.")),
  on("the connection is lost", failed("ERROR: ('Connection aborted.', RemoteDisconnected('Remote end closed connection without response'))")),
  on("an answer that cannot be read", { replies: [{ stdout: "<html>" }] }),
  on("an answer without addresses", { replies: [{ stdout: JSON.stringify({ name: "made" }) }] }),
];

const recorded = [];
for (const test of CASES) {
  const asked = [];
  const replies = [...test.replies];
  const output = (stdout) => ({ exitCode: Spawner.ExitCode(0), stdout, stderr: "", stdoutTruncated: false, stderrTruncated: false });
  const run = (input) => {
    if (input.command === "git") {
      return Effect.succeed(output(test.remotes.map(([name, url]) => `${name}\t${url} (fetch)\n${name}\t${url} (push)\n`).join("")));
    }
    asked.push({ args: input.args, ...(input.stdin === undefined ? {} : { stdin: input.stdin }) });
    const { stdout = "", stderr = "", code = 0 } = replies.shift();
    if (code === 0) return Effect.succeed(output(stdout));
    return Effect.fail(
      new Vcs.VcsProcessExitError({ operation: input.operation, command: "az", cwd: input.cwd, exitCode: code, detail: "no", failureKind: input.classifyFailure(stderr) ?? "command-failed" }),
    );
  };
  const runtime = ManagedRuntime.make(
    Layer.effectContext(Effect.context()).pipe(
      Layer.provideMerge(Cli.layer),
      Layer.provideMerge(TestHost.layer({ process: { run } })),
      Layer.provideMerge(NodeServices.layer),
      Layer.provideMerge(Layer.succeed(HostProcess.Environment, {})),
    ),
  );
  const published = await runtime.runPromise(
    Effect.flatMap(Provider.make, (provider) => {
      if (provider.publishHost) throw new Error("upstream names a host now");
      // `publishRepository` trims.
      return provider.createRepository({ cwd: "/work/app", repository: test.repository.trim(), visibility: test.visibility });
    }).pipe(
      Effect.match({
        onSuccess: (urls) => ({ ok: urls }),
        onFailure: (error) => ({ refused: Core.userFacingSourceControlDetail(error.cause) ?? null }),
      }),
    ),
  );
  await runtime.dispose();
  recorded.push({ ...test, published, asked });
  console.log(test.name, JSON.stringify(published), asked.map((one) => JSON.stringify(one)).join(", "));
}
writeExpected("publish_azure", recorded);
