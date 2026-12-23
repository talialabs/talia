// Writes expected/starts.json: what the redesigned web app's own code says about where a new thread
// works: what picking a ref leads to, the previous worktree, the names of new refs, and the
// `workspaceStrategy` of its launch. Needs `. scripts/upstream-env.sh`, then `node starts.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });
const read = (path) => git("show", `${WEB}:${path}`).toString("utf8");
const functionOf = (source, name) =>
  source.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"))[0].replace(/^(export )?/, "export ");

const dir = mkdtempSync(join(tmpdir(), "starts-"));
try {
  mkdirSync(join(dir, "src"));
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  writeFileSync(join(dir, "src/path.ts"), read("packages/shared/src/path.ts"));
  const logic = read("apps/web/src/components/BranchToolbar.logic.ts");
  const shared = read("packages/shared/src/git.ts");
  const composer = read("apps/web/src/components/ChatView.logic.ts");
  const compact = read("packages/client-runtime/src/state/contextWindow.ts")
    .match(/^export const COMPACT_COMMAND_PATTERN\b.*\n/m)[0];
  writeFileSync(
    join(dir, "src/rules.ts"),
    [
      'import { workspaceRelativeFilePath } from "./path.ts";\n',
      functionOf(read("packages/contracts/src/baseSchemas.ts"), "isAsciiWhitespace"),
      functionOf(read("packages/contracts/src/baseSchemas.ts"), "trimAsciiWhitespace"),
      compact,
      functionOf(read("packages/client-runtime/src/state/threadSort.ts"), "toSortableTimestamp"),
      functionOf(shared, "deriveLocalBranchNameFromRemoteRef"),
      functionOf(shared, "sanitizeNewRefName"),
      ...["resolveBranchSelectionTarget", "resolveDraftEnvModeAfterBranchChange", "resolvePreviousWorktreeSeed",
        "resolveDefaultWorktreeBaseBranch", "orderRefNamesByGroup"].map((name) => functionOf(logic, name)),
      functionOf(composer, "planComposerTurn"),
    ].join(""),
  );
  // The strategy the client sends is an expression of `startTurn`: run that very text.
  const commands = read("packages/client-runtime/src/operations/commands.ts");
  const expression = commands.match(/const workspaceStrategy =\n([\s\S]*?);\n    const launch = /)[1];
  writeFileSync(
    join(dir, "src/strategy.ts"),
    `export const strategy = (bootstrap: any, prepareWorktree: any) => (${expression});\n`,
  );
  const rules = await import(join(dir, "src/rules.ts"));
  const { strategy } = await import(join(dir, "src/strategy.ts"));

  const ref = (name, extra = {}) => ({ name, isDefault: false, current: false, isRemote: false, worktreePath: null, ...extra });
  const targets = [];
  for (const project of ["/code/beacon", "/code/beacon/packages/app"]) {
    for (const root of [undefined, "/code/beacon"]) {
      for (const worktree of [null, "/trees/lamp"]) {
        for (const picked of [
          ref("topic"), ref("main", { isDefault: true }), ref("lamp", { worktreePath: "/trees/lamp" }),
          ref("oil", { worktreePath: "/trees/oil" }), ref("main", { isDefault: true, worktreePath: "/code/beacon" }),
          ref("wick", { worktreePath: "/code/beacon/" }), ref("sea", { worktreePath: "/code" }),
        ]) {
          const found = rules.resolveBranchSelectionTarget({
            activeProjectCwd: project, activeProjectCheckoutRoot: root, activeWorktreePath: worktree, refName: picked,
          });
          targets.push({ project, root: root ?? null, worktree, picked, ...found });
        }
      }
    }
  }
  const modes = [];
  for (const next of [null, "/trees/a"]) {
    for (const current of [null, "/trees/a", "/trees/b"]) {
      for (const effective of ["local", "worktree"]) {
        modes.push({ next, current, effective, mode: rules.resolveDraftEnvModeAfterBranchChange({
          nextWorktreePath: next, currentWorktreePath: current, effectiveEnvMode: effective }) });
      }
    }
  }
  const thread = (path, at, branch = null, archivedAt = null) => ({ worktreePath: path, updatedAt: at, branch, archivedAt });
  const lists = [
    [], [thread(null, "2026-01-02T00:00:00.000Z")],
    [thread("/trees/a", "2026-01-02T00:00:00.000Z", "a"), thread("/trees/b", "2026-01-03T00:00:00.000Z", null)],
    [thread("/trees/a", "2026-01-02T00:00:00.000Z", "a"), thread("/trees/b", "2026-01-02T00:00:00.000Z", "b")],
    [thread("/trees/a", "not a time", "a"), thread("/trees/b", "2026-01-01T00:00:00.000Z", "b")],
  ];
  const previous = lists.flatMap((threads) =>
    [null, "/trees/a", "/trees/b"].map((current) => ({
      threads, current, found: rules.resolvePreviousWorktreeSeed({ threads, currentWorktreePath: current }),
    })),
  );
  const names = ["", "  ", "new lamp", " a  b\tc\n", "a\u00a0b", "x\u000by", "feature/lamp", "-x-", "é é"].map((typed) => ({
    typed, name: rules.sanitizeNewRefName(typed),
  }));
  const locals = [
    ["origin/main"], ["origin/main", "origin"], ["up/stream/topic", "up/stream"], ["up/stream/topic"],
    ["main"], ["/x"], ["x/"], ["origin/a/b", "other"], ["origin/", "origin"],
  ].map(([name, remote]) => ({ name, remote: remote ?? null, local: rules.deriveLocalBranchNameFromRemoteRef(name, remote) }));
  const defaults = [
    [], [ref("a")], [ref("a", { current: true }), ref("b", { isDefault: true })], [ref("a"), ref("b", { current: true })],
  ].map((refs) => ({ refs, base: rules.resolveDefaultWorktreeBaseBranch(refs) }));

  // A new thread's launch, from what its draft holds (`useComposerSend`, then `startTurn`).
  const launches = [];
  for (const envMode of ["local", "worktree"]) {
    for (const worktreePath of [null, "/trees/a"]) {
      for (const branch of [null, "topic"]) {
        for (const isGitRepo of [true, false]) {
          for (const startFromOrigin of [false, true]) {
            // `resolveSendEnvMode`: without a repository the thread works in its folder.
            const sendEnvMode = isGitRepo ? envMode : "local";
            const plan = rules.planComposerTurn({
              messageText: "Light the lamp", sendQueuesBehindSetup: false, isServerThread: false, activeMessageCount: 0,
              sendEnvMode, worktreePath, activeThreadBranch: branch, projectIsGitRepo: isGitRepo,
              isScratchProject: false, resumeCompactionTokens: null, keepFullHistory: false, phase: "idle",
              dispatchMode: "auto", freshContext: false,
            });
            if (plan.missingWorktreeBaseBranch) {
              launches.push({ envMode, worktreePath, branch, isGitRepo, startFromOrigin, strategy: null });
              continue;
            }
            const base = plan.baseBranchForWorktree;
            const prepare = base === null ? undefined : {
              ...(base === undefined ? {} : { baseBranch: base }),
              ...(startFromOrigin ? { startFromOrigin: true } : {}),
            };
            launches.push({
              envMode, worktreePath, branch, isGitRepo, startFromOrigin,
              strategy: strategy({ branch, worktreePath }, prepare),
            });
          }
        }
      }
    }
  }
  const order = [ref("origin/a", { isRemote: true }), ref("b"), ref("a"), ref("origin/b", { isRemote: true })];
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(
    new URL("expected/starts.json", import.meta.url),
    `${JSON.stringify({ targets, modes, previous, names, locals, defaults, launches, order, ordered: rules.orderRefNamesByGroup(order) }, null, 1)}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}
