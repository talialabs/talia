// Writes expected/pull_head.json: what the web app's own code says of made-up pull requests and
// their reviews: whether "Approve" stands at the top, and whether maintainer edits are offered.
// Needs `. scripts/upstream-env.sh`, then `node pull_head.mjs`.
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

// One function cut out of a source file: from its line to the closing one.
const cut = (source, name) => {
  const start = source.search(new RegExp(`^(export )?function ${name}\\b`, "m"));
  if (start < 0) throw new Error(`no ${name}`);
  const rest = source.slice(start);
  const close = rest.match(/^\}$/m);
  return rest.slice(0, close.index + close[0].length).replace(/^export /, "") + "\n";
};
const pick = (path, names) => {
  const source = read(path);
  return names.map((name) => cut(source, name)).join("\n");
};

const DIR = "apps/web/src/components/pullRequest";
const logic = [
  pick(`${DIR}/pullRequestDetail.logic.ts`, [
    "pullRequestReviewOutcome",
    "instant",
    "newestPullRequestCommitAt",
    "isPullRequestVerdictStale",
    "latestPullRequestReviewOutcomes",
    "resolvePullRequestViewerReview",
  ]),
  pick("packages/client-runtime/src/pullRequestEditing.ts", ["canEditPullRequestMaintainerEdits"]),
  "export { latestPullRequestReviewOutcomes, resolvePullRequestViewerReview,",
  "  canEditPullRequestMaintainerEdits };",
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "pull-head-"));
writeFileSync(join(folder, "logic.ts"), logic);
const web = await import(join(folder, "logic.ts"));
rmSync(folder, { recursive: true });

const base = {
  provider: "github",
  state: "open",
  isDraft: false,
  viewer: "Keeper",
  author: { login: "mira" },
  capabilities: { review: { verdicts: ["comment", "approve"] }, edit: { maintainerEdits: true } },
  viewerPermissions: { verdicts: ["approve"], maintainerEdits: true },
  maintainerCanModify: false,
};
const details = [
  {},
  { state: "merged" },
  { isDraft: true },
  { author: { login: "keeper" } },
  { author: null },
  { viewer: undefined },
  { capabilities: { review: { verdicts: ["comment"] }, edit: {} } },
  { viewerPermissions: { verdicts: [] } },
  { viewerPermissions: { verdicts: ["approve"], maintainerEdits: false } },
  { maintainerCanModify: undefined },
].map((change) => JSON.parse(JSON.stringify({ ...base, ...change })));

const review = (login, reviewState, createdAt, id = "c") => ({
  id: `${id}${createdAt}`,
  author: login === null ? null : { login },
  reviewState,
  createdAt,
});
const EARLY = "2026-12-20T10:00:00.000Z";
const MIDDLE = "2026-12-21T10:00:00.000Z";
const LATE = "2026-12-22T10:00:00.000Z";
const commit = (committedDate) => ({ committedDate });
const activities = [
  { comments: [], commits: [] },
  { comments: [review("keeper", "APPROVED", MIDDLE)], commits: [commit(EARLY)] },
  { comments: [review("keeper", "approved", MIDDLE)], commits: [commit(LATE), commit(EARLY)] },
  {
    comments: [
      review("keeper", "approved", EARLY),
      review("keeper", "CHANGES_REQUESTED", MIDDLE),
    ],
    commits: [],
  },
  {
    comments: [
      review("keeper", "approved", LATE),
      review("keeper", "changes_requested", MIDDLE),
      review("keeper", null, LATE, "n"),
    ],
    commits: [],
  },
  {
    comments: [review("keeper", "approved", EARLY), review("keeper", "dismissed", LATE)],
    commits: [],
  },
  { comments: [review("oskar", "approved", LATE), review(null, "approved", LATE)], commits: [] },
  // The same instant written with another offset is not newer.
  {
    comments: [review("keeper", "approved", "2026-12-21T12:00:00+02:00")],
    commits: [commit(MIDDLE)],
  },
  { comments: [review("keeper", "approved", LATE)], commits: [], commentsTruncated: true },
];

const cases = [];
const add = (detail, activity) => {
  const outcomes = activity.commentsTruncated
    ? null
    : web.latestPullRequestReviewOutcomes(activity.comments, activity.commits);
  const review =
    outcomes === null
      ? null
      : web.resolvePullRequestViewerReview({
          viewer: detail.viewer,
          author: detail.author,
          state: detail.state,
          isDraft: detail.isDraft,
          canApprove:
            detail.capabilities.review.verdicts.includes("approve") &&
            detail.viewerPermissions.verdicts.includes("approve"),
          outcomes,
        });
  cases.push({ detail, activity, review, switch: web.canEditPullRequestMaintainerEdits(detail) });
};
for (const detail of details) add(detail, activities[0]);
for (const activity of activities.slice(1)) add(details[0], activity);

mkdirSync(new URL("expected", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/pull_head.json", import.meta.url),
  JSON.stringify(cases, null, 1) + "\n",
);
console.log(`${cases.length} cases`);
