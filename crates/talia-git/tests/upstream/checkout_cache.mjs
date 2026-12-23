// What upstream's own code makes of the same bytes: `vcs/gitIndexStat.ts`
// rewriting indexes that git wrote, and `vcs/worktreeCheckoutCache.ts` naming
// its entries by the fingerprint of a repository's checkout settings. Writes
// expected/checkout_cache.json, which src/checkout_cache/tests/upstream.rs
// replays. Run it through checkout_cache.sh.
import * as NodeChildProcess from "node:child_process";
import * as NodeCryptoModule from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

import * as ServerConfig from "./src/config.ts";
import * as CheckoutCloner from "./src/vcs/CheckoutCloner.ts";
import { parseIndex, restatIndex } from "./src/vcs/gitIndexStat.ts";
import { makeGitVcsDriverCore } from "./src/vcs/GitVcsDriverCore.ts";
import { makeWorktreeCheckoutCache } from "./src/vcs/worktreeCheckoutCache.ts";

const [output] = process.argv.slice(2);
const root = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(process.env.TMPDIR, "record-")));
const home = NodePath.join(root, "home");
NodeFS.mkdirSync(NodePath.join(home, ".config", "git"), { recursive: true });
const env = {
  PATH: process.env.PATH,
  HOME: home,
  XDG_CONFIG_HOME: NodePath.join(home, ".config"),
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_ATTR_NOSYSTEM: "1",
  GIT_AUTHOR_DATE: "1700000000 +0000",
  GIT_COMMITTER_DATE: "1700000000 +0000",
};
const git = (cwd, args, extra = {}) =>
  NodeChildProcess.execFileSync("git", args, {
    cwd,
    encoding: "utf8",
    env: { ...env, ...extra },
  }).trim();

// --- The index -------------------------------------------------------------

const repository = (name) => {
  const repo = NodePath.join(root, name);
  NodeFS.mkdirSync(repo);
  git(repo, ["init", "-q", "-b", "main"]);
  git(repo, ["config", "user.name", "T"]);
  git(repo, ["config", "user.email", "t@t"]);
  return repo;
};

const files = (repo) => {
  NodeFS.mkdirSync(NodePath.join(repo, "nested"), { recursive: true });
  NodeFS.writeFileSync(NodePath.join(repo, "a.txt"), "alpha\n");
  NodeFS.writeFileSync(NodePath.join(repo, "\uFEFFnotes.txt"), "notes\n");
  NodeFS.writeFileSync(NodePath.join(repo, "nested", "b.txt"), "beta\n");
  NodeFS.writeFileSync(NodePath.join(repo, "run.sh"), "#!/bin/sh\n", { mode: 0o755 });
  NodeFS.symlinkSync("a.txt", NodePath.join(repo, "link"));
  git(repo, ["add", "."]);
  git(repo, ["commit", "-qm", "init"]);
};

const appended = (bytes, signature) => {
  const extension = Buffer.alloc(8);
  extension.write(signature, 0, 4, "ascii");
  const body = Buffer.concat([bytes.subarray(0, bytes.length - 20), extension]);
  return Buffer.concat([body, NodeCryptoModule.createHash("sha1").update(body).digest()]);
};

const indexCases = {
  plain: () => {},
  "intent to add": (repo) => {
    NodeFS.writeFileSync(NodePath.join(repo, "later"), "x\n");
    git(repo, ["add", "-N", "later"]);
  },
  "a submodule": (repo) => {
    const commit = git(repo, ["rev-parse", "HEAD"]);
    git(repo, ["update-index", "--add", "--cacheinfo", `160000,${commit},vendor/lib`]);
  },
  "a name longer than the flags hold": (repo) => {
    const blob = git(repo, ["rev-parse", "HEAD:a.txt"]);
    const name = Array.from({ length: 24 }, (_, n) => `${n}`.padEnd(200, "d")).join("/");
    git(repo, ["update-index", "--add", "--cacheinfo", `100644,${blob},${name}`]);
  },
  "skip-worktree": (repo) => git(repo, ["update-index", "--skip-worktree", "a.txt"]),
  "assume-unchanged": (repo) => git(repo, ["update-index", "--assume-unchanged", "a.txt"]),
  "version 4": (repo) => git(repo, ["update-index", "--index-version", "4"]),
  "untracked cache": (repo) => git(repo, ["update-index", "--untracked-cache"]),
  "split index": (repo) => git(repo, ["update-index", "--split-index"]),
  conflict: (repo) => {
    git(repo, ["checkout", "-qb", "other"]);
    NodeFS.writeFileSync(NodePath.join(repo, "a.txt"), "other\n");
    git(repo, ["commit", "-qam", "other"]);
    git(repo, ["checkout", "-q", "main"]);
    NodeFS.writeFileSync(NodePath.join(repo, "a.txt"), "main\n");
    git(repo, ["commit", "-qam", "main"]);
    try {
      git(repo, ["merge", "-q", "other"]);
    } catch {}
  },
};

// What `lstat` would give for each entry: the recorded mtime, size and type, so
// that a verified rewrite succeeds, and new everything else.
const statsFor = (bytes, parsed) => {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  return parsed.entries.map(({ offset }, index) => {
    const mode = view.getUint32(offset + 24);
    const type = mode & 0o170000;
    return {
      ctimeSeconds: 0xf000_0000 + index,
      ctimeNanoseconds: 1000 + index,
      mtimeSeconds: view.getUint32(offset + 8),
      mtimeNanoseconds: view.getUint32(offset + 12),
      dev: 0xfedc_ba98,
      ino: 4_000_000_000 + index,
      uid: 501,
      gid: 20,
      size: view.getUint32(offset + 36),
      kind:
        type === 0o100000
          ? mode & 0o111
            ? "executable"
            : "file"
          : type === 0o120000
            ? "symlink"
            : type === 0o160000
              ? "directory"
              : "other",
    };
  });
};

const variants = (stats) => {
  const changed = (index, change) =>
    stats.map((stat, at) => (at === index ? change(stat) : stat));
  const file = stats.findIndex((stat) => stat.kind === "file");
  const folder = stats.findIndex((stat) => stat.kind === "directory");
  return {
    "as recorded": stats,
    "another size": changed(file, (stat) => ({ ...stat, size: stat.size + 1 })),
    "another mtime": changed(file, (stat) => ({ ...stat, mtimeNanoseconds: 7 })),
    "another type": changed(file, (stat) => ({ ...stat, kind: "symlink" })),
    "a missing file": changed(file, () => null),
    "two paths on one file": changed(file + 1, (stat) => ({
      ...stat,
      dev: stats[file].dev,
      ino: stats[file].ino,
    })),
    ...(folder < 0 ? {} : { "a missing submodule": changed(folder, () => null) }),
  };
};

const recordIndex = (name, bytes) => {
  const parsed = parseIndex(bytes);
  const record = { name, index: bytes.toString("base64"), paths: null, restated: [] };
  if (parsed === null) return record;
  record.paths = parsed.entries.map((entry) => entry.path);
  for (const [variant, stats] of Object.entries(variants(statsFor(bytes, parsed)))) {
    for (const verify of [true, false]) {
      const restated = restatIndex(
        parsed,
        stats.map((stat) => stat ?? undefined),
        { verify },
      );
      record.restated.push({
        variant,
        verify,
        stats,
        bytes: restated === null ? null : Buffer.from(restated).toString("base64"),
      });
    }
  }
  return record;
};

const indexes = Object.entries(indexCases).map(([name, change], at) => {
  const repo = repository(`index-${at}`);
  files(repo);
  change(repo);
  return recordIndex(name, NodeFS.readFileSync(NodePath.join(repo, ".git", "index")));
});
const plain = Buffer.from(indexes[0].index, "base64");
indexes.push(recordIndex("an unknown optional extension", appended(plain, "FOOO")));
indexes.push(recordIndex("an unknown required extension", appended(plain, "test")));
const corrupt = Buffer.from(plain);
corrupt[corrupt.length - 1] ^= 1;
indexes.push(recordIndex("a wrong checksum", corrupt));

// --- The fingerprint -------------------------------------------------------

const CORE = "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n";
const fingerprintCases = [
  { name: "plain", config: CORE },
  {
    name: "filters, line endings and both attribute files",
    config: `${CORE}\tautocrlf = input\n\teol = lf\n[filter "lfs"]\n\tsmudge = cat %f\n\trequired = true\n[lfs]\n\turl = https://example.invalid/lfs\n`,
    info: "*.nothing text\n",
    xdg: "*.other -text\n",
  },
  {
    name: "a named attributes file under home",
    config: `${CORE}\tattributesFile = ~/mine\n`,
    mine: "*.mine eol=lf\n",
    xdg: "not read\n",
  },
  { name: "a setting without a value", config: `${CORE}\tsymlinks\n` },
  {
    name: "attributes that are not UTF-8",
    config: CORE,
    info: Buffer.from([0x23, 0x20, 0xff, 0xfe, 0x20, 0xc3, 0x0a]),
  },
  { name: "sparse, said as No", config: `${CORE}\tsparseCheckout = No\n` },
  { name: "sparse", config: `${CORE}\tsparseCheckout = true\n` },
  { name: "a relative attributes file", config: `${CORE}\tattributesFile = attributes\n` },
];

const fingerprints = await Effect.gen(function* () {
  const driver = yield* makeGitVcsDriverCore();
  const { worktreeCheckoutCacheDir } = yield* ServerConfig.ServerConfig;
  const cache = yield* makeWorktreeCheckoutCache({
    cacheDir: worktreeCheckoutCacheDir,
    execute: driver.execute,
  });
  const results = [];
  for (const [at, entry] of fingerprintCases.entries()) {
    const repo = repository(`fingerprint-${at}`);
    NodeFS.writeFileSync(NodePath.join(repo, "a.txt"), "alpha\n");
    git(repo, ["add", "."]);
    git(repo, ["commit", "-qm", "init"]);
    NodeFS.writeFileSync(NodePath.join(repo, ".git", "config"), entry.config);
    const info = NodePath.join(repo, ".git", "info", "attributes");
    const xdg = NodePath.join(home, ".config", "git", "attributes");
    const mine = NodePath.join(home, "mine");
    for (const [file, contents] of [
      [info, entry.info],
      [xdg, entry.xdg],
      [mine, entry.mine],
    ]) {
      NodeFS.rmSync(file, { force: true });
      if (contents !== undefined) NodeFS.writeFileSync(file, contents);
    }
    yield* cache.build(repo, 0, "0");
    const names = NodeFS.existsSync(worktreeCheckoutCacheDir)
      ? NodeFS.readdirSync(worktreeCheckoutCacheDir).flatMap((bucket) =>
          NodeFS.readdirSync(NodePath.join(worktreeCheckoutCacheDir, bucket)),
        )
      : [];
    const encoded = (contents) =>
      contents === undefined ? null : Buffer.from(contents).toString("base64");
    results.push({
      name: entry.name,
      config: entry.config,
      info: encoded(entry.info),
      xdg: encoded(entry.xdg),
      mine: encoded(entry.mine),
      fingerprint: names.length === 0 ? null : names[0].split("-")[1],
    });
    NodeFS.rmSync(worktreeCheckoutCacheDir, { recursive: true, force: true });
  }
  return results;
}).pipe(
  Effect.scoped,
  Effect.provideService(CheckoutCloner.CheckoutCloner, (source, destination) =>
    Effect.sync(() => void NodeChildProcess.execFileSync("cp", ["-a", source, destination])),
  ),
  Effect.provideService(HostProcess.Environment, env),
  Effect.provideService(HostProcess.HomeDirectory, home),
  Effect.provide(
    ServerConfig.layerTest(process.cwd(), { prefix: "record-checkout-cache-" }).pipe(
      Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
    ),
  ),
  Effect.runPromise,
);

NodeFS.writeFileSync(output, `${JSON.stringify({ indexes, fingerprints }, null, 1)}\n`);
NodeFS.rmSync(root, { recursive: true, force: true });
