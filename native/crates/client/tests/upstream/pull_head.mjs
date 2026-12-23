// Writes expected/pull_head.json: what the web app's own code says of made-up pull requests and
// their reviews: whether "Approve" stands at the top, and whether maintainer edits are offered; and
// expected/pull_findings.json: what "Fix findings" writes and attaches for the same.
// Needs `. scripts/upstream-env.sh`, then `node pull_head.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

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

// "Fix findings": the web app's own words and chips for made-up reviews. What a reader sees of a
// body and the fence language are recorded elsewhere, so they are plain here.
const upstream = process.env.TALIA_UPSTREAM;
const SOURCES = "packages/client-runtime/src/sourceControlClients.ts";
const STRINGS = "packages/shared/src/String.ts";
execFileSync("git", ["-C", upstream, "diff", "--quiet", "HEAD", WEB, "--", SOURCES, STRINGS,
  "packages/source-control-definitions", "packages/source-control-*/src/shared"]);
const at = (path) => pathToFileURL(join(upstream, path)).href;
const source = read(`${DIR}/pullRequestDetail.logic.ts`);
const constant = (name) => source.match(new RegExp(`^const ${name}\\b[^\\n]*;\\n`, "m"))[0];
const handoff = [
  `import { sourceControlClients } from "${at(SOURCES)}";`,
  `import { graphemeCutIndex, trimCutPrefix } from "${at(STRINGS)}";`,
  "const readableBody = (body) => body.trim() || null;",
  'const inferReviewCommentFenceLanguage = () => "x";',
  "const pullRequestContextComment = () => null;",
  constant("FINDING_LIMIT"),
  constant("FINDING_BODY_MAX_LENGTH"),
  ...[
    "bounded",
    "boundedField",
    "terminologyForUrl",
    "reviewThreadText",
    "reviewThreadLine",
    "reviewThreadContext",
    "checkoutInstruction",
  ].map((name) => cut(source, name)),
  `export ${cut(source, "buildFixFindingsHandoff")}`,
].join("\n");
const work = mkdtempSync(join(tmpdir(), "pull-findings-"));
writeFileSync(join(work, "handoff.ts"), handoff);
const { buildFixFindingsHandoff } = await import(join(work, "handoff.ts"));
rmSync(work, { recursive: true });

const said = (id, login, body, more = {}) => ({
  id,
  author: login === null ? null : { login },
  body,
  ...more,
});
const thread = (id, comments, more = {}) => ({
  id,
  path: "src/lamp/wick.rs",
  line: 7,
  side: "right",
  isResolved: false,
  comments,
  ...more,
});
const remark = (id, kind, body, path = null, login = "mira") => said(id, login, body, { kind, path });
const some = [
  thread("t1", [said("c1", "mira", "  The wick is\nshort. "), said("c2", null, "Agreed.")]),
  thread("t2", [said("c3", "oskar", "Gone.")], { line: null, path: "Makefile" }),
  thread("t3", [said("c4", "oskar", "Before.")], { side: "left", line: 1 }),
  thread("t4", [said("c5", "oskar", "Done with.")], { isResolved: true }),
  thread("t5", [said("c6", "oskar", "   ")]),
];
const remarks = [
  remark("c1", "review-comment", "held by a thread"),
  remark("c5", "review-comment", "held by a resolved one"),
  remark("r1", "review", "Look  at the\n\nglass."),
  remark("r2", "review-comment", "And here.", "src/a  b.rs", null),
  remark("r3", "issue-comment", "only talk"),
  remark("r4", "review", "  "),
];
const check = (name, status, description) => ({ name, status, description: description ?? null });
const many = (count, make) => Array.from({ length: count }, (_, n) => make(n));
const inputs = [
  {},
  { reviewThreads: some, comments: remarks },
  { reviewThreads: some, commentsTruncated: true, checks: [check("build", "failure", "no  oil")] },
  { comments: remarks, checks: [check("a", "cancelled"), check("b", "success")] },
  {
    reviewThreads: many(15, (n) => thread(`t${n}`, [said(`c${n}`, "mira", `Point ${n}`)])),
    comments: many(12, (n) => remark(`r${n}`, "review", `Remark ${n}`)),
    checks: many(3, (n) => check(`shard ${n}`, "failure")),
  },
  {
    reviewThreads: many(3, (n) => thread(`t${n}`, [said(`c${n}`, "mira", "y".repeat(1200))])),
    checks: many(25, (n) => check(`shard ${n}`, "failure")),
  },
  { url: "https://gitlab.com/harbour/lighthouse/-/merge_requests/12", commentsTruncated: true },
  { url: "https://git.example.invalid/a/b/pull-request/12", commentsTruncated: true },
];
const findings = [];
for (const change of inputs) {
  const input = {
    number: 12,
    title: "Keep  the lamp lit",
    url: "https://github.com/harbour/lighthouse/pull/12",
    headBranch: "lamp",
    baseBranch: "main",
    state: "open",
    isDraft: false,
    reviewThreads: [],
    comments: [],
    checks: [],
    commentsTruncated: false,
    ...change,
  };
  for (const inThisThread of [false, true]) {
    const task = buildFixFindingsHandoff({ ...input, inThisThread });
    findings.push({
      input,
      inThisThread,
      prompt: task.prompt,
      records: task.reviewComments.slice(1),
    });
  }
}
writeFileSync(
  new URL("expected/pull_findings.json", import.meta.url),
  JSON.stringify(findings) + "\n",
);
console.log(`${findings.length} findings`);
