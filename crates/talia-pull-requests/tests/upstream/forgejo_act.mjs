// What a person does on a Forgejo server: what `pullRequests.*` then asks the
// API, with which body, and what it answers. Projects and answers are invented.

import { writeExpected } from "./lib.mjs";
import { BASE, FOUR, HEAD, REPO, THREE, author, me, pull, reference, repository, serve } from "./forgejo.mjs";

const all = { ...repository, allow_rebase_update: true };
/** Answers replaced by `method path` (without the query), the rest as recorded for the pages. */
const over = (answers) => (method, path) => answers[`${method} ${path.split("?")[0]}`];
const repo = (change) => ({ [`GET ${REPO}`]: { body: { ...repository, ...change } } });
const four = (change) => ({ [`GET ${REPO}/pulls/4`]: { body: { ...FOUR, ...change } } });
const mine = four({ user: me });
const reader = repo({ permissions: { push: false, admin: false } });
const on = (name, method, extra, answers) => ({ name, method, input: { ...reference, ...extra }, answers });
const act = (name, action, extra, answers) => on(name, "runAction", { action, ...extra }, answers);
const refused = (status, message) => ({ status, body: { message } });
const note = (position) => ({ path: "src/new.ts", oldPath: "src/old.ts", body: "Here.", position });

const titled = (title, draft) => ({ body: pull(4, { title, ...(draft === undefined ? {} : { draft }) }) });

const CASES = [
  on("a comment", "comment", { body: "Well done." }),
  on("an empty comment", "comment", { body: "  " }),
  on("a comment on a locked one by a reader", "comment", { body: "Still?" }, { ...four({ is_locked: true }), ...reader }),
  on("a comment on an archived repository", "comment", { body: "Still?" }, repo({ archived: true })),
  on("a comment the server refuses", "comment", { body: "Well done." }, { [`POST ${REPO}/issues/4/comments`]: refused(422, "broken") }),
  on("a comment rewritten", "updateComment", { commentId: "11", kind: "issue", body: "Better." }),
  on("a title and a body", "update", { title: "New title", body: "New body." }),
  on("nothing changed", "update", {}),
  on("an approval", "submitReview", { verdict: "approve", body: "", comments: [], expectedHeadSha: HEAD }),
  on("changes asked with lines", "submitReview", {
    verdict: "request-changes",
    body: "Not yet.",
    comments: [note({ kind: "added", newLine: 3 }), note({ kind: "deleted", oldLine: 4 }), note({ kind: "context", side: "left", oldLine: 5, newLine: 6 }), note({ kind: "context", side: "right", oldLine: 5, newLine: 6 })],
  }),
  on("a review of a head that moved", "submitReview", { verdict: "approve", body: "", comments: [], expectedHeadSha: "d".repeat(40) }),
  on("approving one's own", "submitReview", { verdict: "approve", body: "", comments: [] }, mine),
  on("commenting on one's own", "submitReview", { verdict: "comment", body: "Note to self.", comments: [] }, mine),
  on("a review with nothing in it", "submitReview", { verdict: "comment", body: " ", comments: [] }),
  act("a merge", "merge", { expectedHeadSha: HEAD }),
  act("a squash that deletes the branch", "merge", { mergeMethod: "squash", expectedHeadSha: HEAD }, repo({ default_delete_branch_after_merge: true })),
  act("a fast-forward", "merge", { mergeMethod: "fast-forward" }),
  act("a merge of a head that moved", "merge", { expectedHeadSha: "d".repeat(40) }),
  act("a merge the server refuses", "merge", { expectedHeadSha: HEAD }, { [`POST ${REPO}/pulls/4/merge`]: refused(405, "Please try again later") }),
  act("a merge without write access", "merge", {}, reader),
  act("auto-merge armed", "enable-auto-merge", { mergeMethod: "rebase", expectedHeadSha: HEAD }),
  act("auto-merge cancelled", "disable-auto-merge"),
  act("returned to a draft", "draft", {}, { [`PATCH ${REPO}/pulls/4`]: titled("WIP: Change 4") }),
  act("already a draft", "draft", {}, four({ title: "[WIP] Change 4" })),
  act("a server that ignores the prefix", "draft", {}, { [`PATCH ${REPO}/pulls/4`]: titled("WIP: Change 4", false) }),
  act("a title too long to prefix", "draft", {}, four({ title: "x".repeat(253) })),
  act("marked ready", "ready", {}, { ...four({ title: "WIP: Change 4" }), [`PATCH ${REPO}/pulls/4`]: titled("Change 4") }),
  act("a draft by a prefix unknown here", "ready", {}, four({ draft: true })),
  act("a title that is only the prefix", "ready", {}, four({ title: "WIP:" })),
  act("closed", "close", {}, { [`PATCH ${REPO}/pulls/4`]: { body: { ...FOUR, state: "closed" } } }),
  act("reopened", "reopen", {}, { [`PATCH ${REPO}/pulls/4`]: { body: FOUR } }),
  act("closed by its author without write access", "close", {}, { ...mine, ...reader, [`PATCH ${REPO}/pulls/4`]: { body: { ...FOUR, state: "closed" } } }),
  act("closed by a stranger", "close", {}, reader),
  act("its branch updated", "update-branch", { updateMethod: "rebase" }, repo({ allow_rebase_update: true })),
  act("its branch merged into", "update-branch", {}),
  act("a rebase the repository forbids", "update-branch", { updateMethod: "rebase" }),
  act("a revert", "revert"),
  act("a strategy nobody has", "merge", { mergeMethod: "octopus" }),
  on("a reaction", "setReaction", { content: "heart", reacted: true }),
  on("a reaction taken off a comment", "setReaction", { content: "thumbs-up", reacted: false, subjectId: "11" }),
  on("a reaction on a review", "setReaction", { content: "rocket", reacted: true, subjectId: "review:7" }, { [`GET ${REPO}/pulls/4/reviews/7`]: { body: { id: 7, body: "Fine", user: author, state: "COMMENT", submitted_at: "2026-01-01T12:00:03Z", html_url: "https://forgejo.example.test/acme/app/pulls/4#issuecomment-13", comments_count: 0 } } }),
  on("a reply", "replyToThread", { threadId: "1", body: "Yes." }),
  on("a thread resolved", "setThreadResolution", { threadId: "1", resolved: true }),
  on("who may review", "reviewerCandidates", { query: "" }, { [`GET ${REPO}/assignees`]: { body: [author, me, { login: "third", full_name: "Third", avatar_url: "" }] } }),
  on("who may review, for a reader", "reviewerCandidates", { query: "" }, reader),
  on("a review asked for", "requestReviewers", { reviewers: [{ id: "third", kind: "user" }], requested: true }),
  on("a review request taken back", "requestReviewers", { reviewers: [{ id: "octo", kind: "user" }], requested: false }),
  on("what may be done, by a writer", "detail", {}, repo({ allow_rebase_update: true })),
  on("what may be done, by the author", "detail", {}, { ...mine, ...reader }),
  on("what may be done, by a reader", "detail", {}, reader),
  on("what may be done, archived", "detail", {}, repo({ archived: true })),
];

const recorded = [];
for (const { answers = {}, ...test } of CASES) {
  const upstream = serve({ change: over(answers) });
  const said = await upstream.call((pullRequests) => pullRequests[test.method](test.input));
  if (said.error) delete said.error.cause;
  recorded.push({ ...test, answer: said, asked: upstream.taken() });
  console.log(test.name, said.error ? JSON.stringify(said.error).slice(0, 220) : "ok");
  await upstream.dispose();
}
writeExpected("forgejo_act", recorded);
