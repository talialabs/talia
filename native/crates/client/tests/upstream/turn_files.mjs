// Writes expected/turn_files.json: which turn "Open diff" takes for a link's path, as the web app
// finds it. Needs `. scripts/upstream-env.sh`, then `node turn_files.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const module = "packages/client-runtime/src/state/threadCheckpoints.ts";
execFileSync("git", ["-C", upstream, "diff", "--quiet", "HEAD", WEB, "--", module]);
const { findLatestTurnChangingFile } = await import(`${upstream}/${module}`);

const turn = (paths, cut = false) => ({ paths, cut });
const threads = [
  [],
  [turn(["src/a.ts", "b.ts"])],
  [turn(["src/a.ts"]), turn(["other.ts"])],
  [turn(["src/a.ts"]), turn(["lib/a.ts", "src/a.ts"])],
  [turn(["src/a.ts"]), turn(["lib/a.ts"], true)],
  [turn(["src/a.ts"]), turn(["a.ts"], true)],
  [turn(["src/a.ts"]), turn(["other.ts"], true)],
  [turn(["a.ts", "src/a.ts"])],
  [turn(["deep/src/a.ts"])],
];
const paths = ["a.ts", "src/a.ts", "./src/a.ts", "././b.ts", "lib/a.ts", "b.ts", "none.ts", ".", ""];
const cases = threads.flatMap((turns) =>
  paths.map((path) => {
    const summaries = turns.map((one, index) => ({
      index,
      files: one.paths.map((each) => ({ path: each })),
      ...(one.cut ? { filesTotal: { count: 99 } } : {}),
    }));
    const found = findLatestTurnChangingFile(summaries, path);
    return { turns, path, found: found && [found.summary.index, found.path] };
  }),
);
mkdirSync(new URL("expected", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/turn_files.json", import.meta.url), `${JSON.stringify(cases)}\n`);
