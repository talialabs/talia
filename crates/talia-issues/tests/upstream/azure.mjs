// Upstream's `IssueService` over its Azure DevOps tracker, its own `az` client
// and process runner, with a scripted `az` on PATH: what each step answers, as
// it goes on the wire, and what `az` was run with. Organizations, projects and
// people are invented.

import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { file, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const Option = await pkg("effect/Option");
const Schema = await pkg("effect/Schema");
const ManagedRuntime = await pkg("effect/ManagedRuntime");
const NodeServices = await pkg("@effect/platform-node/NodeServices");

const server = "apps/server/src";
const Service = await file(`${server}/issue/IssueService.ts`);
const Registry = await file(`${server}/issue/IssueTrackerRegistry.ts`);
const Secrets = await file(`${server}/auth/ServerSecretStore.ts`);
const Bindings = await file(`${server}/persistence/IssueTrackerBindings.ts`);
const Projects = await file(`${server}/project/ProjectService.ts`);
const Identities = await file(`${server}/project/RepositoryIdentityResolver.ts`);
const VcsProcess = await file(`${server}/vcs/VcsProcess.ts`);
const SourceControlHost = await file("packages/source-control-core/src/server/SourceControlHost.ts");
const AzureCli = await file("packages/source-control-azure-devops/src/server/AzureDevOpsCli.ts");
const AzureIssues = await file("packages/source-control-azure-devops/src/server/AzureDevOpsIssueTracker.ts");
const Contracts = await file("packages/contracts/src/issue.ts");

const scratch = mkdtempSync(join(tmpdir(), "talia-az-"));
const log = join(scratch, "calls.log");
const tool = join(scratch, "bin", "az");
mkdirSync(join(scratch, "bin"));
writeFileSync(log, "");
// Writes what it was run with to the log, then answers as the fixtures say.
// The request body's file has a new name each time, so its contents are kept.
writeFileSync(
  tool,
  `#!${process.execPath}
const { appendFileSync, readFileSync } = require("node:fs");
const { basename } = require("node:path");
const args = process.argv.slice(2);
const at = args.indexOf("--in-file");
const body = at === -1 ? null : JSON.parse(readFileSync(args[at + 1], "utf8"));
if (at !== -1) args[at + 1] = "<body>";
const stdin = args.some((arg) => arg.endsWith("=@-")) ? readFileSync(0, "utf8") : null;
import(${JSON.stringify(new URL("./azure-fixtures.mjs", import.meta.url).href)}).then(({ az }) => {
  const reply = az(args, stdin, body);
  let stdout = "";
  if (reply.body !== undefined) stdout = JSON.stringify(reply.body);
  if (reply.stdout !== undefined) stdout = reply.stdout;
  const said = { stdout, stderr: reply.stderr ?? "", code: reply.code ?? 0 };
  appendFileSync(${JSON.stringify(log)}, JSON.stringify({ args, stdin, body, cwd: basename(process.cwd()), reply: said }) + "\\n");
  process.stderr.write(said.stderr);
  process.stdout.write(said.stdout);
  process.exitCode = said.code;
});
`,
);
chmodSync(tool, 0o755);
process.env.PATH = `${join(scratch, "bin")}:${process.env.PATH}`;

const identity = (host, path) => ({
  canonicalKey: `${host}/${path.toLowerCase()}`,
  locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://${host}/${path}` },
  provider: "azure-devops",
  owner: path.split("/").slice(0, -1).join("/"),
  name: path.split("/").at(-1),
  displayName: path,
});
const project = (id, host, path) => {
  mkdirSync(join(scratch, id));
  return {
    id,
    title: `Project ${id}`,
    workspaceRoot: join(scratch, id),
    repositoryIdentity: identity(host, path),
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-01-01T00:00:00.000Z",
    updatedAt: "2026-01-01T00:00:00.000Z",
  };
};
const projects = [
  project("p1", "dev.azure.com", "acme/Web%20Shop/_git/Site"),
  project("p2", "old.visualstudio.com", "Tool/_git/Tool"),
];

const host = Layer.effect(
  SourceControlHost.SourceControlHost,
  Effect.gen(function* () {
    const vcs = yield* VcsProcess.VcsProcess;
    return { process: { run: vcs.run } };
  }),
).pipe(Layer.provide(VcsProcess.layer), Layer.provide(NodeServices.layer));

const registry = Layer.effect(
  Registry.IssueTrackerRegistry,
  Effect.gen(function* () {
    return Registry.fromTrackers([yield* AzureIssues.make]);
  }),
).pipe(Layer.provide(AzureCli.layer), Layer.provide(host), Layer.provide(NodeServices.layer));

const layer = Service.layer.pipe(
  Layer.provide(registry),
  Layer.provide(Layer.mock(Secrets.ServerSecretStore)({ get: () => Effect.succeed(Option.none()) })),
  Layer.provide(
    Layer.mock(Bindings.IssueTrackerBindingsRepository)({
      list: () => Effect.succeed(new Map()),
      listAccounts: Effect.succeed([]),
    }),
  ),
  Layer.provide(
    Layer.mock(Projects.ProjectService)({
      listShells: () => Effect.succeed(projects),
      getShell: (id) => Effect.succeed(Option.fromNullishOr(projects.find((each) => each.id === id))),
    }),
  ),
  Layer.provide(Layer.mock(Identities.RepositoryIdentityResolver)({ resolve: () => Effect.succeed(null) })),
  Layer.provide(NodeServices.layer),
);
const runtime = ManagedRuntime.make(layer);

const ANSWERS = {
  list: Contracts.IssueListResult,
  detail: Contracts.IssueDetail,
  comments: Contracts.IssueCommentsPage,
  summaries: Schema.Array(Contracts.IssueSummary),
  templates: Contracts.IssueTemplateList,
  candidates: Contracts.IssueCandidates,
  create: Contracts.IssueCreateResult,
};
const IssueFailure = Schema.Union([Contracts.IssueUnavailableError, Contracts.IssueOperationError]);
const plain = (value) => JSON.parse(JSON.stringify(value, (key, each) => (key === "cause" ? undefined : each)));

const steps = [];
const step = async (method, input, note = {}) => {
  const answer = await runtime.runPromise(
    Effect.gen(function* () {
      const issues = yield* Service.IssueService;
      return yield* method === "resolveUrl"
        ? issues.resolveUrl(input.url, input.preferred)
        : issues[method](input);
    }).pipe(
      Effect.match({
        onSuccess: (value) => ({
          ok:
            method === "resolveUrl"
              ? plain(value)
              : ANSWERS[method] === undefined
                ? null
                : plain(Schema.encodeSync(ANSWERS[method])(value)),
        }),
        onFailure: (error) => ({ error: plain(Schema.encodeSync(IssueFailure)(error)) }),
      }),
    ),
  );
  const calls = readFileSync(log, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line));
  writeFileSync(log, "");
  steps.push({ method, input, answer, calls, ...note });
};

const ref = (projectId = "p1") => ({
  projectId,
  tracker: "azure-devops",
  host: projectId === "p1" ? "dev.azure.com" : "old.visualstudio.com",
  scope: projectId === "p1" ? "acme/Web Shop" : "Tool",
});
const at = (key, projectId) => ({ ...ref(projectId), key });
const only = { projectId: "p1" };

await step("list", { state: "open" });
await step("list", { ...only, state: "closed", involvement: "assigned", assignee: "alan@example.test", query: " it's ", labels: ["ui", "cra'sh"], sort: "created", limit: 2 });
await step("list", { ...only, state: "all", involvement: "authored", limit: 100 });
await step("list", { ...only, state: "open", involvement: "mentioned", refresh: true });
for (const cursor of ["2026-02-07T00:00:00.5Z|7", "x"]) {
  await step("list", { ...only, state: "open", cursors: { "dev.azure.com acme/web shop": cursor } });
}
for (const query of ["none", "explode", "limit", "signed out", "garbage"]) {
  await step("list", { ...only, state: "open", query });
}

await step("detail", at("7"));
await step("detail", at("9"));
for (const key of ["8", "404", "401", "429", "x", "07"]) await step("detail", at(key));
await step("detail", at("8", "p2"));

await step("comments", { ...at("7"), cursor: "older" });
await step("comments", { ...at("7"), cursor: "@secret" });

await step("summaries", { ...ref(), keys: ["7", "9", "7"] });
await step("summaries", { ...ref(), keys: ["x", "404"] });
await step("templates", ref());
await step("candidates", ref());

await step("create", { ...ref(), title: "New", body: "Words", labels: ["ui", "crash"], assignees: ["bea@example.test"] });
await step("create", { ...ref(), title: "@title", body: "@body", labels: [], assignees: [] });
await step("create", { ...ref(), title: "New", body: "", labels: [], assignees: ["a", "b"] });
await step("create", { ...ref(), title: "New", body: "", labels: ["@x"], assignees: [] });
await step("comment", { ...at("7"), body: "@said" });
await step("comment", { ...at("x"), body: "Said" });
await step("update", { ...at("7"), title: "Renamed", labels: ["a", "b"], assignees: ["bea@example.test"] });
await step("update", { ...at("7"), title: "@t", body: "@b", labels: [], assignees: [] });
await step("update", { ...at("9"), body: "Plain" });
await step("update", { ...at("7"), body: "Steps" });
await step("update", { ...at("8"), title: "Elsewhere" });
await step("update", { ...at("7"), assignees: ["@x"] });
for (const state of ["Closed", "Resolved", "Done", "Nope"]) await step("setState", { ...at("7"), state });
await step("react", { ...at("7"), subjectId: "101", content: "heart", reacted: true });
await step("react", { ...at("7"), subjectId: "101", content: "thumbs-up", reacted: false });
await step("react", { ...at("7"), subjectId: "101", content: "hooray", reacted: true });
await step("react", { ...at("7"), subjectId: "101", content: "eyes", reacted: true });
await step("react", { ...at("7"), content: "heart", reacted: true });
await step("react", { ...at("7"), subjectId: "x", content: "heart", reacted: true });
await step("react", { ...at("9"), subjectId: "101", content: "laugh", reacted: true });

for (const url of [
  "https://dev.azure.com/acme/Web%20Shop/_workitems/edit/7",
  "https://dev.azure.com/ACME/web%20shop/_workitems/edit/7/",
  "https://old.visualstudio.com/Tool/_workitems/edit/8",
  "https://old.visualstudio.com/DefaultCollection/Tool/_workitems/edit/8",
  "https://dev.azure.com/acme/Other/_workitems/edit/7",
  "https://other.visualstudio.com/Tool/_workitems/edit/8",
  "https://server.test/tfs/Proj/_workitems/edit/3",
  "https://dev.azure.com/acme/_workitems/edit/3",
  "https://dev.azure.com/acme/Web%20Shop/_workitems/edit/0",
]) {
  await step("resolveUrl", { url });
}

// Without `az`.
rmSync(tool);
process.env.PATH = join(scratch, "bin");
await step("list", { state: "open" }, { missing: true });
await step("detail", { ...at("8", "p2"), refresh: true }, { missing: true });

await runtime.dispose();
rmSync(scratch, { recursive: true, force: true });
writeExpected("azure", { projects: projects.map(({ id, repositoryIdentity }) => ({ id, repositoryIdentity })), steps });
