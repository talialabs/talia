// What the conversation's writes, labels and reviewers ask GitHub and answer
// (`PullRequestService` over the GitHub provider). Everything is invented.

import { writeExpected } from "./lib.mjs";
import { graphql, named, project, serve } from "./service.mjs";

const projects = [project("app", "Acme/App")];
const page = (more = false) => ({ hasNextPage: more, endCursor: more ? "next" : null });

const access = ({ permission = "WRITE", authored = false } = {}) => ({
  repository: {
    mergeCommitAllowed: true,
    squashMergeAllowed: true,
    rebaseMergeAllowed: true,
    autoMergeAllowed: true,
    viewerPermission: permission,
    pullRequest: {
      viewerCanUpdate: true,
      viewerDidAuthor: authored,
      headRepository: { nameWithOwner: "Acme/App", viewerPermission: permission },
    },
  },
});

const subject = (of = "PR_7") => ({
  repository: { pullRequest: { id: "PR_7" } },
  node: { __typename: "PullRequestReviewThread", id: "T_1", threadPullRequest: { id: of } },
});
const commentSubject = {
  repository: { pullRequest: { id: "PR_7" } },
  node: { __typename: "IssueComment", id: "IC_1", pullRequest: { id: "PR_7" } },
};

const mutations = {
  AddReviewThreadReply: "addPullRequestReviewThreadReply",
  ResolveReviewThread: "resolveReviewThread",
  UnresolveReviewThread: "unresolveReviewThread",
  AddReaction: "addReaction",
  RemoveReaction: "removeReaction",
  UpdateIssueComment: "updateIssueComment",
  UpdateReviewComment: "updatePullRequestReviewComment",
};

const labels = {
  repository: {
    labels: {
      pageInfo: page(true),
      nodes: [
        { name: "bug", color: "d73a4a", description: "Something is wrong" },
        { name: "docs", color: "0075ca", description: null },
      ],
    },
    pullRequest: { labels: { nodes: [{ name: "docs" }, { name: "gone" }] } },
  },
};

const reviewers = {
  repository: {
    pullRequest: {
      author: { __typename: "User", login: "author-one" },
      reviewRequests: {
        nodes: [
          {
            requestedReviewer: {
              __typename: "Team",
              slug: "core",
              combinedSlug: "Acme/core",
              teamName: "Core",
              teamAvatarUrl: null,
            },
          },
          { requestedReviewer: { __typename: "Bot", login: "helper-bot", avatarUrl: "https://example.test/h.png" } },
          {
            requestedReviewer: {
              __typename: "User",
              login: "asked",
              name: "Asked Already",
              avatarUrl: "https://example.test/k.png",
            },
          },
          { requestedReviewer: null },
        ],
      },
      suggestedReviewers: [
        { isAuthor: true, isCommenter: true, reviewer: { __typename: "User", login: "toucher", name: "Toucher", avatarUrl: "https://example.test/t.png" } },
        { isAuthor: false, isCommenter: true, reviewer: { __typename: "User", login: "reviewer-one", name: null, avatarUrl: "" } },
        { isAuthor: false, isCommenter: false, reviewer: { __typename: "User", login: "guessed", name: " ", avatarUrl: "" } },
        { isAuthor: true, isCommenter: false, reviewer: { __typename: "User", login: "asked", name: null, avatarUrl: "" } },
        { isAuthor: true, isCommenter: false, reviewer: { __typename: "User", login: "author-one", name: null, avatarUrl: "" } },
        null,
      ],
      requestEvents: {
        nodes: [
          [3, { __typename: "User", login: "asked" }],
          [2, { __typename: "User", login: "asked" }],
          [4, { __typename: "Team", slug: "core" }],
          [5, null],
        ].map(([day, requestedReviewer]) => ({
          __typename: "ReviewRequestedEvent",
          createdAt: `2026-01-0${day}T00:00:00Z`,
          requestedReviewer,
        })),
      },
    },
    assignableUsers: {
      pageInfo: page(),
      nodes: [
        { __typename: "User", login: "author-one", name: "Author One", avatarUrl: "https://example.test/a.png" },
        { __typename: "User", login: "asked", name: "Asked Already", avatarUrl: "https://example.test/k.png" },
        { __typename: "User", login: "reviewer-one", name: null, avatarUrl: "https://example.test/r.png" },
      ],
    },
  },
};

const github =
  ({ permission, authored, of = "PR_7", node } = {}) =>
  (request) => {
    const name = named(request.body);
    if (request.path.startsWith("/repos/")) return { body: {} };
    if (name === "ViewerPermissions") return graphql(access({ permission, authored }));
    if (name === "PullRequestSubject") return graphql(node ?? subject(of));
    if (name === "PullRequestNodeId") return graphql({ repository: { pullRequest: { id: "PR_7" } } });
    if (name === "LabelCandidates") return graphql(labels);
    if (name === "ReviewerCandidates") return graphql(reviewers);
    if (mutations[name] !== undefined) return graphql({ [mutations[name]]: null });
    return { status: 404, body: { message: "Not Found" } };
  };

const reader = github({ permission: "READ" });
const cases = [
  ["a reply", "replyToThread", { threadId: "T_1", body: "Done." }, github()],
  ["a reply to another pull request's thread", "replyToThread", { threadId: "T_1", body: "Done." }, github({ of: "PR_8" })],
  ["an empty reply", "replyToThread", { threadId: "T_1", body: " \n" }, github()],
  ["a thread resolved", "setThreadResolution", { threadId: "T_1", resolved: true }, github()],
  ["a thread opened again", "setThreadResolution", { threadId: "T_1", resolved: false }, github()],
  ["resolving without access", "setThreadResolution", { threadId: "T_1", resolved: true }, reader],
  [
    "the author resolves",
    "setThreadResolution",
    { threadId: "T_1", resolved: true },
    github({ permission: "READ", authored: true }),
  ],
  ["a reaction to the pull request", "setReaction", { content: "rocket", reacted: true }, github()],
  [
    "a reaction taken off a comment",
    "setReaction",
    { subjectId: "IC_1", content: "thumbs-down", reacted: false },
    github({ node: commentSubject }),
  ],
  [
    "a comment rewritten",
    "updateComment",
    { commentId: "IC_1", kind: "issue-comment", body: "Better." },
    github({ node: commentSubject }),
  ],
  [
    "a line comment rewritten",
    "updateComment",
    { commentId: "IC_1", kind: "review-comment", body: "Better." },
    github({ node: commentSubject }),
  ],
  ["a comment emptied", "updateComment", { commentId: "IC_1", kind: "issue-comment", body: " " }, github()],
  ["the labels to choose from", "labelCandidates", {}, github()],
  ["labels without triage access", "labelCandidates", {}, reader],
  ["labels added", "setLabels", { labels: ["bug", "needs review"], applied: true }, github()],
  ["labels removed", "setLabels", { labels: ["bug", "needs/review"], applied: false }, github()],
  ["changing labels with triage access", "setLabels", { labels: ["bug"], applied: true }, github({ permission: "TRIAGE" })],
  ["who may review", "reviewerCandidates", {}, github()],
  ["who may review, searched", "reviewerCandidates", { query: "rev" }, github()],
  ["asking without write access", "reviewerCandidates", {}, reader],
  [
    "reviewers asked",
    "requestReviewers",
    { reviewers: [{ id: "reviewer-one", kind: "user" }, { id: "core", kind: "team" }], requested: true },
    github(),
  ],
  ["a request withdrawn", "requestReviewers", { reviewers: [{ id: "asked", kind: "user" }], requested: false }, github()],
];

const recorded = [];
for (const [name, method, over, answer] of cases) {
  const input = { projectId: "app", repository: "Acme/App", number: 7, ...over };
  const service = serve(answer, projects);
  const answered = await service.call((pullRequests) => pullRequests[method](input));
  recorded.push({ name, method, input, exchanges: service.exchanges(), answer: answered });
  await service.dispose();
}

writeExpected("talk", JSON.parse(JSON.stringify(recorded, (key, value) => (key === "cause" ? undefined : value))));
