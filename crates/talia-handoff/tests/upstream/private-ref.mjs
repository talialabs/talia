// talia names a move's private repository by a ref of the bundle
// (`refs/t3code/handoff/<id>/private/<owner>/<name>.private`). This applies
// such a bundle with upstream's own receiver, which must pass over the ref.
//
//   . scripts/upstream-env.sh && node crates/talia-handoff/tests/upstream/private-ref.mjs
//
// Made-up repositories in a temporary folder, which is removed. No network.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
assert.ok(upstream, "source scripts/upstream-env.sh first");

const root = mkdtempSync(join(tmpdir(), "talia-private-ref-"));
Object.assign(process.env, {
  HOME: root,
  XDG_CONFIG_HOME: join(root, ".config"),
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_ALLOW_PROTOCOL: "file",
  GIT_AUTHOR_NAME: "Test",
  GIT_AUTHOR_EMAIL: "test@example.com",
  GIT_COMMITTER_NAME: "Test",
  GIT_COMMITTER_EMAIL: "test@example.com",
});

const git = (cwd, ...args) => execFileSync("git", args, { cwd, encoding: "utf8" }).trim();

const require = createRequire(join(upstream, "apps/server/package.json"));
const load = (name) => import(pathToFileURL(require.resolve(name)).href);
const source = (path) => import(pathToFileURL(join(upstream, "apps/server/src", path)).href);

try {
  const Effect = await load("effect/Effect");
  const Layer = await load("effect/Layer");
  const NodeServices = await load("@effect/platform-node/NodeServices");
  const NodeCrypto = await load("@effect/platform-node/NodeCrypto");
  const VcsProcess = await source("vcs/VcsProcess.ts");
  const HandoffGit = await source("peer/handoff/HandoffGit.ts");

  const [origin, laptop, box] = ["origin.git", "laptop", "box"].map((name) => join(root, name));
  git(root, "init", "--quiet", "--bare", "--initial-branch=main", origin);
  git(root, "clone", "--quiet", origin, laptop);
  writeFileSync(join(laptop, "app.txt"), "one\n");
  git(laptop, "add", "-A");
  git(laptop, "commit", "--quiet", "-m", "start");
  git(laptop, "push", "--quiet", "origin", "main");
  git(root, "clone", "--quiet", origin, box);
  git(laptop, "switch", "--quiet", "-c", "feature/private");
  git(laptop, "commit", "--quiet", "--allow-empty", "-m", "private");
  writeFileSync(join(laptop, "new.txt"), "not committed\n");

  const layer = HandoffGit.layer.pipe(
    Layer.provideMerge(VcsProcess.layer),
    Layer.provideMerge(Layer.merge(NodeServices.layer, NodeCrypto.layer)),
  );
  const handoffId = "0123456789abcdef";
  const run = (effect) => Effect.runPromise(effect.pipe(Effect.provide(layer)));
  const use = (body) => run(Effect.flatMap(HandoffGit.HandoffGit, body));
  const packed = await use((handoff) => handoff.pack({ cwd: laptop, handoffId, outDir: root }));

  // The same bundle with the ref talia adds, on the snapshot.
  const prefix = `refs/t3code/handoff/${handoffId}`;
  git(laptop, "fetch", "--quiet", packed.bundlePath, `${prefix}/*:${prefix}/*`);
  const marker = `${prefix}/private/acme/app.private`;
  git(laptop, "update-ref", marker, packed.snapshot);
  const refs = git(laptop, "for-each-ref", "--format=%(refname)", prefix).split("\n");
  const marked = join(root, "marked.bundle");
  git(laptop, "bundle", "create", marked, ...refs, "--not", "--remotes=origin");
  assert.ok(git(laptop, "bundle", "list-heads", marked).includes(marker));

  const worktreePath = join(root, "moved");
  const applied = await use((handoff) =>
    handoff.apply({
      repoRoot: box,
      worktreePath,
      handoffId,
      bundlePath: marked,
      branch: packed.branch,
      tip: packed.tip,
      snapshot: packed.snapshot,
    }),
  );
  assert.equal(applied.branch, "feature/private");
  assert.equal(readFileSync(join(worktreePath, "new.txt"), "utf8"), "not committed\n");
  assert.equal(git(box, "for-each-ref", "refs/t3code"), "");
  console.log("upstream applied the bundle with the extra ref and left no trace of it");
} finally {
  rmSync(root, { recursive: true, force: true });
}
