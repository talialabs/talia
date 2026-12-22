// What upstream's watch rules answer to the cases of upstream's own tests, and
// to the remark bodies below. The test file is run as it is: its test library
// is replaced by one that only calls the cases, and every call into
// pullRequestWatch.ts is recorded.
import { registerHooks } from "node:module";
import { pathToFileURL } from "node:url";
import { writeExpected, upstream } from "./lib.mjs";

const source = pathToFileURL(`${upstream}/apps/server/src/orchestration-v2/`).href;
const recorded = [];
const names = ["evaluatePullRequestWatch", "pullRequestWatchMessage"];

const library = `
const check = new Proxy(function () {}, { get: () => check, apply: () => undefined });
export const assert = check;
export const expect = check;
export const describe = (name, body) => body();
const each = (rows) => (name, body) => rows.forEach((row) => body(...[row].flat()));
export const it = Object.assign((name, body) => body(), { each, effect: () => {} });
`;
const wrapped = `
import * as real from "${source}pullRequestWatch.ts?real";
export * from "${source}pullRequestWatch.ts?real";
${names
  .map(
    (name) => `export const ${name} = (...args) => {
  const taken = structuredClone(args);
  const result = real.${name}(...args);
  globalThis.record("${name}", taken, result);
  return result;
};`,
  )
  .join("\n")}
`;

registerHooks({
  resolve(specifier, context, next) {
    if (specifier === "@effect/vitest") return { url: "watch:library", shortCircuit: true };
    if (specifier === "./pullRequestWatch.ts" && context.parentURL.endsWith(".test.ts")) {
      return { url: "watch:wrapped", shortCircuit: true };
    }
    return next(specifier, context);
  },
  load(url, context, next) {
    if (url === "watch:library") return { format: "module", source: library, shortCircuit: true };
    if (url === "watch:wrapped") return { format: "module", source: wrapped, shortCircuit: true };
    return next(url, context);
  },
});
globalThis.record = (name, args, result) => recorded.push({ name, args, result });
await import(`${source}pullRequestWatch.test.ts`);

// Remark bodies with what GitHub renders and what it does not.
const real = await import(`${source}pullRequestWatch.ts`);
const emoji = "\u{1F600}";
const bodies = [
  "<details><summary>Nit</summary>\n\nRename `<b>this</b>` please.</details>",
  "Use Promise<code> and Vec<code></code>, not <code>x</code>.",
  "a ``<i> ` </i>`` b <i>c</i> ` unclosed <b>d",
  "` one\n\n<b>two</b> ` three",
  "```\n<b>kept</b>\n```\n<b>gone</b>\n~~~x\n<i>kept</i>\n~~\n~~~~\n<i>gone</i>",
  "``` a`b\n<b>gone</b>",
  "text\n    <b>continuation</b>\n\n    <b>code</b>\n\t<i>code</i>",
  "<!-- hidden -->shown <!-- unclosed",
  '<a href="x>y" title=\'<\'>link</a> <a href="open>rest <p/> <h7>no</h7> <var>v</var>',
  "< b> </ b> <B>upper</B> <br/> <img src=x> x<br>y",
  `${"a".repeat(196)}${emoji}${"b".repeat(20)}`,
  `${"a".repeat(195)}${emoji}${"b".repeat(20)}`,
  "c".repeat(200),
  "c".repeat(201),
  " \u00A0 spaced \u2028 out \uFEFF ",
  "",
];
const at = "2026-10-02T12:00:00.000Z";
const remarks = bodies.map((body, index) => ({
  id: `r${index}`,
  kind: "review-comment",
  author: { login: "reviewer", name: null, avatarUrl: null },
  body,
  createdAt: at,
  url: null,
  path: null,
  reviewState: index % 2 ? "APPROVED" : null,
}));
for (let index = 0; index < remarks.length; index += 8) {
  const report = { changes: [{ kind: "remarks", remarks: remarks.slice(index, index + 8) }] };
  const input = {
    number: 7,
    url: "https://github.com/o/r/pull/7",
    baseBranch: "main",
    headSha: null,
    report: { ...report, exhausted: false },
  };
  recorded.push({
    name: "pullRequestWatchMessage",
    args: [input],
    result: real.pullRequestWatchMessage(input),
  });
}
const many = Array.from({ length: 12 }, (_, index) => ({
  name: `job ${index}`,
  status: index % 2 ? "failure" : "cancelled",
  description: null,
  url: index % 3 ? `https://ci.example/${index}` : null,
}));
const everything = {
  number: 7,
  url: "https://github.com/o/r/pull/7",
  baseBranch: "main",
  headSha: "0123456789abcdef",
  report: {
    exhausted: true,
    changes: [
      { kind: "checks-failed", failed: many },
      { kind: "checks-finished", passed: 1, failing: many.slice(0, 1) },
      { kind: "checks-awaiting-approval", checks: many.slice(0, 2) },
      { kind: "checks-passed", count: 1, required: true },
      { kind: "checks-passed", count: 2, required: false },
      { kind: "no-checks", minutes: 16 },
      { kind: "needs-rebase" },
      { kind: "conflicting" },
      { kind: "merge-queue-removed", reason: null },
      { kind: "merge-queue-removed", reason: "failed_checks" },
    ],
  },
};
recorded.push({
  name: "pullRequestWatchMessage",
  args: [everything],
  result: real.pullRequestWatchMessage(everything),
});
for (const detail of [
  { state: "merged", baseBranch: "main", mergeCommitSha: "abcdef0123456789", mergedBy: { login: "a" } },
  { state: "merged", baseBranch: "release" },
  { state: "closed", baseBranch: "main" },
]) {
  const input = { number: 3, url: "https://github.com/o/r/pull/3", detail };
  recorded.push({
    name: "pullRequestWatchEndMessage",
    args: [input],
    result: real.pullRequestWatchEndMessage(input),
  });
}

writeExpected("watch_rules", recorded);
console.log(`watch_rules: ${recorded.length} cases`);
