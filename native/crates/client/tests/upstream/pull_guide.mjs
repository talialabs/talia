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
  cut("noteMarker"),
  cut("letterStopNotes"),
  "export { stepTourPosition, stopFilePaths, stopSubline, excerptRows, letterStopNotes };",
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
].map(([oldLine, newLine, hunk]) => {
  const kind = oldLine === null ? "addition" : newLine === null ? "deletion" : "context";
  return { oldLine, newLine, hunk, kind };
});
const excerpts = [];
for (const side of ["old", "new"]) {
  for (const [start, end] of [[10, 10], [11, 11], [11, 13], [12, 12], [14, 15], [13, 42], [42, 42], [90, 99], [1, 200]]) {
    const excerpt = { path: "a", side, start, end };
    const shown = web.excerptRows(rows, excerpt);
    excerpts.push({ excerpt, shown: [shown.length === 0 ? 0 : rows.indexOf(shown[0]), shown.length] });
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

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/pull_guide.json", import.meta.url),
  `${JSON.stringify({ stops, steps, rows, excerpts, lettered, pull, asks })}\n`,
);
console.log(stops.length, steps.length, stops.map((one) => one.subline));
