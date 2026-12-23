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
  const rest = source.slice(source.search(new RegExp(`^export function ${name}\\b`, "m")));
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
  "export { stepTourPosition, stopFilePaths, stopSubline };",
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

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/pull_guide.json", import.meta.url),
  `${JSON.stringify({ stops, steps })}\n`,
);
console.log(stops.length, steps.length, stops.map((one) => one.subline));
