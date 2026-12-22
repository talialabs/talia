// Upstream's `IssueService` over its GitLab tracker, its own `glab` client and
// process runner, with a scripted `glab` on PATH: what each step answers, as it
// goes on the wire, and what `glab` was run with. Projects and people are
// invented.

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
const GitLabCli = await file("packages/source-control-gitlab/src/server/GitLabCli.ts");
const GitLabIssues = await file("packages/source-control-gitlab/src/server/GitLabIssueTracker.ts");
const Contracts = await file("packages/contracts/src/issue.ts");

const scratch = mkdtempSync(join(tmpdir(), "talia-glab-"));
const log = join(scratch, "calls.log");
const tool = join(scratch, "bin", "glab");
mkdirSync(join(scratch, "bin"));
writeFileSync(log, "");
// Writes what it was run with to the log, then answers as the fixtures say.
writeFileSync(
  tool,
  `#!${process.execPath}
const { appendFileSync, readFileSync } = require("node:fs");
const { basename } = require("node:path");
const args = process.argv.slice(2);
const stdin = args.includes("--input") ? readFileSync(0, "utf8") : null;
import(${JSON.stringify(new URL("./gitlab-fixtures.mjs", import.meta.url).href)}).then(({ glab }) => {
  const reply = glab(args, stdin);
  const env = { GITLAB_HOST: process.env.GITLAB_HOST ?? null, GITLAB_TOKEN: process.env.GITLAB_TOKEN ?? null };
  let stdout = "";
  if (reply.body !== undefined) {
    stdout = typeof reply.body === "string" ? reply.body : JSON.stringify(reply.body);
    if (args.includes("--include")) {
      const next = reply.next === undefined ? "" : "X-Next-Page: " + (reply.next ?? "") + "\\r\\n";
      stdout = "HTTP/2.0 200 OK\\r\\nContent-Type: application/json\\r\\n" + next + "\\r\\n" + stdout;
    }
  }
  const said = reply.big ? { big: true } : { stdout, stderr: reply.stderr ?? "", code: reply.code ?? 0 };
  appendFileSync(${JSON.stringify(log)}, JSON.stringify({ args, stdin, cwd: basename(process.cwd()), env, reply: said }) + "\\n");
  if (reply.big) return process.stdout.write("[" + " ".repeat(9_000_000) + "]");
  process.stderr.write(said.stderr);
  process.stdout.write(said.stdout);
  process.exitCode = said.code;
});
`,
);
chmodSync(tool, 0o755);
process.env.PATH = `${join(scratch, "bin")}:${process.env.PATH}`;
// The login of the default host, which no other host may be given.
process.env.GITLAB_TOKEN = "env-token-invented";

const identity = (host, path) => ({
  canonicalKey: `${host}/${path}`,
  locator: { source: "git-remote", remoteName: "origin", remoteUrl: `git@${host}:${path}.git` },
  provider: "gitlab",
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
const projects = [project("p1", "gitlab.com", "acme/group/app"), project("p2", "gitlab.example.com", "team/tool")];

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
    return Registry.fromTrackers([yield* GitLabIssues.make]);
  }),
).pipe(Layer.provide(GitLabCli.layer), Layer.provide(host), Layer.provide(NodeServices.layer));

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
      return yield* issues[method](input);
    }).pipe(
      Effect.match({
        onSuccess: (value) => ({ ok: ANSWERS[method] === undefined ? null : plain(Schema.encodeSync(ANSWERS[method])(value)) }),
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
  tracker: "gitlab",
  host: projectId === "p1" ? "gitlab.com" : "gitlab.example.com",
  scope: projectId === "p1" ? "acme/group/app" : "team/tool",
});
const at = (key, projectId) => ({ ...ref(projectId), key });
const only = { projectId: "p1" };
const cursors = (cursor) => ({ ...only, state: "open", cursors: { "gitlab.com acme/group/app": cursor } });

await step("list", { state: "open" });
await step("list", { ...only, state: "closed", involvement: "assigned", assignee: "alan", query: " fix it ", labels: ["bug", "UI"], sort: "created", limit: 2 });
await step("list", { ...only, state: "all", involvement: "assigned" });
await step("list", { ...only, state: "open", involvement: "authored", limit: 100 });
await step("list", { ...only, state: "open", involvement: "mentioned", query: "half" });
await step("list", cursors("2"));
await step("list", cursors("02"));
for (const query of ["explode", "limit", "signed out", "gone"]) await step("list", { ...only, state: "open", query });

await step("detail", at("7"));
await step("detail", at("8"));
await step("detail", at("9"));
for (const key of ["404", "401", "429", "500", "abc", "07"]) await step("detail", at(key));
await step("detail", at("2", "p2"));

await step("comments", { ...at("7"), cursor: "2:awards-2" });
await step("comments", { ...at("7"), cursor: "2" });
await step("comments", { ...at("7"), cursor: "1" });
await step("comments", { ...at("7"), cursor: "x" });

await step("summaries", { ...ref(), keys: ["7", "8", "7"] });
await step("summaries", { ...ref(), keys: ["x", "0"] });
await step("summaries", { ...ref(), keys: ["90", "7", "8"] });

await step("templates", ref());
await step("candidates", ref());

await step("create", { ...ref(), title: "New", body: "Words", labels: ["bug", "UI"], assignees: ["3", "alan"] });
await step("create", { ...ref(), title: "New", body: "", labels: [], assignees: ["nobody"] });
await step("comment", { ...at("7"), body: "Said" });
await step("comment", { ...at("x"), body: "Said" });
await step("update", { ...at("7"), title: "Renamed", labels: ["a", "b"], assignees: ["alan"] });
await step("update", { ...at("7"), body: "" , assignees: [] });
await step("setState", { ...at("7"), state: "Closed" });
await step("setState", { ...at("7"), state: "Open" });
await step("setState", { ...at("7"), state: "Reopened" });
await step("react", { ...at("7"), content: "hooray", reacted: true });
await step("react", { ...at("7"), content: "thumbs-up", reacted: false });
await step("react", { ...at("7"), content: "eyes", reacted: false });
await step("react", { ...at("7"), subjectId: "101", content: "heart", reacted: true });
await step("react", { ...at("7"), subjectId: "101", content: "laugh", reacted: false });
await step("react", { ...at("7"), subjectId: "gid://101", content: "laugh", reacted: true });

// Without `glab`.
rmSync(tool);
process.env.PATH = join(scratch, "bin");
await step("list", { state: "open" }, { missing: true });
await step("detail", { ...at("2", "p2"), refresh: true }, { missing: true });

await runtime.dispose();
rmSync(scratch, { recursive: true, force: true });
writeExpected("gitlab", { token: "env-token-invented", projects: projects.map(({ id, repositoryIdentity }) => ({ id, repositoryIdentity })), steps });
