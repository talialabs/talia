// Writes expected/pull_guide.json: how the web app's own code walks the stops of a made-up
// review guide.
// Needs `. scripts/upstream-env.sh`, then `node pull_guide.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:packages/client-runtime/src/reviewGuideTour.ts`],
  { encoding: "utf8", maxBuffer: 1 << 28 },
);
const cut = (name) => {
  const rest = source.slice(source.search(new RegExp(`^(export )?function ${name}\\b`, "m")));
  return rest.slice(0, rest.match(/^\}$/m).index + 1).replace(/^export /, "") + "\n";
};
const logic = [
  // The words as they are in English.
  'const msg = (s, ...v) => (typeof s === "string" ? s : String.raw({ raw: s }, ...v));',
  "const mSource = (words) => words;",
  "const part = (strings, ...values) => String.raw({ raw: strings }, ...values.map((v) => Object.values(v)[0]));",
  "const plural = ({ count }, forms) => (count === 1 ? forms.one : forms.other);",
  cut("stepTourPosition"),
  cut("stopFilePaths"),
  cut("stopSubline"),
  cut("excerptRows"),
  "const quoteGitPatchPath = (path) => path;",
  source.match(/^const ROW_PREFIX = .*;$/m)[0],
  cut("rowsToPatch"),
  cut("noteMarker"),
  cut("letterStopNotes"),
  "export { stepTourPosition, stopFilePaths, stopSubline, excerptRows, letterStopNotes, rowsToPatch };",
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "pull-guide-"));
writeFileSync(join(folder, "logic.ts"), logic);
const web = await import(join(folder, "logic.ts"));
rmSync(folder, { recursive: true });

const stop = (excerpts, files) => ({
  excerpts: excerpts.map((path) => ({ path })),
  files: files.map((path) => ({ path })),
});
const stops = [
  stop([], []),
  stop(["a"], []),
  stop(["a", "a"], ["a"]),
  stop(["b"], ["a", "b", "c"]),
  stop([], ["a", "b"]),
].map((one) => ({
  stop: one,
  paths: web.stopFilePaths(one),
  subline: web.stopSubline(one),
}));
const steps = [];
for (const count of [0, 1, 3]) {
  for (const at of [0, 1, 2, 5]) {
    for (const delta of [1, -1]) {
      steps.push({ count, at, delta, to: web.stepTourPosition(at, delta, count) });
    }
  }
}

// A made-up diff of two hunks: a change in the middle of each, a deletion at the end.
const rows = [
  [10, 10, 0], [11, null, 0], [12, null, 0], [null, 11, 0], [null, 12, 0], [null, 13, 0],
  [13, 14, 0], [14, null, 0], [null, 15, 0], [15, 16, 0],
  [40, 41, 1], [null, 42, 1], [41, 43, 1], [42, null, 1],
  [null, 60, 2], [null, 61, 2],
].map(([oldLine, newLine, hunk]) => {
  const kind = oldLine === null ? "addition" : newLine === null ? "deletion" : "context";
  return { oldLine, newLine, hunk, kind };
});
// Where each row stands on both sides (`fileDiffRows`): the third hunk adds after line 58.
const at = [[10, 10], [40, 41], [59, 60]];
for (const row of rows) {
  [row.oldAt, row.newAt] = at[row.hunk];
  row.text = "x\n";
  at[row.hunk] = [row.oldAt + (row.oldLine === null ? 0 : 1), row.newAt + (row.newLine === null ? 0 : 1)];
}
const hunks = [0, 1, 2].map((hunk) => {
  const own = rows.filter((row) => row.hunk === hunk);
  const count = (side) => own.filter((row) => row[side] !== null).length;
  const [oldCount, newCount] = [count("oldLine"), count("newLine")];
  return {
    oldStart: oldCount === 0 ? own[0].oldAt - 1 : own[0].oldAt,
    oldCount,
    newStart: newCount === 0 ? own[0].newAt - 1 : own[0].newAt,
    newCount,
    lines: own.map((row) => row.kind),
  };
});
const excerpts = [];
for (const side of ["old", "new"]) {
  for (const [start, end] of [[10, 10], [11, 11], [11, 13], [12, 12], [14, 15], [13, 42], [42, 42], [60, 61], [90, 99], [1, 200]]) {
    const excerpt = { path: "a", side, start, end };
    const shown = web.excerptRows(rows, excerpt);
    const headers = web.rowsToPatch("a", "a", shown).split("\n").filter((line) => line.startsWith("@@"));
    excerpts.push({ excerpt, shown: [shown.length === 0 ? 0 : rows.indexOf(shown[0]), shown.length], headers });
  }
}
const noted = {
  excerpts: [
    { path: "a", side: "new", start: 10, end: 16 },
    { path: "a", side: "old", start: 11, end: 14 },
    { path: "b", side: "new", start: 1, end: 50 },
  ],
  notes: Array.from({ length: 28 }, (_, at) => ({
    path: at % 5 === 4 ? "b" : "a",
    line: 11 + (at % 4),
    title: `note ${at}`,
  })),
};
const lettered = { stop: noted, marked: web.letterStopNotes(noted).byExcerpt.map((lines) =>
  lines.map((one) => ({ line: one.line, markers: one.markers.map((mark) => mark.marker) }))) };

// What "a question of this stop" hands to a thread (`buildAskAboutGuideStopHandoff`).
const asking = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:apps/web/src/components/pullRequest/pullRequestDetail.logic.ts`],
  { encoding: "utf8", maxBuffer: 1 << 28 },
);
const piece = (pattern) => {
  const found = asking.match(pattern);
  if (!found) throw new Error(`no ${pattern}`);
  return found[0].replace(/^export /, "") + "\n";
};
const fn = (name) => piece(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"));
const handing = [
  // What the made-up cases need of the shared string helpers: they are plain ASCII.
  "const graphemeCutIndex = (characters, end) => end;",
  "const trimCutPrefix = (prefix) => prefix.trimEnd();",
  'const terminologyForUrl = () => ({ singular: "pull request" });',
  piece(/^const FINDING_BODY_MAX_LENGTH = .*;$/m),
  piece(/^const ANSWER_INSTRUCTIONS = \[[\s\S]*?\n\];$/m),
  ...["bounded", "boundedField", "pullRequestContextComment", "buildAskAboutGuideStopHandoff"].map(fn),
  "export { buildAskAboutGuideStopHandoff };",
].join("\n");
const second = mkdtempSync(join(tmpdir(), "pull-guide-"));
writeFileSync(join(second, "asking.ts"), handing);
const hand = await import(join(second, "asking.ts"));
rmSync(second, { recursive: true });

const pull = {
  number: 52,
  title: "Keep the lamp\nlit",
  url: "https://github.com/acme/lamp/pull/52",
  headBranch: "feat/wick",
  baseBranch: "main",
  state: "open",
  isDraft: false,
};
const asks = [
  [0, "The lock  is\ttaken late", "  It is taken after the read.\n", "Is the race real? ", [
    ["src/a.rs", "new", 10, 14], ["src/b.rs", "old", 3, 3]], " Why not take it first? "],
  [3, "Words only", "Nothing shown.", null, [], ""],
  [1, "Long", `${"wick ".repeat(400)}end`, `${"oil ".repeat(400)}`, [["a", "new", 1, 2]],
    `${"horn ".repeat(300)}?`],
].map(([index, title, summary, attention, excerpts, question]) => {
  const stop = {
    index,
    title,
    summary,
    attention,
    excerpts: excerpts.map(([path, side, start, end]) => ({ path, side, start, end })),
  };
  return { stop, question, handoff: hand.buildAskAboutGuideStopHandoff({ ...pull, stop, question }) };
});

// What "Ask agent" on lines of an excerpt hands to a thread (`GuideCommentDraft`,
// `buildAddSelectionToAgentHandoff`).
const contexts = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:apps/web/src/reviewCommentContext.ts`],
  { encoding: "utf8", maxBuffer: 1 << 28 },
);
const selecting = [
  "const graphemeCutIndex = (characters, end) => end;",
  "const trimCutPrefix = (prefix) => prefix.trimEnd();",
  'const terminologyForUrl = () => ({ singular: "pull request" });',
  piece(/^const FINDING_BODY_MAX_LENGTH = .*;$/m),
  ...["bounded", "boundedField", "pullRequestContextComment", "buildAddSelectionToAgentHandoff"].map(fn),
  contexts.match(/^export function diffReviewSelectionId\b[\s\S]*?\n}\n/m)[0].replace(/^export /, ""),
  "export { buildAddSelectionToAgentHandoff, diffReviewSelectionId };",
].join("\n");
const third = mkdtempSync(join(tmpdir(), "pull-guide-"));
writeFileSync(join(third, "selecting.ts"), selecting);
const select = await import(join(third, "selecting.ts"));
rmSync(third, { recursive: true });

const selections = [
  ["src/a.rs", { start: 12, side: "additions", end: 12, endSide: "additions" }, "Why here? "],
  ["web/b c.ts", { start: 4, side: "deletions", end: 6, endSide: "additions" }, `${"oil ".repeat(400)}?`],
].map(([path, range, request]) => {
  const comment = {
    id: `pull-request-guide:${select.diffReviewSelectionId(path, range)}`,
    sectionId: `pull-request-guide:${path}`,
    sectionTitle: "Review guide",
    filePath: path,
    startIndex: 1,
    endIndex: 2,
    rangeLabel: "+12",
    text: request,
    diff: "@@ -0,0 +12,1 @@\n+x",
  };
  const handoff = select.buildAddSelectionToAgentHandoff({ ...pull, comment, request });
  return { path, range, request, handoff };
});

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/pull_guide.json", import.meta.url),
  `${JSON.stringify({ stops, steps, rows, hunks, excerpts, lettered, pull, asks, selections })}\n`,
);
console.log(stops.length, steps.length, stops.map((one) => one.subline));
