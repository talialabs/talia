// What reading a pull request's conversation asks GitHub and answers
// (`pullRequests.activity` over the GitHub provider). Everything is invented.

import { writeExpected } from "./lib.mjs";
import { graphql, named, project, serve } from "./service.mjs";

const projects = [project("app", "Acme/App")];
const sha = (digit) => digit.repeat(40);
const at = (day) => `2026-01-0${day}T00:00:00Z`;
const page = (next = null) => ({ hasNextPage: next !== null, endCursor: next });

const person = (login, over = {}) => ({
  __typename: "User",
  login,
  avatarUrl: `https://example.test/${login}.png`,
  ...over,
});
const robot = { __typename: "Bot", login: "helper-bot", avatarUrl: "" };

const reaction = (content, total, logins, mine = false) => ({
  content,
  viewerHasReacted: mine,
  reactors: { totalCount: total, nodes: logins.map((login) => ({ __typename: "User", login })) },
});

const remark = (id, day, over = {}) => ({
  id,
  body: `Remark ${id}`,
  createdAt: at(day),
  lastEditedAt: null,
  url: `https://github.com/Acme/App/pull/7#issuecomment-${id}`,
  isMinimized: false,
  author: person("reviewer-one", { avatarUrl: "https://example.test/r1.png", name: "Reviewer One" }),
  ...over,
});
const review = (id, day, state, over = {}) => ({
  ...remark(id, day),
  createdAt: undefined,
  submittedAt: at(day),
  state,
  url: `https://github.com/Acme/App/pull/7#pullrequestreview-${id}`,
  ...over,
});

const commit = (digit, parents, authors) => ({
  commit: {
    id: `C_${digit}`,
    oid: sha(digit),
    messageHeadline: `Commit ${digit}`,
    committedDate: at(1),
    parents: { totalCount: parents },
    authors: { nodes: authors },
  },
});

const activityPage = (over = {}) => ({
  repository: {
    pullRequest: {
      author: person("author-one", { name: "Author One" }),
      commits: {
        nodes: [
          commit("1", 1, [{ name: "Author One", email: "one@example.test", user: { login: "author-one" } }]),
          commit("2", 2, [{ name: "", email: "two@example.test", user: null }]),
        ],
      },
      comments: {
        pageInfo: page(),
        nodes: [
          remark("IC_2", 3, { author: robot, lastEditedAt: at(4) }),
          remark("IC_1", 2),
          remark("IC_hidden", 2, { isMinimized: true }),
        ],
      },
      reviews: {
        pageInfo: page(),
        nodes: [
          review("R_approved", 5, "APPROVED", { body: "" }),
          review("R_bare", 4, "COMMENTED", { body: "  " }),
          review("R_dismissed", 4, "DISMISSED", { body: "<!-- note -->\n" }),
          review("R_hidden", 4, "APPROVED", { isMinimized: true }),
          review("R_pending", 4, "PENDING", { submittedAt: null }),
          review("R_words", 2, "COMMENTED", { author: null }),
        ],
      },
      ...over,
    },
  },
});

const stats = {
  nodes: [
    { __typename: "Commit", oid: sha("1"), additions: 4, deletions: 1, changedFilesIfAvailable: 2 },
    null,
  ],
};

const threadComment = (id, day, over = {}) => ({
  id,
  author: { __typename: "User", login: "reviewer-two", avatarUrl: "" },
  body: `Line ${id}`,
  createdAt: at(day),
  lastEditedAt: null,
  url: `https://github.com/Acme/App/pull/7#discussion_r${id}`,
  isMinimized: false,
  pullRequestReview: { url: "https://github.com/Acme/App/pull/7#pullrequestreview-1" },
  reactionGroups: [],
  ...over,
});
const HUNKS = {
  T_1: "@@ -1,3 +1,4 @@ fn main() {\n let a = 1;\n-let b = 2;\n+let b = 3;\n+let c = 4;\n\\ No newline at end of file",
  T_2: "@@ -7 +0,0 @@\n-gone\n",
  context: "@@ -10,3 +20,3 @@\n one\n\n three\n four",
  T_9: "+not a hunk",
};

const rollup = (state, total, runs, statuses = []) => ({
  state,
  contexts: {
    totalCount: total,
    checkRunCountsByState: runs.map(([state, count]) => ({ state, count })),
    statusContextCountsByState: statuses.map(([state, count]) => ({ state, count })),
  },
});

const asked = (day, requestedReviewer, actor = person("author-one")) => ({
  __typename: "ReviewRequestedEvent",
  createdAt: at(day),
  actor,
  requestedReviewer,
});

const thread = (id, comments, over = {}) => ({
  id,
  isResolved: false,
  isOutdated: false,
  path: "src/a.rs",
  line: 4,
  diffSide: "RIGHT",
  comments: { totalCount: comments.length, pageInfo: page(), nodes: comments },
  // The hunk the thread was written on, which GitHub cuts at the thread's line.
  firstComment: { nodes: comments.slice(0, 1).map(() => ({ diffHunk: HUNKS[id] ?? HUNKS.context })) },
  ...over,
});

const threads = (over = {}) => ({
  repository: {
    pullRequest: {
      reviewThreads: {
        totalCount: 4,
        pageInfo: page(),
        nodes: [
          thread("T_1", [
            threadComment("2", 3, {
              reactionGroups: [reaction("THUMBS_UP", 3, ["octo", "author-one"], true), reaction("EYES", 0, [])],
              lastEditedAt: at(4),
            }),
            threadComment("1", 2, { pullRequestReview: null }),
            threadComment("hidden", 2, { isMinimized: true }),
          ]),
          thread("T_2", [threadComment("3", 6)], { line: null, isOutdated: true, diffSide: "LEFT", isResolved: true }),
          thread("T_hidden", [threadComment("4", 2, { isMinimized: true })]),
          thread("T_nowhere", [threadComment("5", 2)], { path: "" }),
        ],
      },
      viewerCanUpdate: true,
      viewerDidAuthor: false,
      author: person("author-one"),
      reactionGroups: [reaction("HEART", 2, ["reviewer-one", "Octo"], true), reaction("UNKNOWN", 1, ["x"])],
      comments: {
        nodes: [
          {
            id: "IC_1",
            lastEditedAt: at(5),
            author: person("reviewer-one"),
            reactionGroups: [reaction("ROCKET", 1, ["author-one"])],
          },
          { id: "IC_2", lastEditedAt: null, author: robot, reactionGroups: [] },
        ],
      },
      reviews: {
        nodes: [{ id: "R_words", lastEditedAt: at(3), author: null, reactionGroups: [reaction("LAUGH", 1, [])] }],
      },
      reviewRequests: {
        nodes: [
          { requestedReviewer: { __typename: "User", login: "reviewer-three", name: "Reviewer Three", avatarUrl: "https://example.test/r3.png" } },
          { requestedReviewer: { __typename: "Team", combinedSlug: "Acme/core", teamName: "Core", teamAvatarUrl: null } },
          { requestedReviewer: { __typename: "Bot", login: "helper-bot", avatarUrl: "" } },
          { requestedReviewer: null },
        ],
      },
      latestReviews: {
        nodes: [
          { state: "APPROVED", isMinimized: false, author: person("reviewer-one") },
          { state: "APPROVED", isMinimized: true, author: person("reviewer-hidden") },
        ],
      },
      reviewDismissals: {
        pageInfo: page(),
        nodes: [{ __typename: "ReviewDismissedEvent", dismissalMessage: "No longer true.", review: { id: "R_dismissed" } }],
      },
      reviewRequestEvents: {
        nodes: [
          asked(4, { __typename: "User", login: "reviewer-three", name: "Reviewer Three", avatarUrl: "" }),
          asked(2, { __typename: "Team", combinedSlug: "Acme/core", teamName: "Core", teamAvatarUrl: null }, null),
          asked(3, { __typename: "Bot", login: "helper-bot", avatarUrl: "" }, person("reviewer-one", { avatarUrl: "" })),
          asked(3, { __typename: "User", login: "reviewer-four", name: null, avatarUrl: "https://example.test/r4.png" }, robot),
          asked(5, null),
        ],
      },
      commits: {
        nodes: [
          {
            commit: {
              statusCheckRollup: rollup("FAILURE", 7, [["SUCCESS", 3], ["NEUTRAL", 1], ["FAILURE", 2]], [["SUCCESS", 1], ["PENDING", 1]]),
              oid: sha("1"),
              messageHeadline: "Commit 1",
              committedDate: at(1),
              authors: { nodes: [{ name: "Author One", avatarUrl: "https://example.test/a.png", user: { login: "author-one" } }] },
            },
          },
          {
            commit: {
              statusCheckRollup: rollup("SUCCESS", 0, []),
              oid: sha("2"),
              messageHeadline: "Commit 2",
              committedDate: at(1),
              authors: { nodes: [{ name: "helper-bot", avatarUrl: "", user: null }] },
            },
          },
        ],
      },
      ...over,
    },
  },
  viewer: { login: "octo" },
});

const github =
  ({ replies = {} } = {}) =>
  (request) => {
    const name = named(request.body);
    const after = request.body?.variables?.after ?? request.body?.variables?.commentsAfter ?? null;
    const reply = replies[after === null ? name : `${name} ${after}`];
    if (reply !== undefined) return reply;
    if (name === "PullRequestActivity") return graphql(activityPage());
    if (name === "PullRequestCommitStats") return graphql(stats);
    if (name === "ReviewThreads") return graphql(threads());
    return { status: 404, body: { message: "Not Found" } };
  };

const refused = { body: { data: null, errors: [{ type: "FORBIDDEN", message: "Resource not accessible" }] } };

const cases = [
  ["a conversation", github()],
  [
    "one longer than a page",
    github({
      replies: {
        PullRequestActivity: graphql(
          activityPage({ comments: { pageInfo: page("c2"), nodes: [remark("IC_1", 2)] } }),
        ),
        "PullRequestActivity c2": graphql({
          repository: { pullRequest: { comments: { pageInfo: page(), nodes: [remark("IC_9", 9)] } } },
        }),
        ReviewThreads: graphql(
          threads({
            reviewThreads: {
              totalCount: 2,
              pageInfo: page("t2"),
              nodes: [
                thread("T_1", [threadComment("1", 2)], {
                  comments: { totalCount: 30, pageInfo: page("m2"), nodes: [threadComment("1", 2)] },
                }),
              ],
            },
            reviewDismissals: { pageInfo: page("d2"), nodes: [] },
          }),
        ),
        "ReviewThreadPages t2": graphql({
          viewer: { login: "octo" },
          repository: {
            pullRequest: {
              reviewThreads: { totalCount: 2, pageInfo: page(), nodes: [thread("T_9", [threadComment("9", 9)])] },
            },
          },
        }),
        "ReviewDismissals d2": graphql({
          repository: {
            pullRequest: {
              timelineItems: {
                pageInfo: page(),
                nodes: [{ __typename: "ReviewDismissedEvent", dismissalMessage: "Said later.", review: { id: "R_dismissed" } }],
              },
            },
          },
        }),
      },
    }),
  ],
  [
    "the requested reviewers may not be read",
    (request) =>
      named(request.body) === "ReviewThreads" && request.body.variables.requestedReviewers > 0
        ? {
            body: {
              data: null,
              errors: [
                {
                  type: "FORBIDDEN",
                  message: "Resource not accessible by integration",
                  path: ["repository", "pullRequest", "reviewRequestEvents", "nodes", 0, "requestedReviewer"],
                },
              ],
            },
          }
        : github()(request),
  ],
  ["the threads cannot be read", github({ replies: { ReviewThreads: refused, PullRequestCommitStats: refused } })],
  [
    "no such pull request",
    github({
      replies: {
        PullRequestActivity: graphql({ repository: { pullRequest: null } }),
        ReviewThreads: graphql({ repository: { pullRequest: null }, viewer: { login: "octo" } }),
      },
    }),
  ],
];

const recorded = [];
for (const [name, answer] of cases) {
  const input = { projectId: "app", repository: "Acme/App", number: 7 };
  const service = serve(answer, projects);
  const answered = await service.call((pullRequests) => pullRequests.activity(input));
  recorded.push({ name, input, exchanges: service.exchanges(), answer: answered });
  await service.dispose();
}

writeExpected("activity", JSON.parse(JSON.stringify(recorded, (key, value) => (key === "cause" ? undefined : value))));
