// What upstream's `PullRequestReviewGuideService` does with a real checkout of
// an invented repository: what it answers, how a run ends, what a model is
// asked and what is stored. The host of the pull request and the model are
// scripted; git is real, with fixed dates so that a test makes the same
// commits.

import { execFileSync } from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { file, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const Option = await pkg("effect/Option");
const Deferred = await pkg("effect/Deferred");
const ManagedRuntime = await pkg("effect/ManagedRuntime");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const NodeCrypto = await pkg("@effect/platform-node/NodeCrypto");

const server = "apps/server/src";
const Service = await file(`${server}/pullRequest/PullRequestReviewGuideService.ts`);
const Guides = await file(`${server}/persistence/PullRequestReviewGuides.ts`);
const Sqlite = await file(`${server}/persistence/Sqlite.ts`);
const PullRequests = await file(`${server}/pullRequest/PullRequestService.ts`);
const Projects = await file(`${server}/project/ProjectService.ts`);
const ProviderRegistry = await file(`${server}/provider/ProviderRegistry.ts`);
const Settings = await file(`${server}/serverSettings.ts`);
const TextGeneration = await file(`${server}/textGeneration/TextGeneration.ts`);
const Git = await file(`${server}/vcs/GitVcsDriver.ts`);
const VcsProcess = await file(`${server}/vcs/VcsProcess.ts`);
const Config = await file(`${server}/config.ts`);
const { buildReviewGuidePrompt } = await file("packages/provider-core/src/server/textGenerationPrompts.ts");
const { TextGenerationError } = await file("packages/contracts/src/git.ts");

const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-guide-"));
const when = "2026-01-02T03:04:05Z";
const environment = {
  ...process.env,
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_AUTHOR_NAME: "Test",
  GIT_AUTHOR_EMAIL: "test@example.com",
  GIT_AUTHOR_DATE: when,
  GIT_COMMITTER_NAME: "Test",
  GIT_COMMITTER_EMAIL: "test@example.com",
  GIT_COMMITTER_DATE: when,
};
const git = (cwd, ...args) => execFileSync("git", args, { cwd, env: environment, encoding: "utf8" }).trim();

const feature = `${Array.from({ length: 10 }, (_, index) => `line ${index + 1}`).join("\n")}\n`;

// The remote: `main` moved on after `stack-base`, on which `feature` and
// `upper` sit.
const remote = NodePath.join(root, "remote");
NodeFS.mkdirSync(remote);
git(remote, "init", "--quiet", "--initial-branch=main");
const commit = (path, message, contents = message) => {
  NodeFS.writeFileSync(NodePath.join(remote, path), contents);
  git(remote, "add", path);
  git(remote, "commit", "--quiet", "-m", message);
  return git(remote, "rev-parse", "HEAD");
};
commit("base.txt", "base");
git(remote, "checkout", "--quiet", "-b", "stack-base");
const lower = commit("lower.txt", "lower layer");
git(remote, "checkout", "--quiet", "-b", "feature");
const head = commit("feature.txt", "the change", feature);
git(remote, "checkout", "--quiet", "-b", "upper");
const upper = commit("upper.txt", "upper layer");
git(remote, "checkout", "--quiet", "main");
commit("unrelated.txt", "main moved on");

const identity = (url) => ({
  canonicalKey: "github.com/acme/app",
  locator: { source: "git-remote", remoteName: "origin", remoteUrl: url },
  provider: "github",
  displayName: "acme/app",
  owner: "acme",
  name: "app",
});

const detail = {
  projectId: "project-1",
  provider: "github",
  repository: "acme/app",
  number: 7,
  title: "Add the feature",
  url: "https://github.com/acme/app/pull/7",
  body: "Adds the feature.",
  baseBranch: "stack-base",
  headBranch: "feature",
  headSha: head,
  state: "open",
};
const comment = (login, body) => ({ author: login === null ? null : { login }, body });
const activity = {
  reviewThreads: [
    { path: "feature.txt", isResolved: true, isOutdated: false, comments: [comment("ada", "Keep it.")] },
  ],
  overviewThreads: [{ path: null, isResolved: false, isOutdated: true, comments: [comment("bo", "Old.")] }],
};
const layer = (number, title, headSha, headBranch) => ({ number, title, headSha, headBranch, state: "open" });
const stack = {
  id: "stack",
  number: 1,
  layers: [
    layer(6, "Lower", lower, "stack-base"),
    layer(7, "Add the feature", head, "feature"),
    layer(8, "Upper", upper.slice(0, 12), "upper"),
    layer(9, "Unpushed", "f".repeat(40), "gone"),
  ],
};

const answer = {
  stops: [
    {
      title: " The feature ",
      summary: "The change.",
      attention: { kind: "contract", note: "a new file" },
      excerpts: [{ path: "feature.txt", side: "new", start: 2, end: 4, caption: "" }],
      files: [],
      notes: [{ path: "feature.txt", line: 3, title: "Here", body: "why" }],
      questions: ["Why ten?"],
    },
  ],
};

const reference = { projectId: "project-1", host: "github.com", repository: "acme/app", number: 7 };

const settle = () => new Promise((done) => setTimeout(done, 100));

/**
 * One case: a fresh clone, a fresh service. `set` may change the settings, the
 * pull request, the identity, the clone, or what the model does.
 */
const run = async (name, set = {}) => {
  const workspace = NodePath.join(root, name);
  git(root, "clone", "--quiet", remote, workspace);
  set.clone?.(workspace);
  const asked = [];
  const held = { ...detail, ...set.detail };
  const textGeneration = Layer.succeed(TextGeneration.TextGeneration, {
    generateReviewGuide: (input) =>
      Effect.suspend(() => {
        const { cwd, projectCwd, modelSelection, projectId, ...given } = input;
        asked.push({ prompt: buildReviewGuidePrompt(input).prompt, modelSelection });
        if (set.refuses !== undefined) {
          return Effect.fail(new TextGenerationError({ operation: "generateReviewGuide", detail: set.refuses }));
        }
        return Effect.succeed(answer);
      }),
  });
  const gitLayer = Git.layer.pipe(
    Layer.provide(Config.layerTest(root, { prefix: "talia-guide-git-" })),
    Layer.provideMerge(VcsProcess.layer),
  );
  const layers = Service.layer.pipe(
    Layer.provide(Guides.layer),
    Layer.provide(
      Layer.mock(PullRequests.PullRequestService)({
        detail: () => Effect.succeed(held),
        activity: () => Effect.succeed(activity),
        stack: () => Effect.succeed(set.stack === undefined ? stack : set.stack),
        invalidate: () => Effect.void,
      }),
    ),
    Layer.provide(
      Layer.mock(Projects.ProjectService)({
        getShell: () =>
          Effect.succeed(
            set.project === null
              ? Option.none()
              : Option.some({
                  id: "project-1",
                  title: "App",
                  workspaceRoot: workspace,
                  scripts: [],
                  repositoryIdentity: { ...identity(remote), ...set.identity },
                }),
          ),
      }),
    ),
    Layer.provide(ProviderRegistry.layerEmpty),
    Layer.provide(textGeneration),
    Layer.provide(Settings.layerTest({ reviewGuidesEnabled: true, ...set.settings })),
    Layer.provide(Config.layerTest(root, { prefix: "talia-guide-config-" })),
    Layer.provide(gitLayer),
    Layer.provide(Sqlite.layerMemory),
    Layer.provide(NodeCrypto.layer),
    Layer.provide(NodeServices.layer),
  );
  const runtime = ManagedRuntime.make(layers);
  const input = { ...reference, ...set.reference };
  const call = (method) =>
    runtime.runPromise(
      Effect.gen(function* () {
        const service = yield* Service.PullRequestReviewGuideService;
        return yield* service[method](input).pipe(
          Effect.match({
            onSuccess: (ok) => ({ ok }),
            onFailure: (error) => ({ error: JSON.parse(JSON.stringify(error)) }),
          }),
        );
      }),
    );
  const generated = await call("generate");
  // A run goes on behind the call that began it.
  let read = await call("get");
  for (let tries = 0; tries < 600 && read.ok?.run?._tag === "Running"; tries += 1) {
    await settle();
    read = await call("get");
  }
  await runtime.dispose();
  return { name, set: written(set), generated: timeless(generated), read: timeless(read), asked };
};

/**
 * A case as a test reads it back: what it does to the clone is named by the
 * case, and a `null` in `detail` is a field the host does not report.
 */
const written = ({ clone, ...rest }) =>
  JSON.parse(JSON.stringify(rest, (_key, value) => (value === undefined ? null : value)));

const timeless = (answered) =>
  JSON.parse(
    JSON.stringify(answered, (key, value) =>
      ["startedAt", "failedAt", "generatedAt"].includes(key) ? "<time>" : value,
    ),
  );

const overridden = { "project-1": { reviewGuideInstructions: "Only the contract." } };

const cases = [];
cases.push(await run("written", { settings: { reviewGuideInstructions: "Be brief." } }));
cases.push(await run("overridden", { settings: { reviewGuideInstructions: "Be brief.", projectSettingsOverrides: overridden }, stack: null }));
cases.push(await run("off", { settings: { reviewGuidesEnabled: false } }));
cases.push(await run("no-project", { project: null }));
cases.push(await run("elsewhere", { reference: { repository: "other/app" } }));
cases.push(await run("no-head", { detail: { headSha: undefined } }));
cases.push(await run("not-a-hash", { detail: { headSha: `--upload-pack=touch ${root}/injected` } }));
cases.push(await run("unknown-head", { detail: { headSha: "e".repeat(40), headBranch: "gone" }, stack: null }));
cases.push(await run("a-branch-as-head", { detail: { headSha: "deadbee" }, stack: null, clone: (at) => git(at, "branch", "deadbee", "origin/feature") }));
cases.push(await run("bad-base", { detail: { baseBranch: "a..b" } }));
cases.push(await run("no-remote", { clone: (at) => git(at, "remote", "remove", "origin") }));
cases.push(await run("relative-worktrees", { settings: { worktreesDirectory: "trees" } }));
cases.push(await run("model-refuses", { refuses: "The model is busy." }));

if (NodeFS.existsSync(NodePath.join(root, "injected"))) throw new Error("a head was run as an option");
const out = JSON.parse(JSON.stringify({ head, detail, activity, stack, answer, reference, cases }).replaceAll(root, "<root>"));
writeExpected("guide_service", out);
NodeFS.rmSync(root, { recursive: true, force: true });
