// What `pullRequests.detail` asks GitHub and answers (`PullRequestService.detail`
// over the GitHub provider). The pull requests are invented.

import { pull, repository, user } from "./fixtures.mjs";
import { writeExpected } from "./lib.mjs";
import { graphql, named, project, serve } from "./service.mjs";

const projects = [project("app", "Acme/App")];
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
