// Writes expected/pull_timeline.json: what the web app's own code does with made-up activity of a
// pull request: the rows of its timeline, which verdicts are older than the newest commit, and
// how a body reads.
// Needs `. scripts/upstream-env.sh`, then `node pull_timeline.mjs`.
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

const logic = read("apps/web/src/components/pullRequest/pullRequestDetail.logic.ts");
// The file imports much that needs a build; the parts the timeline uses stand alone.
const part = (start) => {
  const from = logic.indexOf(start);
  if (from < 0) throw new Error(`not found: ${start}`);
  if (start.startsWith("const ")) return logic.slice(from, logic.indexOf("\n", from) + 1);
  return logic.slice(from, logic.indexOf("\n}\n", from) + 3);
};
const source = [
  read("packages/client-runtime/src/timeOrder.ts"),
  ...[
    "export function pullRequestReviewOutcome(",
    "function instant(",
    "export function newestPullRequestCommitAt(",
    "export function isPullRequestVerdictStale(",
    "export function trimCommentBody(",
    "export function visibleBody(",
    "export function pullRequestBodyPreview(",
    "const REVIEW_THREAD_WINDOW_MS",
    "export function buildPullRequestRail(",
  ].map(part),
].join("\n");
const folder = mkdtempSync(join(tmpdir(), "pull-timeline-"));
writeFileSync(join(folder, "rail.ts"), source);
const web = await import(join(folder, "rail.ts"));
rmSync(folder, { recursive: true });

let seed = 11;
const random = (below) => {
  seed = (seed * 48271) % 2147483647;
  return seed % below;
};
const pick = (list) => list[random(list.length)];
const many = (most, make) => Array.from({ length: random(most + 1) }, (_, index) => make(index));

// Few instants, close together, so that ties and the windows are met.
const when = () => {
  const at = new Date(Date.UTC(2026, 0, 1) + random(12) * 30_000 + pick([0, 0, 1000, 4000]));
  return at.toISOString().replace(".000Z", "Z");
};
const who = () => pick([{ login: "Bea" }, { login: "bea" }, { login: "cal" }, null]);

const rails = Array.from({ length: 200 }, () => {
  const detail = {
    createdAt: when(),
    author: who(),
    mergedAt: pick([null, null, when()]),
    closedAt: pick([null, null, when()]),
    commits: many(4, (index) => ({
      oid: `c${index}`,
      messageHeadline: "Words",
      committedDate: when(),
    })),
    comments: many(5, (index) => ({
      id: `m${index}`,
      author: who(),
      body: "Words",
      createdAt: when(),
      url: null,
      reviewState: pick([null, "APPROVED", "changes_requested", "dismissed", "commented"]),
    })),
    reviewThreads: many(4, (index) => ({
      id: `t${index}`,
      path: `f${index}.rs`,
      line: 3,
      isResolved: random(2) === 0,
      comments: many(2, () => ({ author: who(), body: "Here", createdAt: when() })),
    })),
    reviewRequests: many(4, () => ({
      actor: who(),
      reviewer: pick([{ login: "Bea" }, { login: "cal" }, { login: "keepers" }]),
      createdAt: when(),
    })),
  };
  const newest = web.newestPullRequestCommitAt(detail.commits);
  const stale = {};
  const rail = web.buildPullRequestRail(detail).map((entry) => {
    const said = { key: `${entry.kind}:${entry.id}`, at: entry.at };
    if (entry.kind === "opened") said.actor = entry.actor?.login ?? null;
    if (entry.kind === "review-request") {
      said.actor = entry.actor?.login ?? null;
      said.reviewers = entry.reviewers.map((one) => one.login);
      said.again = entry.again;
    }
    if (entry.kind === "review") {
      said.outcome = entry.outcome;
      said.threads = entry.threads.map((thread) => thread.path);
      stale[entry.id] = web.isPullRequestVerdictStale(entry.at, newest);
    }
    return said;
  });
  return { detail, rail, stale };
});

const PIECES = [
  "Looks good", " ", "\n", "\n\n", "\t", "<!-- bot: 1 -->", "<!--", "-->", "<details><summary>s</summary>",
  "</details>", "<br/>", "<b>", "> ", "> [!NOTE]", "[!WARNING]", "[link](https://example.invalid/a)",
  "![picture](p.png)", "# ", "- ", "* ", "**bold**", "`code`", "a < b", "é", "\u00a0", "\ufeff",
];
const bodies = Array.from({ length: 600 }, () => {
  const body = many(8, () => pick(PIECES)).join("");
  return { body, preview: web.pullRequestBodyPreview(body), visible: web.visibleBody(body) };
});

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/pull_timeline.json", import.meta.url),
  `${JSON.stringify({ rails, bodies })}\n`,
);
console.log(`${rails.length} rails, ${bodies.length} bodies`);
