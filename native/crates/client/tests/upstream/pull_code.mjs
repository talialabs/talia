// Writes expected/pull_code.json: what the web app's own code does with made-up changes of a
// pull request: the order of the files, which are tests, which start folded and the count of
// the viewed ones.
// Needs `. scripts/upstream-env.sh`, then `node pull_code.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 28,
  });

const folder = mkdtempSync(join(tmpdir(), "pull-code-"));
const load = async (name, path) => {
  writeFileSync(join(folder, name), read(path));
  return import(join(folder, name));
};
const order = await load("order.ts", "packages/client-runtime/src/diffFileOrder.ts");
const fold = await load("fold.ts", "packages/client-runtime/src/pullRequestDiffFold.ts");
const kinds = await load("kinds.ts", "packages/shared/src/changedFileKind.ts");
const viewed = await load(
  "viewed.ts",
  "apps/web/src/components/pullRequest/pullRequestFilesViewed.logic.ts",
);
const errors = read("apps/web/src/components/pullRequest/pullRequestDiffError.ts");
rmSync(folder, { recursive: true });
if (!errors.includes("is temporarily limiting requests")) throw new Error("the words changed");

let seed = 7;
const random = (below) => {
  seed = (seed * 48271) % 2147483647;
  return seed % below;
};
const pick = (list) => list[random(list.length)];

const FOLDERS = ["", "src/", "src/app/", "src/lib/", "Src/", "tests/", "src/__tests__/", "dist/",
  "pkg/a/", "pkg/b/", "docs/", "a_b/", "a-b/", ".github/", "vendor/x/", "__snapshots__/", "test/"];
const NAMES = ["index", "Index", "b.logic", "main", "view", "types", "util", "a", "A", "a1", "a10",
  "a2", "_x", "-y", "z.d", "config", "test_load", "load_test", "load_spec", "x.generated", "app.min"];
const ENDS = [".ts", ".tsx", ".js", ".mjs", ".d.ts", ".py", ".go", ".rb", ".test.ts", ".spec.tsx",
  ".browser.test.ts", ".md", ".snap", ".json", "", ".css"];
const SPECIAL = ["pnpm-lock.yaml", "Cargo.lock", "README.md", "requirements.txt"];
const path = () => (random(12) === 0 ? pick(FOLDERS) + pick(SPECIAL) : pick(FOLDERS) + pick(NAMES) + pick(ENDS));

const specifiers = (paths) => [
  () => `./${pick(NAMES)}`,
  () => `../${pick(NAMES)}`,
  () => `../../lib/${pick(NAMES)}.ts`,
  () => `./${pick(NAMES)}?url`,
  () => `./${pick(NAMES)}#part`,
  () => ".",
  () => "..",
  () => `@made/${pick(NAMES)}`,
  () => pick(paths).replace(/\.[^./]+$/, ""),
  () => `./${pick(paths).split("/").at(-1)}`,
  () => "react",
];
const line = (paths) => {
  const to = () => pick(specifiers(paths))();
  return pick([
    () => `import { x } from "${to()}";`,
    () => `import x from '${to()}'`,
    () => `export * from "${to()}";`,
    () => `const x = require("${to()}");`,
    () => `const x = await import(/* a */ "${to()}");`,
    () => `// import x from "${to()}"`,
    () => ` * import x from "${to()}"`,
    () => `/* from "${to()}" */`,
    () => `/* open from "${to()}"`,
    () => `import`,
    () => `} from`,
    () => `  "${to()}",`,
    () => `  '${to()}';`,
    () => `let a = 1;`,
  ])();
};

const orders = [];
for (let number = 0; number < 120; number++) {
  const paths = Array.from({ length: 2 + random(14) }, path);
  if (random(5) === 0) paths.push(paths[0]);
  const files = paths.map((path) => {
    const side = () => {
      const lines = [];
      const hunks = [];
      for (let hunk = random(3); hunk > 0; hunk--) {
        hunks.push(lines.length);
        for (let count = random(4); count > 0; count--) lines.push(line(paths));
      }
      return { lines, hunks };
    };
    return { path, added: side(), removed: side() };
  });
  const given = files.map((file, index) => ({
    index,
    path: file.path,
    additionLines: file.added.lines,
    deletionLines: file.removed.lines,
    hunks: Array.from(
      { length: Math.max(file.added.hunks.length, file.removed.hunks.length) },
      (_, at) => ({
        additionLineIndex: file.added.hunks[at] ?? -1,
        deletionLineIndex: file.removed.hunks[at] ?? -1,
      }),
    ),
  }));
  const ordered = order.orderDiffFilesForReview(given, (file) => file.path).map((file) => file.index);
  orders.push({ files, ordered });
}

const words = ["mock", "Mock", "Mockup", "fixture", "stub", "fake", "test", "Test", "spec", "e2e",
  "evals", "stories", "conftest", "latest", "FooTest", "vitest.setup", "a", "generated", "gen",
  "g", "pb", "_pb2", "min", "map", "zz_generated", "readme", "tests", "_test", "designer"];
const ends = [".ts", ".js", ".py", ".java", ".cs", ".go", ".dart", ".snap", ".md", ".json", ".d.ts",
  ".map", ".css", ".h", ".cc", ".swift", ""];
const dirs = ["", "src/", "__tests__/", "test/", "Tests/", "spec/", "mocks/", "__mocks__/",
  "testdata/", "generated/", "_generated/", "cypress/", "fixtures/", "specs/"];
const tests = [];
for (let number = 0; number < 800; number++) {
  const parts = [pick(words)];
  for (let more = random(3); more > 0; more--) parts.push(pick([".", "_", "-", ""]) + pick(words));
  const name = pick(dirs) + pick(dirs) + parts.join("") + pick(ends);
  tests.push({ path: name, test: kinds.isTestChangedFile(name) });
}
for (const name of ["Cargo.lock", "yarn.lock", "tests/yarn.lock", "test/x.min.js", "test_a.py"]) {
  tests.push({ path: name, test: kinds.isTestChangedFile(name) });
}

// Folds, as the tab decides and changes them.
const folds = [];
for (let number = 0; number < 200; number++) {
  let now = fold.EMPTY_PULL_REQUEST_DIFF_FOLDS;
  const steps = [];
  for (let step = 0; step < 6; step++) {
    const file = pick(["a", "b", "c"]);
    const test = file === "c";
    if (random(3) === 0) {
      const folded = random(2) === 0;
      const hidden = random(2) === 0 ? null : random(2) === 0 ? [] : ["c"];
      now = fold.foldAllPullRequestDiffs(
        now,
        folded ? "folded" : "expanded",
        hidden === null ? null : { shownKeys: hidden },
      );
      steps.push({ all: folded, hidden });
    } else {
      const folded = pick([true, false, null]);
      now = fold.withPullRequestDiffFold(now, test, (choices) =>
        fold.withFileDiffFold(choices, file, folded ?? undefined),
      );
      steps.push({ file, test, folded });
    }
    const seen = [];
    for (const [name, isTest] of [["a", false], ["b", false], ["c", true]]) {
      const group = isTest ? now.test : now.source;
      for (const marked of [false, true]) {
        for (const byDefault of [false, true]) {
          const override = group.override === null && byDefault ? "folded" : group.override;
          seen.push(fold.isFileDiffCollapsed(name, override, group.choices, marked));
        }
      }
    }
    steps.at(-1).folded_now = seen;
  }
  folds.push(steps);
}

const counts = [];
for (let number = 0; number < 200; number++) {
  const some = () => ["a", "b", "c", "d"].filter(() => random(2) === 0);
  const states = some().map((path) => [path, pick(["viewed", "unviewed", "dismissed"])]);
  const overlay = some().map((path) => [path, random(2) === 0]);
  counts.push({
    states,
    overlay,
    count: viewed.countViewedFiles(new Map(states), new Map(overlay)),
  });
}

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/pull_code.json", import.meta.url),
  `${JSON.stringify({ orders, tests, folds, counts })}\n`,
);
console.log(orders.length, tests.length, folds.length, counts.length);
