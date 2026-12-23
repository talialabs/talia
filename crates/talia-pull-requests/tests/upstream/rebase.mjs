// What rebasing a stack leaves on the remote (`cascadeRebaseStack`), run with
// real git on repositories built from rebase-cases.json. The dates are fixed,
// so the commits have the same names here and in the Rust test.

import { execFileSync } from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { file, here, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const Redacted = await pkg("effect/Redacted");
const NodeServices = await pkg("@effect/platform-node/NodeServices");

const github = "packages/source-control-github/src/server";
const { cascadeRebaseStack } = await file(`${github}/githubStackRebase.ts`);
const AppAccess = await file(`${github}/GitHubAppAccess.ts`);
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");

const spec = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "rebase-cases.json"), "utf8"));
const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "rebase-record-"));
Object.assign(process.env, {
  HOME: root,
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_COMMITTER_DATE: spec.rebasedDate,
});
const builder = {
  ...process.env,
  GIT_AUTHOR_NAME: "t",
  GIT_AUTHOR_EMAIL: "t@t",
  GIT_AUTHOR_DATE: spec.date,
  GIT_COMMITTER_NAME: "t",
  GIT_COMMITTER_EMAIL: "t@t",
  GIT_COMMITTER_DATE: spec.date,
};
const git = (cwd, ...args) =>
  execFileSync("git", args, { cwd, env: builder, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();

const apply = (work, step) => {
  if (step.squash !== undefined) {
    git(work, "switch", "--quiet", "main");
    git(work, "merge", "--quiet", "--squash", step.squash);
    git(work, "commit", "--quiet", "-m", step.message);
    return;
  }
  if (step.delete !== undefined) {
    git(work, "push", "--quiet", "origin", `:refs/heads/${step.delete}`);
    git(work, "branch", "--quiet", "-D", step.delete);
    return;
  }
  if (step.from !== undefined) git(work, "switch", "--quiet", "-c", step.branch, step.from);
  // The first commit is made on a branch that does not exist yet.
  else if (git(work, "symbolic-ref", "--short", "HEAD") !== step.branch)
    git(work, "switch", "--quiet", step.branch);
  if (step.merge !== undefined) {
    git(work, "merge", "--quiet", "--no-ff", "-m", step.message, step.merge);
    return;
  }
  NodeFS.writeFileSync(NodePath.join(work, step.file), step.text);
  git(work, "add", "-A");
  git(work, "commit", "--quiet", ...(step.amend ? ["--amend"] : []), "-m", step.message);
};
const push = (work) => git(work, "push", "--quiet", "origin", "+refs/heads/*:refs/heads/*");

const access = Layer.mock(AppAccess.GitHubAppAccess)({
  credentialFor: () => Effect.succeed({ token: Redacted.make("token"), fingerprint: "fp" }),
});
const layer = Layer.mergeAll(access, TestHost.layerWithRealGit()).pipe(
  Layer.provideMerge(NodeServices.layer),
);

const recorded = [];
for (const [index, wanted] of spec.cases.entries()) {
  const remote = NodePath.join(root, `${index}.git`);
  const work = NodePath.join(root, `${index}`);
  git(root, "init", "--quiet", "--bare", "-b", "main", remote);
  git(root, "init", "--quiet", "-b", "main", work);
  git(work, "remote", "add", "origin", remote);
  for (const step of wanted.build) apply(work, step);
  push(work);
  const head = (branch) => git(remote, "rev-parse", `refs/heads/${branch}`);
  const first = wanted.merged === undefined ? 1 : 2;
  const layers = wanted.layers.map((branch, at) => ({
    number: first + at,
    headBranch: branch,
    headSha: head(branch),
  }));
  const mergedHeadSha = wanted.merged === undefined ? undefined : head(wanted.merged);
  for (const step of wanted.after ?? []) apply(work, step);
  if (wanted.after !== undefined) push(work);

  if (wanted.refuses !== undefined) {
    const hook = `#!/bin/sh\n[ "$1" != refs/heads/${wanted.refuses} ]\n`;
    NodeFS.writeFileSync(NodePath.join(remote, "hooks/update"), hook, { mode: 0o755 });
  }

  const result = await Effect.runPromise(
    cascadeRebaseStack({
      host: "github.com",
      repository: "Acme/App",
      base: "main",
      layers,
      remote,
      ...(mergedHeadSha === undefined ? {} : { mergedHeadSha }),
    }).pipe(
      Effect.map((completed) => ({ completed })),
      Effect.catch((error) =>
        Effect.succeed({
          error: error._tag,
          number: error.number,
          completed: error.completed,
          message: error.message,
        }),
      ),
      Effect.provide(layer),
    ),
  );
  const now = (branch) => git(remote, "for-each-ref", "--format=%(objectname)", `refs/heads/${branch}`);
  const heads = Object.fromEntries(["main", ...wanted.layers].map((branch) => [branch, now(branch)]));
  recorded.push({ name: wanted.name, result, heads });
}
NodeFS.rmSync(root, { recursive: true, force: true });
writeExpected("rebase", recorded);
