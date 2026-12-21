// Runs upstream's own Git driver over the scripted repositories of cases.json
// and writes what it answers to expected/<case>.json, where tests/it compares
// talia-git with it. Started by record.sh, which gives it a clean environment.
//
// Nothing is written inside the upstream checkout: its modules are imported by
// absolute path, and packages resolve from apps/server's node_modules.

import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const server = NodePath.join(process.env.TALIA_UPSTREAM, "apps/server");
const importFile = (relative) => import(pathToFileURL(NodePath.join(server, relative)).href);
const requireFromServer = createRequire(NodePath.join(server, "package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const Effect = await importPackage("effect/Effect");
const Layer = await importPackage("effect/Layer");
const ManagedRuntime = await importPackage("effect/ManagedRuntime");
const NodeServices = await importPackage("@effect/platform-node/NodeServices");
const NodeCrypto = await importPackage("@effect/platform-node/NodeCrypto");
const GitVcsDriver = await importFile("src/vcs/GitVcsDriver.ts");
const VcsDriver = await importFile("src/vcs/VcsDriver.ts");
const VcsProcess = await importFile("src/vcs/VcsProcess.ts");
const Diffs = await importFile("src/checkpointing/Diffs.ts");
const binary = await importFile("src/vcs/binaryFormatDiff.ts");
const CheckpointService = await importFile("src/orchestration-v2/CheckpointService.ts");

/** The environment of both sides: nothing of the user's, fixed dates. */
const environment = (root) => ({
  PATH: process.env.PATH,
  HOME: NodePath.join(root, "home"),
  XDG_CONFIG_HOME: NodePath.join(root, "home/.config"),
  GIT_CONFIG_NOSYSTEM: "1",
  GIT_AUTHOR_DATE: "1700000000 +0000",
  GIT_COMMITTER_DATE: "1700000000 +0000",
});

const only = process.argv[2] ?? "";
const cases = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "cases.json"), "utf8"));
const snapshot = NodeFS.readFileSync(NodePath.join(here, "snapshot.sh"), "utf8");

const describeError = (error) => ({
  tag: error?._tag ?? null,
  message: typeof error?.message === "string" ? error.message : String(error),
});

async function record(test) {
  const root = NodeFS.realpathSync(
    NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-git-record-")),
  );
  // VcsProcess reads the process environment.
  for (const key of Object.keys(process.env)) {
    if (key !== "TALIA_UPSTREAM" && key !== "PATH") delete process.env[key];
  }
  Object.assign(process.env, environment(root));
  NodeFS.mkdirSync(NodePath.join(root, "home"), { recursive: true });
  NodeFS.writeFileSync(NodePath.join(root, "home/.gitconfig"), cases.gitconfig.join("\n") + "\n");
  const repo = NodePath.join(root, "repo");
  NodeFS.mkdirSync(repo);

  const sh = (script, cwd) => {
    const result = NodeChildProcess.spawnSync("sh", ["-c", script], {
      cwd,
      env: environment(root),
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    });
    return result.stdout;
  };
  const shell = (lines, cwd) => sh(["set -e", ...lines].join("\n"), cwd);
  if (test.setup) shell([...(cases.prelude ?? []), ...test.setup], repo);

  // A fresh driver per case: it remembers prepared and kept indexes.
  const runtime = ManagedRuntime.make(
    GitVcsDriver.layerVcs.pipe(
      Layer.provideMerge(VcsProcess.layer),
      Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
    ),
  );
  const driver = await runtime.runPromise(
    Effect.gen(function* () {
      return yield* VcsDriver.VcsDriver;
    }),
  );
  const ops = driver.checkpoints;
  const run = (effect, show = (value) => value) =>
    runtime.runPromise(
      effect.pipe(
        Effect.match({
          onFailure: (error) => ({ error: describeError(error) }),
          onSuccess: (value) => ({ ok: show(value) ?? null }),
        }),
      ),
    );

  const answers = [];
  for (const step of test.steps) {
    const cwd = NodePath.join(root, step.cwd ?? test.cwd ?? "repo");
    if (step.sh) {
      shell(step.sh, cwd);
      continue;
    }
    const input = {};
    for (const [key, value] of Object.entries(step.input ?? {})) {
      input[key] = value === "$HEAD" ? sh("git rev-parse HEAD", cwd).trim() : value;
    }
    let answer;
    switch (step.op) {
      case "snapshot":
        answer = { ok: sh(snapshot, cwd) };
        break;
      case "detectRepository":
        answer = await run(driver.detectRepository(cwd), (found) =>
          found === null
            ? null
            : { rootPath: found.rootPath, metadataPath: found.metadataPath },
        );
        break;
      case "initRepository":
        answer = await run(driver.initRepository({ cwd, kind: "git" }), () => null);
        break;
      case "listWorkspaceFiles":
        answer = await run(driver.listWorkspaceFiles(cwd), ({ paths, truncated }) => ({
          paths,
          truncated,
        }));
        break;
      case "listRemotes":
        answer = await run(driver.listRemotes(cwd), ({ remotes }) =>
          remotes.map((remote) => ({
            name: remote.name,
            url: remote.url,
            pushUrl: remote.pushUrl._tag === "Some" ? remote.pushUrl.value : null,
            isPrimary: remote.isPrimary,
          })),
        );
        break;
      case "filterIgnoredPaths":
        answer = await run(driver.filterIgnoredPaths(cwd, input.paths));
        break;
      case "captureCheckpoint":
      case "restoreCheckpoint":
      case "diffCheckpoints":
      case "captureHeadCheckpoint":
      case "hasCheckpointRef":
      case "deleteCheckpointRefs":
        answer = await run(ops[step.op]({ cwd, ...input }));
        break;
      case "copyCheckpointRef":
        answer = await run(ops.copyCheckpointRef({ cwd, ...input }));
        break;
      case "resolveCleanHead":
        answer = await run(ops.resolveCleanHead(cwd));
        break;
      case "listAuthoredPaths":
        answer = await run(ops.listAuthoredPaths({ cwd, ...input }), (paths) =>
          paths === null ? null : [...paths].sort(),
        );
        break;
      case "turnFiles": {
        // As CheckpointService summarizes a turn.
        answer = await run(
          Effect.all([
            ops.diffCheckpoints({
              cwd,
              ...input,
              ignoreWhitespace: false,
              format: "numstat",
            }),
            ops.listAuthoredPaths({ cwd, ...input }),
          ]),
          ([numstat, authored]) =>
            Diffs.parseTurnDiffFilesFromNumstat(numstat).filter(
              (file) => !Diffs.isGitImport(file, authored),
            ),
        );
        break;
      }
      case "patch":
        answer = await run(
          ops.diffCheckpoints({ cwd, ...input, ignoreWhitespace: false }),
          binary.collapseBinaryFormatPatches,
        );
        break;
      case "checkpointRef":
        answer = await run(CheckpointService.checkpointRefForScopeOrdinal(input));
        break;
      default:
        throw new Error(`unknown op ${step.op}`);
    }
    answers.push({ op: step.op, ...answer });
  }
  await runtime.dispose();
  const text = JSON.stringify(answers, null, 1).replaceAll(root, "$ROOT") + "\n";
  NodeFS.writeFileSync(NodePath.join(here, "expected", `${test.name}.json`), text);
  NodeFS.rmSync(root, { recursive: true, force: true });
  console.log(`recorded ${test.name}`);
}

for (const test of cases.cases) {
  if (test.name.includes(only)) await record(test);
}
process.exit(0);
