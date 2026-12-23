// Writes expected/pull_talk_order.json: in which order the web app's Summary tab shows a pull
// request's conversation, and which comment a link names. The arranging is the component's own
// code, run with its state stubbed.
// Needs `. scripts/upstream-env.sh`, then `node pull_talk_order.mjs`.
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
// A declaration ends at the first line that closes it and opens nothing further.
const between = (source, from, end = /\n\}\n/) => {
  const start = source.indexOf(from);
  if (start < 0) throw new Error(`no ${from}`);
  const found = end.exec(source.slice(start));
  return source.slice(start, start + found.index + found[0].length).replace(/^export /, "") + "\n";
};
const region = (source, from, to) => {
  const start = source.indexOf(from);
  const stop = source.indexOf(to, start);
  if (start < 0 || stop < 0) throw new Error(`no ${from} … ${to}`);
  return source.slice(start, stop);
};

const detail = read("apps/web/src/components/pullRequest/pullRequestDetail.logic.ts");
const tab = read("apps/web/src/components/pullRequest/PullRequestSummaryTab.tsx");
const anchors = read("packages/shared/src/pullRequestAnchor.ts").replace(/^import .*$/gm, "");
const contracts = read("packages/contracts/src/pullRequest.ts");

const functions = [
  "function instant(",
  "export function newestPullRequestCommitAt(",
  "export function isPullRequestVerdictStale(",
  "export function orderPullRequestComments<",
  "export function pullRequestReviewOutcome(",
  "export function latestPullRequestReviewOutcomes(",
  "export function pullRequestConversationSummary(",
  "export function pullRequestConversationItems(",
  "export function pullRequestConversationItemComments(",
  "export function isPullRequestCommentFinished(",
  "function isPullRequestVerdict(",
  "export function filterPullRequestConversationItems(",
  "export function pagePullRequestConversationItems(",
  "export function isPullRequestThreadOutdatedBotOnly(",
  "export function pullRequestOpenThreadReviewUrls(",
  "export function isPullRequestConversationItemQuiet(",
  "export function partitionPullRequestConversationItems(",
  "export function summarizePullRequestConversationFold(",
  "export function formatPullRequestConversationFoldLabel(",
];
const arranging = region(tab, "const items = pullRequestConversationItems(", "const showOldestCommentsButton");
const logic = [
  ...functions.map((name) => between(detail, name)),
  between(contracts, "export const pullRequestConversationThreads = (", /\];\n/),
  // The stubs of what a component gets from React and the message catalogue.
  "const msg = (_strings, value) => value;",
  "const part = (strings, ...values) => strings.reduce((all, one, at) => all + one + (values[at]?.count ?? ''), '');",
  "const plural = ({ count }, forms) => (count === 1 ? forms.one : forms.other);",
  "const mSource = (words) => words;",
  anchors,
  `export function arrange(detail, asked) {
    const commentFilter = { bots: asked.bots, resolved: asked.resolved };
    const linkedAnchor = asked.linked === null ? null
      : resolvePullRequestReviewAnchor(asked.linked, detail.comments, pullRequestConversationThreads(detail));
    const matchesLink = (url) => linkedAnchor !== null && pullRequestAnchorMatchesUrl(linkedAnchor, url);
    const itemMatchesLink = (item) => pullRequestConversationItemComments(item).some((comment) => matchesLink(comment.url));
    const shownConversations = asked.shown;
    const COMMENT_PAGE = 10;
    const FOLD_PAGE = 20;
    const viewKey = "view";
    const summaryViewByScopeKey = new Map();
    const states = [[asked.order, () => {}], [{ url: detail.url, count: asked.folded }, () => {}]];
    const useState = () => states.shift();
    ${arranging}
    const label = quietFoldSummary === null ? null : formatPullRequestConversationFoldLabel(quietFoldSummary);
    const counted = (list) => list.reduce((count, item) => count + pullRequestConversationItemComments(item).length, 0);
    return {
      pinned: conversation.changeRequests.map((entry) => ({ id: entry.comment.id, below: entry.openThreadCount, again: entry.reRequestedAt })),
      open: visibleOpenThreads.map((thread) => thread.id),
      recent: visiblePrimaryItems.map((item) => item.id),
      hidden: hiddenConversationCount,
      fold: quietFoldSummary === null ? null : {
        label, authors: quietFoldSummary.authors,
        shown: visibleQuietItems.map((item) => item.id), hidden: hiddenQuietCount,
      },
      primary: primaryConversationCount,
      unresolved: openThreads.length,
      loaded: counted(items),
      filteredOut: filteredOutCount,
    };
  }`,
].join("\n");
const folder = mkdtempSync(join(tmpdir(), "pull-talk-order-"));
writeFileSync(join(folder, "logic.ts"), logic);
const web = await import(join(folder, "logic.ts"));
rmSync(folder, { recursive: true });

// A seeded generator, so that the cases are the same each time.
let seed = 11;
const next = () => (seed = (seed * 48271) % 2147483647);
const pick = (list) => list[next() % list.length];
const chance = (percent) => next() % 100 < percent;

const at = (minute) => new Date(Date.UTC(2026, 2, 4, 0, minute)).toISOString();
const people = ["ada", "bea", "cid", "dora", "helper"];
const author = () => {
  if (chance(4)) return null;
  const login = pick(people);
  return login === "helper" ? { login, isBot: true } : { login };
};
const url = (kind, number) => `https://github.com/o/r/pull/7#${kind}${number}`;

function activity(size) {
  let number = 0;
  let clock = 0;
  const comments = [];
  const reviewThreads = [];
  const overviewThreads = [];
  const reviews = [];
  for (let one = 0; one < size; one += 1) {
    clock += 1 + (next() % 5);
    number += 1;
    const sort = next() % 10;
    if (sort < 4) {
      comments.push({ id: `c${number}`, kind: "issue-comment", author: author(), body: "words", createdAt: at(clock), reviewState: null, url: url("issuecomment-", number) });
    } else if (sort < 7) {
      const state = pick(["APPROVED", "CHANGES_REQUESTED", "COMMENTED", "DISMISSED", "changes-requested"]);
      const review = { id: `v${number}`, kind: "review", author: author(), body: "words", createdAt: at(clock), reviewState: state, url: url("pullrequestreview-", number) };
      comments.push(review);
      reviews.push(review);
    } else {
      const overview = chance(20);
      const inThread = [];
      const many = 1 + (next() % 3);
      for (let line = 0; line < many; line += 1) {
        number += 1;
        clock += 1;
        const comment = { id: `t${number}`, author: author(), body: "words", createdAt: at(clock), url: url("discussion_r", number) };
        if (reviews.length > 0 && chance(50)) comment.reviewUrl = pick(reviews).url;
        inThread.push(comment);
        if (chance(40)) comments.push({ ...comment, kind: "review-comment", path: "a.rs", reviewState: null });
      }
      const thread = { id: `h${number}`, path: overview ? null : "a.rs", line: overview ? null : 3, isResolved: chance(30), isOutdated: chance(25), comments: inThread };
      (overview ? overviewThreads : reviewThreads).push(thread);
    }
  }
  const commits = chance(70) ? [{ oid: "1", messageHeadline: "m", committedDate: at(next() % (clock + 30)) }] : [];
  const reviewRequests = [];
  for (let one = next() % 4; one > 0; one -= 1) {
    reviewRequests.push({ actor: null, reviewer: { login: pick(people).toUpperCase() }, createdAt: at(next() % (clock + 20)) });
  }
  reviewRequests.sort((left, right) => left.createdAt.localeCompare(right.createdAt));
  return { comments, reviewThreads, overviewThreads, commits, reviewRequests };
}

const arranged = [];
const sizes = [0, 1, 2, 4, 6, 9, 14, 22, 30, 45, 70];
for (let round = 0; round < 44; round += 1) {
  const given = activity(sizes[round % sizes.length]);
  const urls = [...given.comments, ...given.reviewThreads.flatMap((thread) => thread.comments)].map((one) => one.url);
  const asked = {
    bots: chance(35),
    resolved: chance(35),
    order: chance(65) ? "newest" : "oldest",
    shown: pick([10, 10, 20, 3]),
    folded: pick([20, 20, 2]),
    linked: urls.length > 0 && chance(45) ? pick(urls).split("#")[1] : null,
  };
  const view = { url: "https://github.com/o/r/pull/7", commentsTruncated: false, ...given };
  arranged.push({ activity: given, asked, out: web.arrange(view, asked) });
}

const addresses = [
  "https://github.com/o/r/pull/7#issuecomment-12",
  "https://github.com/o/r/pull/7#discussion_r5",
  "https://github.com/o/r/pull/7#r5",
  "https://github.com/o/r/pull/7#r5L3-R9",
  "https://github.com/o/r/pull/7#discussion-diff-8R2",
  "https://github.com/o/r/pull/7#discussion-diff-8",
  "https://github.com/o/r/pull/7#pullrequestreview-4",
  "https://github.com/o/r/pull/7#commitcomment-4",
  "https://github.com/o/r/pull/7#event-4",
  "https://github.com/o/r/pull/7#comment-4",
  "https://github.com/o/r/pull/7#ISSUECOMMENT-4",
  "https://github.com/o/r/pull/7#issuecomment%2D4",
  "https://github.com/o/r/pull/7#note_4",
  "https://gitlab.com/o/r/-/merge_requests/7#note_4",
  "https://github.com/o/r/pull/7#issuecomment-",
  "https://github.com/o/r/pull/7#issuecomment-4x",
  "https://github.com/o/r/pull/7#rabbit",
  "https://github.com/o/r/pull/7#diff-0123456789abcdef0123456789abcdefR3",
  "https://github.com/o/r/pull/7#top",
  "https://github.com/o/r/pull/7",
  "https://github.com/o/r/pull/7/files",
  "not an address",
];
const anchorsOut = addresses.map((address) => {
  const parsed = web.parsePullRequestAnchor(address);
  return { url: address, anchor: parsed?.kind === "timeline" ? parsed.anchor : null };
});
const matches = ["discussion_r5", "issuecomment-12", "r5L3"].flatMap((anchor) =>
  [null, "https://x/y#discussion_r5", "https://x/y#R5", "https://x/y#issuecomment-12", "https://x/y#issuecomment-121", "https://x/y"].map((address) => ({
    anchor,
    url: address,
    matches: web.pullRequestAnchorMatchesUrl(anchor, address),
  })),
);

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/pull_talk_order.json", import.meta.url), JSON.stringify({ arranged, anchors: anchorsOut, matches }) + "\n");
console.log("ok", arranged.length, anchorsOut.length, matches.length);
