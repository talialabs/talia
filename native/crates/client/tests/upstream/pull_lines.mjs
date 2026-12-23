// Writes expected/pull_lines.json: where the web app's own code puts a review comment on lines of
// a pull request's diff, for made-up patches (`resolveDiffReviewAnchor`).
// Needs `. scripts/upstream-env.sh`, then `node pull_lines.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 28,
  });
const one = (source, name) => {
  const found = source.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"));
  if (!found) throw new Error(`no ${name}`);
  return found[0].replace(/^(export )?/, "export ");
};

const pierre = realpathSync(join(process.env.TALIA_UPSTREAM, "apps/web/node_modules/@pierre/diffs"));
const { parsePatchFiles } = await import(join(pierre, "dist/index.js"));

const context = read("apps/web/src/reviewCommentContext.ts");
const source = [
  'import { findDiffExcerpt } from "./excerpt.ts";',
  ...[
    "stripTrailingNewline",
    "buildDiffReviewLines",
    "getDiffReviewSelectionPoint",
    "findDiffReviewLineIndex",
    "resolveDiffReviewPosition",
    "reviewHunkIndex",
    "resolveDiffReviewAnchor",
  ].map((name) => one(context, name)),
  one(read("apps/web/src/components/pullRequest/pullRequestDiff.logic.ts"), "isLineInFileDiff"),
].join("\n");
const folder = mkdtempSync(join(tmpdir(), "pull-lines-"));
writeFileSync(join(folder, "excerpt.ts"), read("packages/shared/src/diffExcerpt.ts"));
writeFileSync(join(folder, "web.ts"), source);
const web = await import(join(folder, "web.ts"));
rmSync(folder, { recursive: true });

let seed = 5;
const random = (below) => {
  seed = (seed * 48271) % 2147483647;
  return seed % below;
};

// A patch of one to three hunks, and the lines a person can press in it.
const made = () => {
  let old = 1 + random(4);
  let now = old;
  const texts = [];
  const hunks = [];
  for (let hunk = 1 + random(3); hunk > 0; hunk -= 1) {
    const lines = [];
    for (let count = 1 + random(7); count > 0; count -= 1) lines.push([" ", "+", "-"][random(3)]);
    // As git writes a patch: in a run of changed lines the removed ones come first.
    for (let at = 1; at < lines.length; at += 1) {
      for (let back = at; back > 0 && lines[back] === "-" && lines[back - 1] === "+"; back -= 1) {
        [lines[back - 1], lines[back]] = [lines[back], lines[back - 1]];
      }
    }
    const olds = lines.filter((line) => line !== "+").length;
    const news = lines.filter((line) => line !== "-").length;
    const head = `@@ -${olds === 0 ? old - 1 : old},${olds} +${news === 0 ? now - 1 : now},${news} @@`;
    texts.push([head, ...lines.map((line, at) => `${line}line ${hunk}.${at}`)].join("\n"));
    const rows = [];
    let [left, right] = [old, now];
    for (const line of lines) {
      rows.push([line, `line ${hunk}.${rows.length}`]);
      if (line !== "+") left += 1;
      if (line !== "-") right += 1;
    }
    hunks.push([olds === 0 ? old - 1 : old, olds, news === 0 ? now - 1 : now, news, rows]);
    const gap = 3 + random(5);
    [old, now] = [left + gap, right + gap];
  }
  const text = `diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n${texts.join("\n")}\n`;
  return { text, hunks };
};

const side = (spot) => (spot[0] === "-" ? "deletions" : "additions");
const diffs = [];
const cases = [];
for (let diff = 0; diff < 120; diff += 1) {
  const { text, hunks } = made();
  const file = parsePatchFiles(text)[0].files[0];
  diffs.push(hunks);
  const spots = [];
  for (const [oldStart, oldCount, newStart, newCount, rows] of hunks) {
    let old = oldStart + (oldCount === 0 ? 1 : 0);
    let now = newStart + (newCount === 0 ? 1 : 0);
    for (const [change] of rows) {
      if (change !== "+") spots.push(["-", old]);
      if (change !== "-") spots.push(["+", now]);
      if (change !== "+") old += 1;
      if (change !== "-") now += 1;
    }
  }
  // And lines off the diff.
  spots.push(["+", 900], ["-", 900]);
  for (let count = 0; count < 24; count += 1) {
    const start = spots[random(spots.length)];
    const end = random(4) === 0 ? start : spots[random(spots.length)];
    const ranged = random(5) !== 0;
    const range = { start: start[1], side: side(start), end: end[1], endSide: side(end) };
    cases.push([diff, start, end, ranged, web.resolveDiffReviewAnchor(file, range, ranged)]);
  }
}

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/pull_lines.json", import.meta.url),
  `${JSON.stringify({ diffs, cases })}\n`,
);
console.log(`${cases.length} cases, ${cases.filter((one) => one[4] === null).length} off the diff`);
