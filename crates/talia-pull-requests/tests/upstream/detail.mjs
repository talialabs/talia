// What `pullRequests.detail` asks GitHub and answers (`PullRequestService.detail`
// over the GitHub provider). The pull requests are invented.

import { writeExpected } from "./lib.mjs";
import { graphql, named, project, serve } from "./service.mjs";

const projects = [project("app", "Acme/App")];
const user = (login, name = null) => ({ __typename: "User", login, avatarUrl: "", name });
const run = (name, status, conclusion, over = {}) => ({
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

const pull = (over = {}) => ({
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

const repository = (pullRequest) => ({
  mergeCommitAllowed: true,
  squashMergeAllowed: true,
  rebaseMergeAllowed: false,
  autoMergeAllowed: true,
  viewerPermission: "WRITE",
  pullRequest,
});

const runs = (list) => ({ body: { total_count: list.length, workflow_runs: list } });
const workflow = (id, status, conclusion, over = {}) => ({
  id,
  name: `Workflow ${id}`,
  html_url: `https://github.com/Acme/App/actions/runs/${id}`,
  status,
  conclusion,
  head_sha: "1111111111111111111111111111111111111111",
  head_branch: "feature/one",
  head_repository: { owner: { login: "Acme" } },
  event: "pull_request",
  pull_requests: [{ number: 7 }],
  ...over,
});

const head = (number) => ({
  number,
  headRefOid: "1111111111111111111111111111111111111111",
  isCrossRepository: false,
  headRepositoryOwner: { __typename: "Organization", login: "acme" },
});
const heads = (nodes) =>
  graphql({ repository: { pullRequests: { pageInfo: { hasNextPage: false, endCursor: null }, nodes } } });

const github = (pullRequest, actions = () => runs([]), sharing = [head(7)]) => (request) => {
  if (named(request.body) === "PullRequestHeads") return heads(sharing);
  if (request.path === "/user") return { body: { id: 1, login: "octo" } };
  if (named(request.body) === "PullRequestCore") return graphql({ repository: repository(pullRequest) });
  if (request.path.includes("/actions/runs")) return actions(request.path);
  return { status: 404, body: { message: "Not Found" } };
};

const cases = [
  { name: "an open one with checks, reviewers and labels", github: github(pull()) },
  {
    name: "one with workflow runs that wait and run",
    github: github(pull({ reviewDecision: null, mergeable: "UNKNOWN", mergeStateStatus: "UNKNOWN", viewerDidAuthor: true }), (path) =>
      path.includes("status=action_required")
        ? runs([workflow(21, "completed", "action_required"), workflow(11, "completed", "action_required")])
        : runs([workflow(31, "queued", null), workflow(11, "in_progress", null), workflow(32, "completed", "success")]),
    ),
  },
  {
    name: "a waiting run on a head two pull requests share",
    github: github(
      pull(),
      (path) =>
        path.includes("status=action_required")
          ? runs([workflow(21, "completed", "action_required")])
          : runs([]),
      [head(7), head(8)],
    ),
  },
  {
    name: "workflow runs that cannot be read",
    github: github(pull(), () => ({ status: 403, body: { message: "Resource not accessible" } })),
  },
  {
    name: "a merged one by a bot",
    github: github(
      pull({
        state: "MERGED",
        mergedAt: "2026-01-03T00:00:00Z",
        closedAt: "2026-01-03T00:00:00Z",
        mergeCommit: { oid: "2222222222222222222222222222222222222222" },
        mergedBy: user("merger"),
        author: { __typename: "Bot", login: "helper-bot", avatarUrl: "" },
        mergeable: "UNKNOWN",
        headRef: null,
        baseRef: null,
        reviewRequests: { nodes: [] },
        labels: { nodes: [] },
        commits: { nodes: [{ commit: { statusCheckRollup: null } }] },
      }),
    ),
  },
  {
    name: "a draft from a fork that is queued to merge itself",
    github: github(
      pull({
        isDraft: true,
        isCrossRepository: true,
        maintainerCanModify: true,
        headRepositoryOwner: { __typename: "User", login: "fork-owner" },
        headRepository: { nameWithOwner: "fork-owner/App", viewerPermission: "READ" },
        autoMergeRequest: { mergeMethod: "SQUASH" },
        isInMergeQueue: true,
        mergeQueueEntry: { state: "QUEUED", position: 2 },
        mergeable: "CONFLICTING",
        commits: { nodes: [] },
      }),
    ),
  },
  { name: "no such pull request", github: github(null) },
];

const recorded = [];
for (const { name, github: answer } of cases) {
  const input = { projectId: "app", repository: "Acme/App", number: 7 };
  const service = serve(answer, projects);
  const answered = await service.call((pullRequests) => pullRequests.detail(input));
  recorded.push({ name, input, exchanges: service.exchanges(), answer: answered });
  await service.dispose();
}

const timeless = JSON.stringify(recorded, (key, value) => (key === "observedAt" ? 0 : key === "cause" ? undefined : value));
writeExpected("detail", JSON.parse(timeless));
