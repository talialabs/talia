// Writes expected/pull_checks.json: what the web app's own code says at the top of a pull
// request's Summary tab of the reviews and the checks, for made-up pull requests. Needs
// `. scripts/upstream-env.sh`, then `node pull_checks.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const read = (path) =>
  execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { encoding: "utf8" });
const at = "apps/web/src/components/pullRequest";
const logic = read(`${at}/pullRequestDetail.logic.ts`);
const card = read(`${at}/PullRequestReadinessCard.tsx`);
const presentation = read(`${at}/pullRequestPresentation.tsx`);

const found = (source, pattern, name) => {
  const match = source.match(pattern);
  if (match === null) throw new Error(`not found: ${name}`);
  return match[1] ?? match[0];
};
const fn = (source, name) =>
  found(
    source,
    new RegExp(`^(?:export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"),
    name,
  ).replace(/^(?!export)/, "export ");
const between = (source, from, to) => {
  const start = source.indexOf(from);
  const end = source.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`not found: ${from} … ${to}`);
  return source.slice(start, end);
};

// The translation helpers as they read in English.
const stubs = `
const words = (value) =>
  value !== null && typeof value === "object" ? String(Object.values(value)[0]) : String(value);
const join = (strings, values) =>
  strings.reduce((all, one, index) => all + one + (index < values.length ? words(values[index]) : ""), "");
const tag = (first, ...values) =>
  Array.isArray(first) && first.raw
    ? join(first, values)
    : typeof first === "string"
      ? first
      : (strings, ...inner) => join(strings, inner);
const msg = tag;
const gt = tag;
const part = tag;
const plural = (values, forms) => {
  const count = Object.values(values)[0];
  return forms[\`=\${count}\`] ?? (count === 1 ? forms.one ?? forms.other : forms.other);
};
const resolve = (value) => value;
const CircleCheckIcon = 0, CircleXIcon = 0, CircleDotIcon = 0, OctagonXIcon = 0,
  CircleSlashIcon = 0, CircleDashedIcon = 0, Spinner = 0;
`;

const statuses = between(
  presentation,
  "const CHECK_STATUS_PRESENTATION = {",
  "function isWorkflowApprovalCheck",
);
const states = between(
  presentation,
  "const CHECKS_STATE_PRESENTATION = {",
  "export function pullRequestChecksStatePresentation",
);
const reviewBlock = between(card, "  const outcomeByLogin", "  // Conflicts: only an open");
const checksLabel = found(card, /label=\{\n(\s*checksStale && checksPresentation[\s\S]*?)\n\s*\}\n\s*meta=\{/, "label");
const checksMeta = found(card, /meta=\{\n(\s*checksStale \|\| detail\.checks\.length === 0[\s\S]*?)\n\s*\}\n\s*>/, "meta");
const panel = read(`${at}/PullRequestDetailPanel.tsx`);
const stateBlock = between(panel, "  const detailChecksState", "  const reviewOutcomes =");
const passedBlock = between(card, "  const passed = detail.checks", "  const checksPresentation");

const from = (path) => pathToFileURL(join(upstream, path)).href;
// The modules that are run where they lie have to have the web app's text.
execFileSync("git", ["-C", upstream, "diff", "--quiet", "HEAD", WEB, "--",
  "packages/client-runtime/src/sourceControlClients.ts", "packages/shared/src/String.ts",
  "packages/source-control-definitions", "packages/source-control-*/src/shared"]);
const value = (name) =>
  found(logic, new RegExp(`^(?:export )?const ${name}\\b[^\\n]*;\\n`, "m"), name);

const dir = mkdtempSync(join(tmpdir(), "pull-checks-"));
try {
  writeFileSync(
    join(dir, "web.ts"),
    `${stubs}
import { sourceControlClients } from "${from("packages/client-runtime/src/sourceControlClients.ts")}";
import { graphemeCutIndex, trimCutPrefix } from "${from("packages/shared/src/String.ts")}";
const readableBody = () => null;
const reviewThreadContext = () => null;
const pullRequestContextComment = () => null;
${value("FINDING_BODY_MAX_LENGTH")}
${["bounded", "boundedField", "terminologyForUrl", "checkoutInstruction", "handoffPreamble",
  "buildFixFindingHandoff"].map((name) => fn(logic, name)).join("\n")}
${statuses}
${states}
${["pullRequestReviewOutcome", "instant", "newestPullRequestCommitAt", "isPullRequestVerdictStale",
  "latestPullRequestReviewOutcomes"].map((name) => fn(logic, name)).join("\n")}
${["isWorkflowApprovalCheck", "pullRequestCheckStatusLabel", "pullRequestChecksStatePresentation",
  "pullRequestChecksState", "summarizePullRequestChecks"]
    .map((name) => fn(presentation, name)).join("\n")}
${fn(card, "reviewerKey")}
${fn(card, "checkDuration")}
export function reviews(detail, activityPending) {
  const reviewOutcomes = latestPullRequestReviewOutcomes(detail.comments, detail.commits);
${reviewBlock}
  return {
    label: reviewLabel,
    meta: reviewMeta,
    people: reviewerEntries.map((entry) => [
      entry.actor?.login ?? "ghost",
      entry.outcome === null
        ? "Pending"
        : entry.stale
          ? STALE[entry.outcome]
          : LABEL[entry.outcome],
    ]),
  };
}
const LABEL = { approved: "Approved", "changes-requested": "Changes requested" };
const STALE = {
  approved: "Approved earlier changes",
  "changes-requested": "Changes requested earlier changes",
};
export function row(detail, sharedSummary) {
${stateBlock}
  const checksSummary = checksStale
    ? checksState === null
      ? gt\`No checks reported\`
      : pullRequestChecksStatePresentation(checksState, resolve).label
    : summarizePullRequestChecks(detail.checks, resolve);
${passedBlock}
  const checksPresentation = checksState
    ? pullRequestChecksStatePresentation(checksState, resolve)
    : null;
  return {
    label: ${checksLabel},
    meta: ${checksMeta},
    stale: checksStale,
  };
}
export function runWords(check) {
  const duration = checkDuration(check, resolve);
  return duration && check.status !== "pending" && check.status !== "skipped"
    ? duration
    : pullRequestCheckStatusLabel(check, resolve);
}
`,
  );
  const web = await import(pathToFileURL(join(dir, "web.ts")).href);

  const run = (status, extra = {}) => ({ name: "build", status, url: null, ...extra });
  const times = (seconds) => ({
    startedAt: "2026-01-01T00:00:00Z",
    completedAt: new Date(Date.parse("2026-01-01T00:00:00Z") + seconds * 1000).toISOString(),
  });
  const workflow = "https://example.invalid/o/r/actions/runs/12/job/3";
  const runs = [
    run("success", times(3)), run("failure", times(252)), run("success", times(3900)),
    run("success", times(2.5)), run("success", times(59.4)), run("success", times(-5)),
    run("success"), run("pending", times(8)), run("skipped", times(8)), run("neutral"),
    run("cancelled", times(60)), run("failure"),
    run("action-required"), run("action-required", { url: workflow }),
    run("success", { startedAt: "2026-01-01T00:00:00Z" }),
  ].map((check) => ({ check, words: web.runWords(check) }));

  const lists = [
    [], ["success", "success"], ["success", "skipped", "neutral"], ["skipped"], ["neutral", "skipped"],
    ["failure", "success"], ["cancelled", "pending"], ["pending", "success"],
    ["action-required", "success"], ["action-required", "failure"],
    Array.from({ length: 1234 }, () => "success"),
  ].map((list) => list.map((status, n) => ({ name: `run ${n}`, status, url: null })));
  const rows = [];
  for (const checks of lists) {
    for (const listed of [null, "passing", "failing", "pending"]) {
      const sharedSummary = listed === null ? {} : { checksState: listed };
      rows.push({ checks, listed, shown: web.row({ checks }, sharedSummary) });
    }
  }

  const comment = (login, reviewState, createdAt) => ({
    id: `${login}-${createdAt}`,
    author: login === null ? null : { login },
    reviewState,
    createdAt,
  });
  const commit = (committedDate) => ({ committedDate });
  const day = (n) => `2026-01-0${n}T00:00:00Z`;
  const cases = [
    [[], [], [], null],
    [["mira"], [], [], null],
    [["mira", "Juno"], [comment("juno", "APPROVED", day(2))], [commit(day(1))], null],
    [["mira"], [comment("juno", "approved", day(2)), comment("ada", "approved", day(3))], [], null],
    [[], [comment("juno", "changes_requested", day(2)), comment("ada", "approved", day(3))], [], null],
    [[], [comment("juno", "CHANGES_REQUESTED", day(3)), comment("ada", "changes-requested", day(3))], [], null],
    [["juno"], [comment("juno", "approved", day(1))], [commit(day(2))], null],
    [["juno"], [comment("juno", "changes-requested", day(3)), comment("juno", "approved", day(2))], [], null],
    [["juno"], [comment("juno", "approved", day(2)), comment("juno", "dismissed", day(3))], [], null],
    [["juno"], [comment("juno", "commented", day(2))], [], null],
    [[], [comment(null, "approved", day(2)), comment(null, "approved", day(3))], [], null],
    [["mira"], [comment("juno", "approved", day(2))], [], "review-required"],
    [["mira"], [comment("juno", "changes-requested", day(2))], [], "review-required"],
    [["mira"], [], [], "review-required"],
    [["mira"], [comment("juno", "approved", "2026-01-02T01:00:00+02:00")], [commit(day(2))], "approved"],
  ];
  const reviews = cases.map(([asked, comments, commits, reviewDecision]) => {
    const reviewers = asked.map((login) => ({ login }));
    const detail = { reviewDecision };
    return {
      detail,
      activity: { reviewers, comments, commits },
      shown: web.reviews({ ...detail, reviewers, comments, commits }, false),
    };
  });

  const urls = [
    "https://github.com/harbour/lighthouse/pull/12",
    "https://gitlab.com/harbour/lighthouse/-/merge_requests/12",
  ];
  const fixed = [
    { name: "build", status: "failure", url: null },
    { name: "  e2e \n shard  ", status: "cancelled", url: null, description: "Stopped  by\n someone" },
    { name: "x".repeat(1200), status: "failure", url: null, description: "" },
  ];
  const fixes = urls.flatMap((url) =>
    fixed.map((check) => ({
      url,
      check,
      prompt: web.buildFixFindingHandoff({
        url, inThisThread: true, finding: { kind: "check", check },
      }).prompt,
    })),
  );

  mkdirSync(join(import.meta.dirname, "expected"), { recursive: true });
  writeFileSync(
    join(import.meta.dirname, "expected/pull_checks.json"),
    `${JSON.stringify({ reviews, runs, fixes, rows })}\n`,
  );
  console.log(reviews.length, runs.length, fixes.length, rows.length);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
