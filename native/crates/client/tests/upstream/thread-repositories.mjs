// Writes expected/thread-repositories.json: which repositories the web app lists for a thread and
// in which order, and which can be added, from its own code, for made-up checkpoint scopes. Needs
// `. scripts/upstream-env.sh`, then `node thread-repositories.mjs`.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const load = (path) => import(join(process.env.TALIA_UPSTREAM, path));
// The web app writes its sentences through this.
await load("packages/shared/src/testing/i18n.ts");
const { threadChangedRepositories, threadRepositorySections, pinnableThreadRepositories } =
  await load("packages/client-runtime/src/state/threadRepositories.ts");

const scope = (id, path, more = {}) => ({ id, cwd: path, repositoryPath: path, parentScopeId: null, ...more });
const mark = (scopeId, ordinalWithinScope, runId = "run") => ({ scopeId, ordinalWithinScope, runId });
const CASES = [
  ["no scopes", [], [], "/work/app"],
  ["the folder's own scope is no repository", [{ id: "root", cwd: "/work/app" }], [], "/work/app"],
  [
    "by name, then by path",
    [
      scope("b", "/x/beta"),
      scope("B", "/x/Beta"),
      scope("a2", "/z/alpha"),
      scope("a1", "/y/alpha"),
      scope("u", "/x/_tools"),
      scope("d", "/x/a-b"),
      scope("n", "/x/ab"),
      scope("l", "/x/zulu", { label: "Alpha two" }),
    ],
    [],
    "/work/app",
  ],
  [
    "the one changed last first",
    [scope("a", "/r/a"), scope("b", "/r/b"), scope("c", "/r/c"), scope("d", "/r/d")],
    [mark("b", 2), mark("c", 5), mark("b", 1), mark("a", 9, null), mark("d", 0)],
    "/r/d",
  ],
  [
    "more than are shown",
    ["a", "b", "c", "d", "e", "f"].map((name) => scope(name, `/r/${name}`)),
    [mark("f", 3)],
    null,
  ],
  ["one repository is not sorted by change", [scope("a", "/r/a/")], [], null],
  [
    "pins first, in the order they were added, none twice",
    [scope("a", "/r/a"), scope("b", "/r/b")],
    [mark("b", 1)],
    "/r/app",
    { pinned: ["/r/z", "/r/b", "/r/app", "/r/z"] },
  ],
  ["only pins", [], [], "/r/app", { pinned: ["/r/a", "/r/c"] }],
  [
    "a thread that reaches none lists no pin",
    [scope("a", "/r/a")],
    [],
    "/r/app",
    { pinned: ["/r/c"], reachesTracked: false },
  ],
  [
    "pins beyond those shown",
    ["a", "b", "c", "d"].map((name) => scope(name, `/r/${name}`)),
    [],
    "/r/app",
    { pinned: ["/r/x"] },
  ],
];

// What the server says of the project's folders: the thread's own, one without a history, one
// that is gone.
const folders = ["a", "b", "c", "app", "plain", "gone", "z"].map((name) => ({
  name,
  path: `/r/${name}`,
  state: name === "plain" ? "plain" : name === "gone" ? "missing" : "git",
}));

const expected = CASES.map(([name, checkpointScopes, checkpoints, threadCwd, more = {}]) => {
  const changed = threadChangedRepositories({ checkpointScopes, checkpoints });
  const pinned = (more.pinned ?? []).map((path) => ({
    repositoryPath: path,
    name: path.split("/").at(-1),
  }));
  const reachesTracked = more.reachesTracked ?? true;
  const all = threadRepositorySections({
    changed,
    pinned,
    threadCwd,
    showAll: false,
    reachesTracked,
  });
  const listed = ({ key, name, cwd, origin }) => ({ path: key, name, cwd, origin });
  return {
    name,
    scopes: checkpointScopes,
    marks: checkpoints,
    threadCwd,
    pinned,
    reachesTracked,
    folders: { folders },
    visible: all.visible.map(listed),
    hidden: all.hidden.map(listed),
    pinnable: pinnableThreadRepositories({ folders, sections: all, threadCwd }),
  };
});

mkdirSync(new URL("expected", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/thread-repositories.json", import.meta.url),
  `${JSON.stringify(expected, null, 1)}\n`,
);
