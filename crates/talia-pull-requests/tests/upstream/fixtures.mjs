// An invented open pull request as `PullRequestCore` answers it.

export const user = (login, name = null) => ({ __typename: "User", login, avatarUrl: "", name });
export const run = (name, status, conclusion, over = {}) => ({
  __typename: "CheckRun",
  name,
  status,
  conclusion,
  startedAt: "2026-01-02T00:00:00Z",
  completedAt: conclusion === null ? null : "2026-01-02T00:05:00Z",
  detailsUrl: `https://github.com/Acme/App/actions/runs/11/job/${name.length}`,
  isRequired: false,
  checkSuite: { workflowRun: { event: "pull_request", runNumber: 3, workflow: { id: "W1", name: "CI" } } },
  ...over,
});

export const pull = (over = {}) => ({
  number: 7,
  title: "Add the thing",
  url: "https://github.com/Acme/App/pull/7",
  body: "Adds **the thing**.\n",
  state: "OPEN",
  isDraft: false,
  mergeable: "MERGEABLE",
  mergeStateStatus: "BLOCKED",
  reviewDecision: "REVIEW_REQUIRED",
  additions: 12,
  deletions: 3,
  changedFiles: 2,
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: "2026-01-02T03:04:05Z",
  mergedAt: null,
  mergeCommit: null,
  mergedBy: null,
  closedAt: null,
  headRefName: "feature/one",
  baseRefName: "main",
  headRefOid: "1111111111111111111111111111111111111111",
  isCrossRepository: false,
  maintainerCanModify: false,
  headRepositoryOwner: { __typename: "Organization", login: "Acme" },
  headRepository: { nameWithOwner: "Acme/App", viewerPermission: "ADMIN" },
  headRef: { id: "ref-1" },
  author: { __typename: "User", login: "author-one", avatarUrl: "https://example.test/a.png", id: "U1", name: "Author One" },
  autoMergeRequest: null,
  mergeQueueRemovals: { nodes: [] },
  isInMergeQueue: false,
  mergeQueueEntry: null,
  viewerCanUpdate: true,
  viewerDidAuthor: false,
  viewerCanUpdateBranch: true,
  reviewRequests: {
    nodes: [
      { requestedReviewer: { __typename: "User", login: "reviewer-one", name: "Reviewer One" } },
      { requestedReviewer: { __typename: "Bot", login: "helper-bot" } },
      { requestedReviewer: { __typename: "Team", slug: "core", combinedSlug: "acme/core", teamName: "Core", teamAvatarUrl: "https://example.test/t.png" } },
    ],
  },
  labels: { nodes: [{ name: "bug", color: "d73a4a", description: "Broken" }] },
  commits: {
    nodes: [
      {
        commit: {
          statusCheckRollup: {
            state: "FAILURE",
            contexts: {
              nodes: [
                run("build", "COMPLETED", "SUCCESS", { isRequired: true }),
                run("lint it", "IN_PROGRESS", null),
                run("tests", "COMPLETED", "FAILURE", { startedAt: "2026-01-01T00:00:00Z", completedAt: "2026-01-01T00:01:00Z" }),
                run("tests", "COMPLETED", "SUCCESS"),
                run("skipped one", "COMPLETED", "SKIPPED"),
                run("neutral one", "COMPLETED", "NEUTRAL"),
                run("stopped", "COMPLETED", "CANCELLED"),
                run("waits", "COMPLETED", "ACTION_REQUIRED"),
                {
                  __typename: "StatusContext",
                  context: "deploy/preview",
                  state: "PENDING",
                  targetUrl: "https://example.test/preview",
                  createdAt: "2026-01-02T00:00:00Z",
                  description: "Building",
                  isRequired: false,
                },
              ],
              pageInfo: { hasNextPage: false, endCursor: "c1" },
            },
          },
        },
      },
    ],
  },
  stack: null,
  baseRef: {
    compare: { behindBy: 2 },
    rules: {
      nodes: [{ type: "PULL_REQUEST", parameters: { __typename: "PullRequestParameters", allowedMergeMethods: ["SQUASH", "REBASE"] } }],
      pageInfo: { hasNextPage: false, endCursor: null },
    },
    refUpdateRule: { requiresLinearHistory: false },
  },
  ...over,
});

export const repository = (pullRequest) => ({
  mergeCommitAllowed: true,
  squashMergeAllowed: true,
  rebaseMergeAllowed: false,
  autoMergeAllowed: true,
  viewerPermission: "WRITE",
  pullRequest,
});

