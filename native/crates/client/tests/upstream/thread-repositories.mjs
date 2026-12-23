// Writes expected/thread-repositories.json: which repositories the web app lists for a thread and
// in which order, from its own code, for made-up checkpoint scopes. Needs
// `. scripts/upstream-env.sh`, then `node thread-repositories.mjs`.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const load = (path) => import(join(process.env.TALIA_UPSTREAM, path));
// The web app writes its sentences through this.
await load("packages/shared/src/testing/i18n.ts");
const { threadChangedRepositories, threadRepositorySections } = await load(
  "packages/client-runtime/src/state/threadRepositories.ts",
);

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
];

const expected = CASES.map(([name, checkpointScopes, checkpoints, threadCwd]) => {
  const changed = threadChangedRepositories({ checkpointScopes, checkpoints });
  const all = threadRepositorySections({ changed, pinned: [], threadCwd, showAll: false });
  const listed = ({ key, name, cwd }) => ({ path: key, name, cwd });
  return {
    name,
    scopes: checkpointScopes,
    marks: checkpoints,
    threadCwd,
    visible: all.visible.map(listed),
    hidden: all.hidden.map(listed),
  };
});

mkdirSync(new URL("expected", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/thread-repositories.json", import.meta.url),
  `${JSON.stringify(expected, null, 1)}\n`,
);
