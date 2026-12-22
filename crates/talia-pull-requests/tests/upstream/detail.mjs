// What `pullRequests.detail`, `checks` and `preview` ask GitHub and answer
// (`PullRequestService` over the GitHub provider). The pull requests are
// invented.

import { pull, repository, run, user } from "./fixtures.mjs";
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

// --- reads that take more than one request ---

const rollup = (nodes, next = null) => ({
  nodes: [
    {
      commit: {
        statusCheckRollup: {
          state: "FAILURE",
          contexts: { nodes, pageInfo: { hasNextPage: next !== null, endCursor: next } },
        },
      },
    },
  ],
});
const checkPage = (nodes, next = null, sha = "1111111111111111111111111111111111111111") =>
  graphql({ repository: { pullRequest: { headRefOid: sha, commits: rollup(nodes, next) } } });

const longChecks = (pages) => (request) => {
  if (named(request.body) === "PullRequestCheckContexts") return pages[request.body.variables.after];
  return github(pull({ commits: rollup([run("first", "COMPLETED", "SUCCESS")], "p2") }))(request);
};

const refusal = (path, message = "Resource not accessible by integration") => ({ type: "FORBIDDEN", path, message });
const contextsPath = ["repository", "pullRequest", "commits", "nodes", 0, "commit", "statusCheckRollup", "contexts"];
const reviewerPath = ["repository", "pullRequest", "reviewRequests", "nodes", 1, "requestedReviewer"];
const answered = (pullRequest, errors) => ({
  body: { data: { rateLimit: { cost: 1 }, repository: repository(pullRequest) }, errors },
});

/** Answers the core read by what it asked for. */
const core = (reply, rest = github(pull())) => (request) =>
  named(request.body) === "PullRequestCore" ? reply(request.body.variables) : rest(request);

const overall = pull({ commits: { nodes: [{ commit: { statusCheckRollup: { state: "SUCCESS" } } }] } });

const rules = (nodes, next = null) => ({
  nodes,
  pageInfo: { hasNextPage: next !== null, endCursor: next },
});
const only = (...methods) => ({
  type: "PULL_REQUEST",
  parameters: { __typename: "PullRequestParameters", allowedMergeMethods: methods },
});
const branchRules = (ref, after = null) => (request) => {
  if (named(request.body) === "PullRequestBaseMergeRules") {
    const variables = request.body.variables;
    const page = ref[`${variables.ref} ${variables.after}`];
    return graphql({
      repository: {
        mergeCommitAllowed: true,
        squashMergeAllowed: true,
        rebaseMergeAllowed: true,
        ref: page,
      },
    });
  }
  return github(after ?? pull({ stack: { baseRefName: "release" } }))(request);
};
const landing = (page) => ({ refUpdateRule: { requiresLinearHistory: false }, rules: page });
const longRules = (next) =>
  pull({
    baseRef: {
      compare: { behindBy: 0 },
      refUpdateRule: { requiresLinearHistory: false },
      rules: rules([only("MERGE", "SQUASH", "REBASE")], next),
    },
  });

const cases = [
  {
    name: "checks past the first hundred",
    github: longChecks({
      p2: checkPage([run("second", "COMPLETED", "FAILURE")], "p3"),
      p3: checkPage([run("third", "IN_PROGRESS", null)]),
    }),
  },
  {
    name: "a page of checks that names itself the next",
    github: longChecks({ p2: checkPage([run("second", "COMPLETED", "FAILURE")], "p2") }),
  },
  {
    name: "a head that moves while its checks are read",
    github: longChecks({ p2: checkPage([], null, "3333333333333333333333333333333333333333") }),
  },
  {
    name: "a requested team the login cannot see",
    github: core((variables) =>
      variables.requestedReviewers > 0
        ? answered(pull(), [refusal(reviewerPath, "Resource not accessible")])
        : graphql({ repository: repository(pull({ reviewRequests: { nodes: [] } })) }),
    ),
  },
  {
    name: "checks the login cannot read",
    github: core((variables) =>
      variables.detailedChecks
        ? answered(overall, [refusal(contextsPath), refusal([...contextsPath, "nodes", 2])])
        : graphql({ repository: repository(overall) }),
    ),
  },
  {
    name: "neither the checks nor a requested team",
    github: core((variables) =>
      variables.detailedChecks
        ? answered(overall, [refusal(contextsPath, "Resource not accessible by personal access token"), refusal(reviewerPath)])
        : graphql({ repository: repository(overall) }),
    ),
  },
  {
    name: "another refusal among the checks",
    github: core(() => answered(overall, [refusal(contextsPath, "Something else")])),
  },
  {
    name: "a head GitHub has no ref for",
    github: core(() =>
      answered(pull({ baseRef: { ...pull().baseRef, compare: null } }), [
        { type: "NOT_FOUND", path: ["repository", "pullRequest", "baseRef", "compare"], message: "Could not resolve" },
      ]),
    ),
  },
  {
    name: "a stack that lands on another branch",
    github: branchRules({
      "refs/heads/release null": landing(rules([only("MERGE", "SQUASH")], "r2")),
      "refs/heads/release r2": landing(rules([{ type: "REQUIRED_LINEAR_HISTORY", parameters: null }])),
    }),
  },
  {
    name: "rules past the first hundred",
    github: branchRules({ "refs/heads/main r2": landing(rules([only("REBASE")])) }, longRules("r2")),
  },
  {
    name: "rules whose cursor repeats",
    github: branchRules({ "refs/heads/main r2": landing(rules([], "r2")) }, longRules("r2")),
  },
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
  { name: "its checks alone", method: "checks", github: github(pull()) },
  {
    name: "the checks of one with runs that wait",
    method: "checks",
    github: github(pull(), (path) =>
      path.includes("status=action_required")
        ? runs([workflow(21, "completed", "action_required")])
        : runs([workflow(31, "queued", null)]),
    ),
  },
  { name: "the checks of none", method: "checks", github: github(null) },
  {
    name: "a preview",
    method: "preview",
    github: () =>
      graphql({
        repository: {
          pullRequest: {
            number: 7,
            title: "Add the thing",
            url: "https://github.com/Acme/App/pull/7",
            state: "MERGED",
            isDraft: false,
            createdAt: "2026-01-01T00:00:00Z",
            author: { __typename: "User", login: "author-one", avatarUrl: "https://example.test/a.png", name: "Author One" },
          },
        },
      }),
  },
  { name: "a preview of none", method: "preview", github: () => graphql({ repository: { pullRequest: null } }) },
];

const recorded = [];
for (const { name, method = "detail", github: answer } of cases) {
  const input = { projectId: "app", repository: "Acme/App", number: 7 };
  const service = serve(answer, projects);
  const answered = await service.call((pullRequests) => pullRequests[method](input));
  recorded.push({ name, method, input, exchanges: service.exchanges(), answer: answered });
  await service.dispose();
}

const timeless = JSON.stringify(recorded, (key, value) => (key === "observedAt" ? 0 : key === "cause" ? undefined : value));
writeExpected("detail", JSON.parse(timeless));
