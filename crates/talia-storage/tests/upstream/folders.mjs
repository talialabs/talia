// What upstream's storage cleanup says of worktrees and of the folders of
// threads without a project, and what it leaves (`cleanWorktrees` in
// storageCleanup.ts): real folders and repositories, threads made up here.
// Started by record.sh as snapshots.mjs is. tests/it/folders.rs builds the same
// and compares.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { DEFAULT_SERVER_SETTINGS } from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import * as SqlClient from "effect/sql/SqlClient";

import * as HostProcess from "@t3tools/shared/HostProcess";

import * as ServerConfig from "./src/config.ts";
import * as GitManager from "./src/git/GitManager.ts";
import * as GitWorkflowService from "./src/git/GitWorkflowService.ts";
import * as Orchestrator from "./src/orchestration-v2/Orchestrator.ts";
import * as PendingSettleScripts from "./src/orchestration-v2/PendingSettleScripts.ts";
import * as ProjectionStore from "./src/orchestration-v2/ProjectionStore.ts";
import * as ProjectStore from "./src/orchestration-v2/ProjectStore.ts";
import * as ProviderSessionManager from "./src/orchestration-v2/ProviderSessionManager.ts";
import * as ThreadCommandExecutor from "./src/orchestration-v2/ThreadCommandExecutor.ts";
import * as ThreadManagement from "./src/orchestration-v2/ThreadManagementService.ts";
import * as Sqlite from "./src/persistence/Sqlite.ts";
import * as ManagedPolicy from "./src/policy/ManagedPolicy.ts";
import { ServerActivation } from "./src/serverActivation.ts";
import * as Settings from "./src/serverSettings.ts";
import * as StorageCleanup from "./src/storageCleanup.ts";
import * as TerminalManager from "./src/terminal/Manager.ts";
import * as GitVcsDriver from "./src/vcs/GitVcsDriver.ts";
import * as VcsProcess from "./src/vcs/VcsProcess.ts";
import * as LayoutCommandApprovals from "./src/workspace/LayoutCommandApprovals.ts";
import * as TaskFolderStore from "./src/workspace/TaskFolderStore.ts";
import * as TaskFolders from "./src/workspace/TaskFolders.ts";

const out = process.argv[2];
const DAY = 86_400_000;

// `$ROOT`, `$BASE` and `$HOME` stand for the folder of the projects, of the
// server and of the user, in paths as in commands.
const worktree = (id, path, further = {}) => ({
  id, path, days: 9, branch: id,
  setup: `git -C repo worktree add -q -b ${id} ${path}`,
  ...further,
});
const scratch = (id, setup = "", further = {}) => ({
  id, path: `$BASE/scratch/${id}`, days: 9, branch: null,
  setup: `mkdir -p $BASE/scratch/${id}; cd $BASE/scratch/${id}; ${setup || ":"}`,
  ...further,
});
/** The same twice: the thread is there, and it is deleted. */
const both = (make, id, own = "", further = {}) => [
  make(id, own, further),
  make(`gone-${id}`, make === worktree ? own.replace(/[^/]+$/, (name) => `gone-${name}`) : own, { ...further, deleted: true }),
];
const FOLDERS = [
  ...both(scratch, "empty", ""),
  ...both(scratch, "modules", "mkdir -p node_modules/x; echo x > node_modules/x/index.js; ln -s $ROOT node_modules/linked"),
  ...both(scratch, "file", "echo x > notes.md"),
  ...both(scratch, "hidden", "echo x > .env"),
  ...both(scratch, "folder", "mkdir out"),
  ...both(scratch, "repository", "git init -q ."),
  ...both(scratch, "nested", "git init -q node_modules/x"),
  ...both(scratch, "scheduled", "", { schedule: true }),
  ...both(scratch, "paused", "", { schedule: false }),
  ...both(scratch, "named", "", { branch: "main" }),
  scratch("young", "", { days: 1 }),
  scratch("archived", "", { archived: true }),
  scratch("settled", "", { days: 90, settled: 50 }),
  { ...scratch("away"), setup: "mkdir -p elsewhere $BASE/scratch; ln -s $ROOT/elsewhere $BASE/scratch/away" },
  { ...scratch("deeper"), path: "$BASE/scratch/deeper/inner", setup: "mkdir -p $BASE/scratch/deeper/inner" },
];
// The names end as those that the server gives.
const CUSTOM = [
  ...both(worktree, "usual", "$BASE/worktrees/repo/usual-0123456789abcdef"),
  ...both(worktree, "now", "$HOME/now/repo/now-0123456789abcdef"),
  ...both(worktree, "before", "$HOME/before/repo/before-0123456789abcdef"),
  worktree("dirty", "$HOME/now/repo/dirty-0123456789abcdef", {
    setup: "git -C repo worktree add -q -b dirty $HOME/now/repo/dirty-0123456789abcdef; echo new > $HOME/now/repo/dirty-0123456789abcdef/new",
  }),
  ...both(worktree, "elsewhere", "$HOME/elsewhere/repo/elsewhere-0123456789abcdef"),
  worktree("flat", "$HOME/now/flat-0123456789abcdef"),
  worktree("deep", "$HOME/now/repo/some/deep-0123456789abcdef"),
  // It is in the folder, and no worktree of the thread's.
  { ...worktree("plain", "$HOME/now/repo/plain-0123456789abcdef"), setup: "mkdir -p $HOME/now/repo/plain-0123456789abcdef" },
  worktree("no-branch", "$HOME/now/repo/no-branch-0123456789abcdef", { branch: null }),
  worktree("gone-no-branch", "$HOME/now/repo/gone-no-branch-0123456789abcdef", { branch: null, deleted: true }),
  // One that somebody made by hand, with a file that git ignores.
  worktree("by-hand", "$HOME/now/repo/by-hand", {
    setup: "git -C repo worktree add -q -b by-hand $HOME/now/repo/by-hand; echo .env > $HOME/now/repo/by-hand/.gitignore; "
      + "git -C $HOME/now/repo/by-hand add .; git -C $HOME/now/repo/by-hand commit -qm ignore; echo x > $HOME/now/repo/by-hand/.env",
  }),
];

/** On a branch with `commits` of its own: `a` writes the file a. `land` runs in another clone. */
const branch = (id, { commits = [], land, more, from = "main", ...further } = {}) => ({
  id, path: `$BASE/worktrees/repo/${id}`, days: 9, branch: id, settled: 2, ...further,
  setup: [
    `git -C repo worktree add -q -b ${id} $BASE/worktrees/repo/${id} ${from}`,
    `cd $BASE/worktrees/repo/${id}`,
    ...commits.map((name) => `echo ${id} > ${id}-${name}; git add .; git commit -q -m ${name}`),
    ...(land ? [`cd $ROOT/other; git fetch -q local; git checkout -q main; ${land}; git push -q origin main`] : []),
    ...(more ? [`cd $BASE/worktrees/repo/${id}`, more] : []),
  ].join("\n"),
});
const merged = (further = {}) => ({ state: "merged", baseRef: "main", ...further });
const ORIGIN = `
  git init -q --bare origin.git; git -C repo remote add origin $ROOT/origin.git
  git -C repo push -q -u origin main; git -C repo remote set-head origin main
  git clone -q origin.git other; git -C other remote add local $ROOT/repo`;
const child = (parent, further = {}) => ({ parent, settled: undefined, ...further });
const COMMITS = [
  branch("nothing"),
  branch("nothing-yet", { settled: undefined }),
  branch("own", { commits: ["one"] }),
  branch("landed-by-merge", { commits: ["one"], land: "git merge -q --no-ff -m merge local/landed-by-merge" }),
  branch("rebased", { commits: ["one", "two"], land: "git cherry-pick -x local/main..local/rebased > /dev/null" }),
  branch("rebased-in-part", { commits: ["one", "two"], land: "git cherry-pick -x local/rebased-in-part > /dev/null" }),
  branch("rebased-and-changed", {
    commits: ["one"], land: "git cherry-pick -x local/rebased-and-changed > /dev/null", more: "echo new > new",
  }),
  branch("with-a-merge", {
    commits: ["one"], land: "git cherry-pick -x local/with-a-merge > /dev/null",
    more: "git merge -q --no-ff -m merge own",
  }),
  branch("empty-commit", { more: "git commit -q --allow-empty -m nothing" }),
  branch("squashed", {
    commits: ["one", "two"], land: "git merge -q --squash local/squashed > /dev/null; git commit -q -m squash",
  }),
  branch("squashed-pr", {
    commits: ["one", "two"], land: "git merge -q --squash local/squashed-pr > /dev/null; git commit -q -m squash",
    pr: merged(),
  }),
  branch("pr-open", { commits: ["one"], pr: merged({ state: "open" }) }),
  branch("pr-closed", { commits: ["one"], pr: merged({ state: "closed" }) }),
  branch("pr-other-base", { commits: ["one"], pr: merged({ baseRef: "release" }) }),
  branch("pr-earlier", { commits: ["one", "two"], pr: merged({ head: "pr-earlier~1" }) }),
  branch("pr-earlier-landed", {
    commits: ["one", "two"], land: "git cherry-pick -x local/main..local/pr-earlier-landed > /dev/null",
    pr: merged({ head: "pr-earlier-landed~1" }), settled: undefined,
  }),
  // Its subagents' commits are in its pull request.
  branch("parent", { commits: ["one"], pr: merged(), more: "git branch first; echo x > x; git add .; git commit -q -m x" }),
  branch("child-in-pr", child("parent", { from: "first" })),
  branch("child-beside-pr", child("parent", { from: "first", commits: ["one"] })),
  branch("child-on-default", child("parent")),
  branch("child-with-own", child("parent", { commits: ["one"] })),
  branch("child-of-child", child("child-in-pr", { from: "first" })),
  branch("fork-in-pr", { parent: "parent", relation: "fork", from: "first", settled: 2 }),
  branch("busy-parent", { settled: undefined, pr: merged() }),
  branch("child-of-busy", child("busy-parent")),
  branch("wrong-base-parent", { commits: ["one"], pr: merged({ baseRef: "release" }) }),
  branch("child-of-wrong-base", child("wrong-base-parent", { from: "wrong-base-parent" })),
];
const COMMIT_RULES = { worktreeAfterDays: null, worktreeOnDelete: false };
const FEW = COMMITS.filter((it) => ["nothing", "own", "squashed-pr", "child-on-default", "parent", "child-in-pr"].includes(it.id))
  .map((it) => ({ ...it, setup: it.setup.replace(/\ncd \$ROOT\/other.*/g, "") }));

/** A worktree with the submodule `sub`, or one named so, and what was done there then. */
const submodule = (id, more = "", further = {}) => branch(id, {
  settled: undefined, ...further,
  more: `git submodule --quiet add $ROOT/${further.from_library ?? "library"} ${further.sub ?? "sub"}; git commit -q -m sub\n${more}`,
});
// Of no other thread: the same commit made twice in one second is one that was pushed.
const COMMIT = "pwd > b; git add .; git commit -q -m own";
const LIBRARIES = `
  git config --global protocol.file.allow always
  for it in library inner; do
    git init -q --bare $it; git clone -q $it $it-source 2>/dev/null
    (cd $it-source; echo ignored > .gitignore; echo l > l; git add .; git commit -q -m one; git push -q origin main)
  done
  git clone -q --bare library outer; git clone -q outer outer-source
  (cd outer-source; git submodule --quiet add $ROOT/inner in; git commit -q -m in; git push -q origin main)
  git -C repo checkout -q -b with-sub; git -C repo submodule --quiet add $ROOT/library sub
  git -C repo commit -q -m sub; git -C repo checkout -q main; rm -rf repo/sub repo/.git/modules`;
const SUBMODULES = [
  submodule("clean"),
  submodule("deleted", "", { deleted: true }),
  submodule("deep-name", "", { sub: "vendor/lib/sub" }),
  submodule("deep-name-commit", `cd vendor/lib/sub; ${COMMIT}; git reset -q --hard HEAD~1`, { sub: "vendor/lib/sub" }),
  submodule("own-commit", `cd sub; ${COMMIT}; cd ..; git commit -q -a -m moved`),
  submodule("own-commit-not-in-parent", `cd sub; ${COMMIT}`),
  submodule("pushed", `cd sub; ${COMMIT}; git push -q origin HEAD:refs/heads/pushed; cd ..; git commit -q -a -m moved`),
  submodule("branch-only", `cd sub; git checkout -q -b mine; ${COMMIT}; git checkout -q main`),
  submodule("only-in-reflog", `cd sub; ${COMMIT}; git reset -q --hard HEAD~1`),
  submodule("stash", "cd sub; echo new > l; git stash -q"),
  submodule("tag", `cd sub; ${COMMIT}; git tag mine; git reset -q --hard HEAD~1; git reflog expire --expire=now --all`),
  submodule("checkpoint", `cd sub; ${COMMIT}; git update-ref refs/t3/x HEAD; git reset -q --hard HEAD~1; git reflog expire --expire=now --all`),
  submodule("checkpoint-deleted", `cd sub; ${COMMIT}; git update-ref refs/t3/x HEAD; git reset -q --hard HEAD~1; git reflog expire --expire=now --all`, { deleted: true }),
  submodule("checkpoint-pushed", "cd sub; git update-ref refs/t3/x $(git commit-tree -p HEAD -m snapshot HEAD^{tree})"),
  submodule("changed", "echo new > sub/l"),
  submodule("staged", "echo new > sub/l; git -C sub add l"),
  submodule("new-file", "echo new > sub/new"),
  submodule("ignored-file", "echo new > sub/ignored"),
  submodule("dependencies", "echo node_modules > sub/.git-ignore; mv sub/.git-ignore $(git -C sub rev-parse --absolute-git-dir)/info/exclude; mkdir sub/node_modules; echo x > sub/node_modules/x"),
  submodule("unchecked", "git -C sub update-index --assume-unchanged l; echo new > sub/l"),
  submodule("half-done", "cd sub; touch $(git rev-parse --absolute-git-dir)/MERGE_HEAD; git rev-parse HEAD > $(git rev-parse --absolute-git-dir)/MERGE_HEAD"),
  submodule("with-worktree", "git -C sub worktree add -q -b beside $ROOT/beside"),
  submodule("deinit", "git submodule --quiet deinit sub"),
  submodule("deinit-commit", `(cd sub; ${COMMIT}; git reset -q --hard HEAD~1); git submodule --quiet deinit sub`),
  submodule("deinit-file", "git submodule --quiet deinit sub; mkdir -p sub; echo new > sub/new"),
  submodule("deinit-half-done", "echo x > $(git -C sub rev-parse --absolute-git-dir)/MERGE_HEAD; git submodule --quiet deinit sub"),
  submodule("by-link", "mv deep $ROOT/deep-of-by-link; ln -s $ROOT/deep-of-by-link deep", { sub: "deep/sub" }),
  submodule("removed", "git rm -q sub; git commit -q -m gone"),
  submodule("removed-commit", `(cd sub; ${COMMIT}; git reset -q --hard HEAD~1); git rm -q sub; git commit -q -m gone`),
  submodule("inside", "git submodule --quiet update --init --recursive", { from_library: "outer" }),
  submodule("inside-not-filled", "", { from_library: "outer" }),
  submodule("inside-commit", `git submodule --quiet update --init --recursive; cd sub/in; ${COMMIT}; git reset -q --hard origin/main`, { from_library: "outer" }),
  submodule("inside-file", "git submodule --quiet update --init --recursive; echo new > sub/in/new", { from_library: "outer" }),
  submodule("no-remote", "git -C sub remote remove origin"),
  submodule("broken", "echo broken > $(git -C sub rev-parse --absolute-git-dir)/HEAD"),
  // A clone that nobody declared as a submodule.
  branch("undeclared", { settled: undefined, more: "git clone -q $ROOT/library sub; git add sub 2>/dev/null; git commit -q -m sub" }),
  // Its repository is in the folder itself.
  branch("embedded", { settled: undefined, more: "git clone -q $ROOT/library sub; git submodule --quiet add $ROOT/library sub; git commit -q -m sub" }),
  branch("embedded-commit", { settled: undefined, more: `git clone -q $ROOT/library sub; git submodule --quiet add $ROOT/library sub; git commit -q -m sub; cd sub; ${COMMIT}; git reset -q --hard HEAD~1` }),
  // Of a worktree whose submodules were never filled.
  branch("never-filled", { settled: undefined, from: "with-sub" }),
  branch("never-filled-gone", { settled: undefined, from: "with-sub", more: "rmdir sub" }),
  branch("never-filled-file", { settled: undefined, from: "with-sub", more: "echo new > sub/new" }),
  branch("never-filled-link", { settled: undefined, from: "with-sub", more: "rmdir sub; ln -s $ROOT/library-source sub" }),
];

/**
 * The folder of a task in the project and in `repo/api` inside it, on one branch;
 * `more` is done in it. With `plain` the project's part is a folder with a link.
 */
const task = (id, more = "", { plain = false, ...further } = {}) => {
  const root = `$BASE/worktrees/repo/${id}`;
  return {
    id, path: root, days: 9, branch: id, task: { plain }, ...further,
    setup: [
      plain ? `mkdir -p ${root}; ln -s $ROOT/repo/a ${root}/a` : `git -C repo worktree add -q -b ${id} ${root}`,
      `git -C repo/api worktree add -q -b ${id} ${root}/api`,
      `cd ${root}`,
      more || ":",
    ].join("\n"),
  };
};
const API = "git init -q repo/api; (cd repo/api; echo out > .gitignore; echo b > b; git add .; git commit -q -m one)";
const OWN = "pwd > own; git add own; git commit -q -m own";
const TASKS = [
  task("clean"), task("gone-clean", "", { deleted: true }),
  task("plain", "", { plain: true }), task("gone-plain", "", { plain: true, deleted: true }),
  task("new-in-api", "echo 1 > api/new"), task("gone-new-in-api", "echo 1 > api/new", { deleted: true }),
  task("new-in-project", "echo 1 > new"), task("gone-new-in-project", "echo 1 > new", { deleted: true }),
  task("changed-in-api", "echo 1 > api/b"), task("changed-in-project", "echo 1 > a"),
  task("staged-in-api", "echo 1 > api/b; git -C api add b"),
  task("ignored-in-api", "echo 1 > api/out"),
  task("modules-in-api", "echo node_modules >> $ROOT/repo/api/.git/info/exclude; mkdir api/node_modules; echo 1 > api/node_modules/a"),
  task("commit-in-api", `cd api; ${OWN}`), task("commit-in-project", OWN),
  task("detached-api", "git -C api checkout -q --detach"), task("switched-api", "git -C api checkout -q -b switched-api-2"),
  task("switched-project", "git checkout -q -b switched-project-2"),
  task("locked-api", "git -C $ROOT/repo/api worktree lock $PWD/api"),
  task("cloned-in-api", "git clone -q api api/clone"),
  task("half-done-api", "touch $(git -C api rev-parse --git-dir)/MERGE_HEAD"),
  task("without-api", "git -C $ROOT/repo/api worktree remove $PWD/api"),
  task("without-project", "mv api ../kept-api; rm -rf ./*  .git; mv ../kept-api api"),
  task("plain-file", "echo 1 > notes", { plain: true }), task("plain-new-in-api", "echo 1 > api/new", { plain: true }),
  task("gone-plain-file", "echo 1 > notes", { plain: true, deleted: true }),
  task("used-lately", "", { days: 1 }),
];
const TASK_COMMITS = [
  task("nothing"), task("plain-nothing", "", { plain: true }),
  task("api-own", `cd api; ${OWN}`), task("project-own", OWN),
  task("api-merged", `cd api; ${OWN}; git -C $ROOT/repo/api merge -q api-merged`),
  task("project-merged", `${OWN}; git -C $ROOT/repo merge -q project-merged`),
  task("api-pushed", `cd api; ${OWN}; git push -q $ROOT/api.git api-pushed; git fetch -q origin`),
  task("new-in-api-too", "echo 1 > api/new"), task("gone-nothing", "", { deleted: true }),
].map((it) => ({ ...it, settled: 2 }));

// What no thread has. `late` runs when the threads' own are there.
const UNUSED = [
  worktree("used", "$BASE/worktrees/repo/used", { days: 1 }),
  worktree("used-inside", "$BASE/worktrees/repo/holds-used/one", { days: 1 }),
  worktree("used-flat", "$HOME/now/used-flat", { days: 1 }),
  worktree("gone-by-hand", "$BASE/worktrees/repo/gone-by-hand", { deleted: true, branch: null }),
  scratch("used-scratch", "", { days: 1 }),
];
const UNUSED_LATE = `
  tree() { git -C repo worktree add -q --detach "$1"; }
  for it in $BASE/worktrees $HOME/now $HOME/before; do
    tree $it/repo/free; mkdir -p $it/repo/plain $it/empty; echo x > $it/repo/plain/x
  done
  cd $BASE/worktrees; w=$PWD; cd $ROOT
  tree $w/flat; tree "$w/repo/two words"; tree $w/repo/young-tree; mkdir $w/repo/young
  mkdir -p $w/repo/.replaced-free-a1b2c3; echo x > $w/repo/.replaced-free-a1b2c3/x
  git init -q $w/cloned; tree $w/cloned/inside; git init -q $w/repo/cloned; echo x > $w/a-file
  tree $w/repo/nested/replay/1; tree $w/repo/nested/replay/2; mkdir $w/repo/nested/replay/3
  tree $w/repo/holds-used/two
  tree $w/repo/was-moved/one; git -C repo worktree lock $w/repo/was-moved/one; mv $w/repo/was-moved/one $w/repo/was-moved/other
  tree $w/repo/by-link/one; git -C repo worktree lock $w/repo/by-link/one; mv $w/repo/by-link/one elsewhere; ln -s $ROOT/elsewhere $w/repo/by-link/one
  ln -s $ROOT/elsewhere $w/repo/link; ln -s $ROOT/elsewhere $w/link
  git init -q $w/repo/project; tree $w/repo/project/inside; mkdir -p $w/around/deep $w/around/other
  mkdir -p $BASE/scratch/none/out $BASE/scratch/cloned; git init -q $BASE/scratch/cloned; tree $BASE/scratch/tree; echo x > $BASE/scratch/a-file
  mkdir $BASE/scratch/young
  find $BASE $HOME/now $HOME/before -depth -type d -not -name 'young*' -exec touch -d '2 days ago' {} +`;

const GROUPS = [
  { name: "folders without a project, any local file keeps", rules: { worktreeKeepWhen: "any-local-files" }, threads: FOLDERS },
  { name: "folders without a project, tracked changes keep", rules: { worktreeKeepWhen: "tracked-changes" }, threads: FOLDERS },
  {
    name: "folders without a project, rules about commits",
    rules: { worktreeAfterDays: null, worktreeOnDelete: false, worktreeOnMerge: true, worktreeUnchanged: true },
    threads: FOLDERS,
  },
  {
    name: "folders for worktrees that the settings name",
    settings: { worktreesDirectory: "~/now", previousWorktreesDirectories: ["~/before"] },
    threads: CUSTOM,
  },
  {
    name: "unused folders",
    settings: { worktreesDirectory: "~/now", previousWorktreesDirectories: ["~/before"] },
    // One of them holds a project two levels down, and one is a project.
    setup: "mkdir -p $BASE/worktrees/around/deep/project $BASE/worktrees/repo/project",
    projects: ["$BASE/worktrees/around/deep/project", "$BASE/worktrees/repo/project"],
    threads: UNUSED, late: UNUSED_LATE,
  },
  { name: "commits, both rules", rules: { ...COMMIT_RULES, worktreeOnMerge: true, worktreeUnchanged: true }, setup: ORIGIN, threads: COMMITS },
  { name: "commits, merged", rules: { ...COMMIT_RULES, worktreeOnMerge: true }, setup: ORIGIN, threads: COMMITS },
  { name: "commits, unchanged", rules: { ...COMMIT_RULES, worktreeUnchanged: true }, setup: ORIGIN, threads: COMMITS },
  { name: "commits, without a remote", rules: { ...COMMIT_RULES, worktreeOnMerge: true, worktreeUnchanged: true }, threads: FEW },
  { name: "commits, without a remote, merged", rules: { ...COMMIT_RULES, worktreeOnMerge: true }, threads: FEW },
  {
    name: "commits, without the remote's HEAD", rules: { ...COMMIT_RULES, worktreeOnMerge: true, worktreeUnchanged: true },
    setup: `${ORIGIN}\ngit -C repo remote set-head origin --delete`, threads: COMMITS,
  },
  {
    name: "commits, with a remote that is gone", rules: { ...COMMIT_RULES, worktreeOnMerge: true, worktreeUnchanged: true },
    setup: ORIGIN, threads: FEW, late: "rm -rf origin.git",
  },
  { name: "submodules, any local file keeps", rules: { worktreeKeepWhen: "any-local-files" }, setup: LIBRARIES, threads: SUBMODULES },
  { name: "submodules, uncommitted changes keep", rules: { worktreeKeepWhen: "uncommitted-changes" }, setup: LIBRARIES, threads: SUBMODULES },
  { name: "submodules, tracked changes keep", rules: { worktreeKeepWhen: "tracked-changes" }, setup: LIBRARIES, threads: SUBMODULES },
  { name: "tasks, any local file keeps", rules: { worktreeKeepWhen: "any-local-files" }, setup: API, threads: TASKS },
  { name: "tasks, uncommitted changes keep", rules: { worktreeKeepWhen: "uncommitted-changes" }, setup: API, threads: TASKS },
  { name: "tasks, tracked changes keep", rules: { worktreeKeepWhen: "tracked-changes" }, setup: API, threads: TASKS },
  {
    name: "tasks, rules about commits", rules: { ...COMMIT_RULES, worktreeUnchanged: true, worktreeOnMerge: true },
    setup: `${API}; git init -q --bare api.git; git -C repo/api remote add origin $ROOT/api.git`, threads: TASK_COMMITS,
  },
];

const run = (group) => {
  const top = realpathSync(mkdtempSync(join(tmpdir(), "folders-")));
  const [root, base, home] = ["root", "base", "home"].map((name) => join(top, name));
  for (const folder of [root, base, home]) mkdirSync(folder);
  const names = { ROOT: root, BASE: base, HOME: home };
  const real = (text) => text.replace(/\$(ROOT|BASE|HOME)/g, (_, name) => names[name]);
  const sh = (line) =>
    execFileSync("bash", ["-euc", line], { cwd: root, env: { ...process.env, ...names } });
  process.env.HOME = home;
  sh(`printf '[user]\n\tname = a\n\temail = a@localhost\n[init]\n\tdefaultBranch = main\n' > $HOME/.gitconfig
      git init -q repo; cd repo; echo a > a; git add .; git commit -q -m one`);
  if (group.setup) sh(group.setup);
  for (const thread of group.threads) sh(thread.setup);
  if (group.late) sh(group.late);
  const commit = (name) =>
    execFileSync("git", ["-C", join(root, "repo"), "rev-parse", name], { encoding: "utf8" }).trim();
  const pullRequest = (name) => {
    const { pr, id } = group.threads.find((thread) => thread.branch === name) ?? {};
    if (!pr) return null;
    return {
      number: 1, url: `https://example.test/pull/${id}`, title: id, state: pr.state, baseRef: pr.baseRef,
      headRef: name, headSha: commit(pr.head ?? name),
    };
  };

  const settings = {
    ...DEFAULT_SERVER_SETTINGS,
    ...group.settings,
    storageCleanup: {
      ...DEFAULT_SERVER_SETTINGS.storageCleanup, worktreeAfterDays: 7, worktreeOnDelete: true,
      ...group.rules,
    },
  };
  const now = Date.now();
  const at = (days) => new Date(now - days * DAY).toISOString();
  const rootOf = (thread) =>
    thread.parent ? rootOf(group.threads.find((it) => it.id === thread.parent)) : thread.id;
  const payload = (thread) => ({
    id: thread.id, projectId: "repo", title: thread.id, providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5.4" }, runtimeMode: "full-access",
    interactionMode: "default", worktreePath: real(thread.path), activeProviderThreadId: null,
    lineage: {
      rootThreadId: rootOf(thread), parentThreadId: thread.parent ?? null,
      relationshipToParent: thread.parent ? (thread.relation ?? "subagent") : null,
    },
    forkedFrom: null, createdBy: "user", creationSource: "web", branch: thread.branch,
    linkedPullRequest: null, createdAt: at(thread.days), updatedAt: at(thread.days),
    archivedAt: thread.archived ? at(thread.days) : null,
    settledOverride: thread.settled ? "settled" : null,
    settledAt: thread.settled ? at(thread.settled) : null,
    snoozedUntil: null, snoozedAt: null, pinnedAt: null, lastVisitedAt: null, deletedAt: null,
  });
  const date = (text) => (text === null ? null : DateTime.makeUnsafe(text));
  const shell = (thread) => {
    const own = payload(thread);
    for (const name of ["createdAt", "updatedAt", "archivedAt", "settledAt"]) own[name] = date(own[name]);
    const used = date(at(thread.days));
    return {
      ...own, activeRunId: null, latestVisibleMessage: null, hasActionableProposedPlan: false,
      itemCount: 0, visibleItemCount: 0, status: "completed", activityRunStatus: null,
      pendingRuntimeRequest: null, pendingBackgroundTasks: [], latestRunId: "run",
      latestRunRequestedAt: used, latestRunStartedAt: used, latestRunCompletedAt: used,
      latestUserMessageAt: used,
    };
  };
  const live = group.threads.filter((thread) => !thread.deleted).map(shell);
  const project = { id: "repo", title: "repo", workspaceRoot: join(root, "repo"), trackedFolders: [] };
  const projects = [project, ...(group.projects ?? []).map((path, index) =>
    ({ ...project, id: `more-${index}`, title: `more-${index}`, workspaceRoot: real(path) }))];
  const give = (service, own) => Effect.provideService(service, own);

  const program = Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    const insert = Effect.fnUntraced(function* (table, values) {
      const columns = yield* sql.unsafe(`PRAGMA table_info(${table})`);
      for (const column of columns) {
        if (column.notnull && column.dflt_value === null && !(column.name in values)) {
          values[column.name] = column.type === "INTEGER" ? 0 : "";
        }
      }
      const given = Object.keys(values);
      yield* sql.unsafe(
        `INSERT INTO ${table} (${given.join(", ")}) VALUES (${given.map(() => "?").join(", ")})`,
        given.map((name) => values[name]),
      );
    });
    for (const it of projects) yield* insert("projection_projects", {
      project_id: it.id, title: it.title, workspace_root: it.workspaceRoot, scripts_json: "[]",
      created_at: at(99), updated_at: at(99),
    });
    for (const thread of group.threads) {
      const own = payload(thread);
      if (thread.deleted) own.deletedAt = at(0);
      yield* insert("orchestration_v2_projection_threads", {
        thread_id: thread.id, project_id: "repo", title: thread.id, default_provider: "codex",
        runtime_mode: "full-access", interaction_mode: "default", created_at: own.createdAt,
        updated_at: own.updatedAt, archived_at: own.archivedAt, deleted_at: own.deletedAt,
        payload_json: JSON.stringify(own),
      });
      if (thread.task) {
        yield* insert("task_folders", {
          root: own.worktreePath, real_root: own.worktreePath, project_id: "repo", project_root: project.workspaceRoot,
          anchor: project.workspaceRoot, project_path: own.worktreePath, project_is_worktree: Number(!thread.task.plain),
          repositories_json: JSON.stringify([
            { repositoryPath: join(root, "repo/api"), worktreePath: join(own.worktreePath, "api"), name: "api" },
          ]),
          created_at: at(99),
        });
      }
      if (thread.schedule !== undefined) {
        yield* insert("scheduled_tasks", {
          task_id: thread.id, thread_id: thread.id, project_id: "repo", enabled: Number(thread.schedule),
        });
      }
    }
    const threadCommands = yield* ThreadCommandExecutor.make;
    const driver = yield* GitVcsDriver.GitVcsDriver;
    const settingsService = {
      getSettings: Effect.succeed(settings),
      subscribeChanges: Effect.succeed(Stream.empty),
    };
    const projectStore = {
      list: () => Effect.succeed(projects),
      listShells: () => Effect.succeed(projects),
    };
    // Its own code, over the same database and git.
    const taskFolders = yield* Layer.build(TaskFolders.layer.pipe(
      Layer.provide(Layer.mergeAll(TaskFolderStore.layer, LayoutCommandApprovals.layer, VcsProcess.layer, ManagedPolicy.layerTest())),
    )).pipe(
      give(Settings.ServerSettingsService, settingsService),
      give(ProjectStore.ProjectStoreV2, projectStore),
      give(ProjectionStore.ProjectionStoreV2, {}),
      give(GitWorkflowService.GitWorkflowService, driver),
    );
    const context = yield* Layer.build(StorageCleanup.layer).pipe(
      give(Settings.ServerSettingsService, settingsService),
      give(ProjectStore.ProjectStoreV2, projectStore),
      give(ProjectionStore.ProjectionStoreV2, {
        getShellSnapshot: () => Effect.succeed({
          threads: live.filter((it) => it.archivedAt === null),
          archivedThreads: live.filter((it) => it.archivedAt !== null),
        }),
        getThreadWorktreePaths: () =>
          Effect.succeed(live.map((it) => ({ threadId: it.id, worktreePath: it.worktreePath }))),
        getThreadShell: (id) => Effect.succeed(live.find((it) => it.id === id) ?? null),
        findThread: (id) => Effect.succeed(live.find((it) => it.id === id) ?? null),
      }),
      give(ThreadManagement.ThreadManagementService, {
        getShellSnapshot: (input) => Effect.succeed({
          threads: live.filter((it) => input?.threadIds?.includes(it.id) ?? true), archivedThreads: [],
        }),
      }),
      give(GitWorkflowService.GitWorkflowService, {}),
      give(ProviderSessionManager.ProviderSessionManagerV2, { isLive: () => Effect.succeed(false) }),
      give(Orchestrator.OrchestratorV2, { streamReactorEvents: () => Stream.empty }),
      give(GitManager.GitManager, {
        invalidateStatus: () => Effect.void,
        branchPullRequest: ({ branch }) => Effect.sync(() => pullRequest(branch)),
        commitPullRequest: () => Effect.succeed(null),
        checkedOutPullRequest: () => Effect.succeed(null),
      }),
      give(TerminalManager.TerminalManager, { listMetadata: Effect.succeed([]) }),
      give(PendingSettleScripts.PendingSettleScripts, { has: () => false }),
      give(ThreadCommandExecutor.ThreadCommandExecutor, threadCommands),
      // Never active, so that it sweeps only when asked.
      give(ServerActivation, Effect.never),
      give(TaskFolders.TaskFolders, Context.get(taskFolders, TaskFolders.TaskFolders)),
    );
    const service = Context.get(context, StorageCleanup.StorageCleanup);
    const report = yield* service.runNow;
    const outcomes = {};
    for (const entry of report.entries) {
      const thread = group.threads.find((it) => it.id === entry.threadId);
      // Of a task there is one for each checkout.
      const within = thread?.task && entry.path ? entry.path.slice(real(thread.path).length) : "";
      const name = thread ? thread.id + within : entry.path.replaceAll(root, "$ROOT").replaceAll(base, "$BASE").replaceAll(home, "$HOME");
      outcomes[name] = `${entry.outcome}: ${entry.reason}`;
    }
    const left = group.threads.filter((thread) => existsSync(real(thread.path))).map((thread) => thread.id);
    for (const { id, path, task } of group.threads) if (task && existsSync(real(`${path}/api`))) left.push(`${id}/api`);
    if (existsSync(join(root, "repo/a")) !== true) throw new Error("the project is gone");
    return { ...group, outcomes, left };
  }).pipe(
    Effect.scoped,
    give(HostProcess.HomeDirectory, home),
    Effect.provide(
      Layer.mergeAll(GitVcsDriver.layer, Sqlite.layerMemory).pipe(
        Layer.provideMerge(ServerConfig.layerTest(root, base)),
        Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
      ),
    ),
  );
  return Effect.runPromise(program).finally(() => rmSync(top, { recursive: true, force: true }));
};

const groups = [];
for (const group of GROUPS) groups.push(await run(group));
writeFileSync(out, `${JSON.stringify(groups, null, 1)}\n`);
