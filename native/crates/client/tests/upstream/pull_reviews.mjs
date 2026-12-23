// Writes expected/pull_reviews.json: what the web app's own code makes of made-up reviews.
// Needs `. scripts/upstream-env.sh`, then `node pull_reviews.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = execFileSync(
  "git",
  [
    "-C",
    process.env.TALIA_UPSTREAM,
    "show",
    `${WEB}:apps/web/src/components/pullRequest/pullRequestDetail.logic.ts`,
  ],
  { encoding: "utf8", maxBuffer: 1 << 28 },
);

// One function cut out of a source file: from its line to the closing one.
const cut = (name) => {
  const start = source.search(new RegExp(`^(export )?function ${name}\\b`, "m"));
  if (start < 0) throw new Error(`no ${name}`);
  const rest = source.slice(start);
  const close = rest.match(/^\}$/m);
  return rest.slice(0, close.index + close[0].length).replace(/^export /, "") + "\n";
};

const logic = [
  ...[
    "pullRequestReviewOutcome",
    "instant",
    "newestPullRequestCommitAt",
    "isPullRequestVerdictStale",
    "latestPullRequestReviewOutcomes",
  ].map(cut),
  "export { latestPullRequestReviewOutcomes };",
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "pull-reviews-"));
writeFileSync(join(folder, "logic.ts"), logic);
let web;
try {
  web = await import(join(folder, "logic.ts"));
} finally {
  if (!process.env.KEEP) rmSync(folder, { recursive: true });
}

const said = (id, login, reviewState, day) => ({
  id,
  kind: "review",
  author: login === null ? null : { login },
  body: "Words.",
  createdAt: `2026-12-${day}T12:00:00.000Z`,
  reviewState,
});
const commit = (day) => ({ committedDate: `2026-12-${day}T12:00:00.000Z` });
const cases = [
  ["nothing", [], []],
  ["one approval", [said("a", "bea", "APPROVED", "20")], [commit("19")]],
  ["before the newest commit", [said("a", "bea", "approved", "18")], [commit("19"), commit("17")]],
  ["at the commit", [said("a", "bea", "APPROVED", "19")], [commit("19")]],
  [
    "the newer wins, out of order",
    [said("a", "bea", "APPROVED", "20"), said("b", "bea", "CHANGES_REQUESTED", "19")],
    [],
  ],
  [
    "taken back",
    [said("a", "bea", "CHANGES_REQUESTED", "18"), said("b", "bea", "DISMISSED", "19")],
    [],
  ],
  [
    "a remark changes nothing",
    [said("a", "bea", "APPROVED", "18"), said("b", "bea", "COMMENTED", "19")],
    [],
  ],
  [
    "several, in the order they spoke",
    [
      said("a", "cal", " changes_requested ", "18"),
      said("b", "bea", "approved", "19"),
      said("c", null, "APPROVED", "19"),
      said("d", null, "APPROVED", "20"),
      said("e", "cal", "approved", "21"),
    ],
    [commit("20")],
  ],
  ["no verdict", [said("a", "bea", null, "18"), said("b", "cal", "PENDING", "19")], []],
];

const out = cases.map(([name, comments, commits]) => ({
  name,
  activity: { comments, commits },
  outcomes: web.latestPullRequestReviewOutcomes(comments, commits).map((entry) => ({
    login: entry.actor?.login ?? null,
    outcome: entry.outcome,
    stale: entry.stale,
  })),
}));

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/pull_reviews.json", import.meta.url), `${JSON.stringify(out)}\n`);
console.log(out.length);
