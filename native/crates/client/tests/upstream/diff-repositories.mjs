// Writes expected/diff-repositories.json: which repositories the web app's changes panel can read
// and which patches a turn's diff is shown as, from its own code
// (`threadRepositories.ts`), for made-up folders and checkpoints. Needs `. scripts/upstream-env.sh`,
// then `node diff-repositories.mjs`.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const load = (path) => import(join(process.env.TALIA_UPSTREAM, path));
// The web app writes its sentences through this.
await load("packages/shared/src/testing/i18n.ts");
const {
  threadChangedRepositories,
  threadGitRepositories,
  turnDiffSections,
} = await load("packages/client-runtime/src/state/threadRepositories.ts");

const scope = (id, path, more = {}) => ({ id, cwd: path, repositoryPath: path, parentScopeId: null, ...more });
const mark = (scopeId, ordinalWithinScope, runId = "run") => ({ scopeId, ordinalWithinScope, runId });
const folder = (name, state = "git") => ({ name, path: `/r/${name}`, state });
const taskFolder = (names) => ({
  repositories: names.map((name) => ({ repositoryPath: `/r/${name}`, worktreePath: `/task/${name}`, name })),
});

const REACHED = [
  ["a plain project folder", [], [], null, [folder("app", "plain"), folder("b"), folder("a"), folder("gone", "missing")], "/r/app"],
  ["the thread's own folder is not one of them", [], [], null, [folder("app"), folder("a")], "/r/app"],
  [
    "the changed ones first, the last changed first",
    [scope("a", "/r/a"), scope("c", "/r/c")],
    [mark("a", 1), mark("c", 2)],
    null,
    [folder("a"), folder("b"), folder("c")],
    "/r/app",
  ],
  [
    "a task folder's worktrees, also for one that changed elsewhere before",
    [scope("b", "/r/b", { cwd: "/old/b" }), scope("x", "/r/x")],
    [mark("b", 1)],
    taskFolder(["a", "b"]),
    null,
    "/task",
  ],
  ["only what changed where nothing is tracked", [scope("a", "/r/a", { label: "Label" })], [], null, null, "/r/app"],
  ["a task folder without a worktree", [scope("a", "/r/a")], [], taskFolder([]), null, "/task"],
  ["nothing", [], [], null, [], null],
];

const reached = REACHED.map(([name, checkpointScopes, checkpoints, task, folders, threadCwd]) => ({
  name,
  scopes: checkpointScopes,
  marks: checkpoints,
  taskFolder: task && { root: "/task", projectRoot: "/r/app", projectIsWorktree: false, ...task },
  folders: folders && { folders },
  threadCwd,
  repositories: threadGitRepositories({
    changed: threadChangedRepositories({ checkpointScopes, checkpoints }),
    taskFolder: task,
    folders,
    threadCwd,
  }).map(({ repositoryPath, name, cwd }) => ({ path: repositoryPath, name, cwd })),
}));

const patch = (path, repositoryPath, name, relativePath, diff) => ({ repositoryPath, name, relativePath, diff });
const SECTIONS = [
  ["only the folder's", { diff: "root patch" }],
  ["nothing", { diff: "" }],
  ["repositories without the folder's", { diff: " \n", repositories: [patch("", "/r/a", "a", "a", "A"), patch("", "/r/b", "b", "libs/b", "B")] }],
  ["an empty one is left out", { diff: "root", repositories: [patch("", "/r/a", "a", "a", "\n"), patch("", "/r/b", "b", "", "B")] }],
];

const sections = SECTIONS.map(([name, answer]) => ({
  name,
  answer,
  sections: turnDiffSections(answer, "Project").map(({ key, name, repositoryPath, relativePath, diff }) => ({
    key,
    name,
    repositoryPath,
    relativePath,
    diff,
  })),
}));

mkdirSync(new URL("expected", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/diff-repositories.json", import.meta.url),
  `${JSON.stringify({ reached, sections }, null, 1)}\n`,
);
