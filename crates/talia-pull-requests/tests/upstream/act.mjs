// What acting on a pull request asks GitHub (`PullRequestService.runAction`,
// `comment`, `submitReview` and `update` over the GitHub provider). The pull
// request and the answers are invented.

import * as fixtures from "./fixtures.mjs";
import { writeExpected } from "./lib.mjs";
import { graphql, named, project, serve } from "./service.mjs";

const projects = [project("app", "Acme/App")];
const sha = "1111111111111111111111111111111111111111";

const state = (over = {}) => ({
  id: "PR_7",
  number: 7,
  state: "OPEN",
  isDraft: false,
  headRefOid: sha,
  headRefName: "feature/one",
  baseRefName: "main",
  mergeStateStatus: "CLEAN",
  isMergeQueueEnabled: false,
  isInMergeQueue: false,
  viewerCanUpdate: true,
  viewerDidAuthor: false,
  viewerCanUpdateBranch: true,
  headRef: { id: "ref-1" },
  headRepository: { nameWithOwner: "Acme/App", viewerPermission: "ADMIN" },
  stack: null,
  baseRef: {
    compare: { behindBy: 2 },
    rules: { nodes: [], pageInfo: { hasNextPage: false, endCursor: null } },
    refUpdateRule: null,
  },
  ...over,
});
const repository = (pull, over = {}) => ({
  mergeCommitAllowed: true,
  squashMergeAllowed: true,
  rebaseMergeAllowed: false,
  autoMergeAllowed: true,
  viewerPermission: "WRITE",
  pullRequest: pull,
  ...over,
});
const merged = {
  number: 7,
  title: "Add the thing",
  url: "https://github.com/Acme/App/pull/7",
  state: "MERGED",
  isDraft: false,
  mergeable: "UNKNOWN",
  reviewDecision: null,
  additions: 1,
  deletions: 1,
  changedFiles: 1,
  updatedAt: "2026-01-03T00:00:00Z",
  mergedAt: "2026-01-03T00:00:00Z",
  closedAt: "2026-01-03T00:00:00Z",
  headRefName: "feature/one",
  baseRefName: "main",
  author: null,
  latestReviews: { nodes: [] },
  commits: { nodes: [] },
  stack: null,
  stackEntry: null,
};

/** One answer after another, the last one for good. */
const inTurn = (...answers) => {
  let next = 0;
  return () => answers[Math.min(next++, answers.length - 1)];
};

/** GitHub for one case: what the pull request is, and what a mutation says. */
const github = ({ pull = {}, repo = {}, fail = {}, replies = {}, waiting = [], problems = [] } = {}) => (request) => {
  const reply = replies[named(request.body)];
  if (reply) return graphql(typeof reply === "function" ? reply() : reply);
  if (request.path.includes("status=action_required")) {
    const runs = typeof waiting === "function" ? waiting() : waiting;
    return { body: { total_count: runs.length, workflow_runs: runs } };
  }
  if (request.path === "/user") return { body: { id: 1, login: "octo" } };
  if (request.path.includes("/actions/runs")) return { body: { total_count: 0, workflow_runs: [] } };
  if (request.path.startsWith("/repos/")) return { status: 201, body: { id: 5, node_id: "C_5" } };
  const name = named(request.body);
  if (fail[name]) return { body: { data: null, errors: [{ type: "UNPROCESSABLE", message: fail[name] }] } };
  if (name === "ViewerPermissions" || name === "PullRequestViewerAccess" || name === "PullRequestActionState" || name === "ViewerAccess") {
    const answer = graphql({ repository: repository(state(pull), repo) });
    return problems.length && name === "PullRequestActionState" ? { body: { ...answer.body, errors: problems } } : answer;
  }
  if (name === "PullRequestCore") return graphql({ repository: fixtures.repository(fixtures.pull()) });
  if (request.path.includes("/actions/runs")) return { body: { total_count: 0, workflow_runs: [] } };
  if (name === "PullRequestSummaryWithStacks") return graphql({ _0_repository: { pullRequest: merged } });
  if (request.body?.query?.startsWith("mutation")) {
    return graphql({ [name[0].toLowerCase() + name.slice(1)]: null });
  }
  if (name === "PullRequestNodeId") return graphql({ repository: { pullRequest: { id: "PR_7" } } });
  return { status: 404, body: { message: "Not Found" } };
};

const action = (action, over = {}) => ["runAction", { action, ...over }];

/** How GitHub answers where it has no `refs/pull/7/head`. */
const noRef = { type: "NOT_FOUND", path: ["repository", "pullRequest", "baseRef", "compare"], message: "Could not resolve to a Ref with the name refs/pull/7/head." };
const uncompared = { baseRef: { compare: null, rules: { nodes: [], pageInfo: { hasNextPage: false, endCursor: null } }, refUpdateRule: null } };

/** A page of the rules of one branch. */
const rules = (nodes, endCursor = null) => ({ nodes, pageInfo: { hasNextPage: endCursor !== null, endCursor } });
const squashOnly = { type: "PULL_REQUEST", parameters: { __typename: "PullRequestParameters", allowedMergeMethods: ["SQUASH"] } };
const branchRules = (page) => ({ repository: { mergeCommitAllowed: true, squashMergeAllowed: true, rebaseMergeAllowed: false, ref: { refUpdateRule: null, rules: page } } });
/** A layer of a stack that lands on `main`, merged without it: no rules of its own base. */
const layer = { baseRefName: "feature/zero", stack: { baseRefName: "main" } };

const heads = { PullRequestHeads: { repository: { pullRequests: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [{ number: 7, headRefOid: sha, isCrossRepository: false, headRepositoryOwner: { __typename: "Organization", login: "Acme" } }] } } } };
const run = (id) => ({ id, name: "CI", html_url: `https://github.com/Acme/App/actions/runs/${id}`, status: "completed", conclusion: "action_required", head_sha: sha, head_branch: "feature/one", head_repository: { owner: { login: "Acme" } }, event: "pull_request", pull_requests: [{ number: 7 }] });
const core = (over) => ({ repository: fixtures.repository(fixtures.pull(over)) });

const cases = [
  ["merged by squash", action("merge", { mergeMethod: "squash" }), github()],
  ["merged with the method GitHub offers", action("merge"), github({ repo: { mergeCommitAllowed: false } })],
  ["merged at the head that was read", action("merge", { mergeMethod: "merge", expectedHeadSha: sha }), github()],
  ["a merge method the repository refuses", action("merge", { mergeMethod: "rebase" }), github()],
  ["auto-merge on one that still waits", action("enable-auto-merge", { mergeMethod: "merge" }), github({ pull: { mergeStateStatus: "BLOCKED" } })],
  ["merged into a queue", action("merge"), github({ pull: { isMergeQueueEnabled: true } })],
  ["auto-merge called off", action("disable-auto-merge"), github()],
  ["taken out of the queue", action("disable-auto-merge"), github({ pull: { isInMergeQueue: true } })],
  ["marked ready", action("ready"), github()],
  ["back to a draft", action("draft"), github()],
  ["closed", action("close"), github()],
  ["reopened", action("reopen"), github()],
  ["branch updated by rebase", action("update-branch", { updateMethod: "rebase" }), github()],
  ["reverted", action("revert"), github()],
  [
    "the merged branch deleted",
    action("delete-branch"),
    github({ replies: {
      PullRequestBranchToDelete: { repository: { pullRequest: { state: "MERGED", headRefName: "feature/one", baseRefName: "main", headRefOid: sha, headRepository: { id: "R_1" } } } },
      PullRequestSourceBranch: { node: { __typename: "Repository", ref: { target: { __typename: "Commit", oid: sha } }, defaultBranchRef: { name: "main" } } },
      DeletePullRequestBranch: { updateRefs: { clientMutationId: null } },
    } }),
  ],
  [
    "a branch that moved is kept",
    action("delete-branch"),
    github({ replies: {
      PullRequestBranchToDelete: { repository: { pullRequest: { state: "CLOSED", headRefName: "feature/one", baseRefName: "main", headRefOid: sha, headRepository: { id: "R_1" } } } },
      PullRequestSourceBranch: { node: { __typename: "Repository", ref: { target: { __typename: "Commit", oid: "3333333333333333333333333333333333333333" } }, defaultBranchRef: { name: "main" } } },
    } }),
  ],
  [
    "waiting workflows approved",
    action("approve-workflows"),
    github({
      replies: { PullRequestHeads: { repository: { pullRequests: { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [{ number: 7, headRefOid: sha, isCrossRepository: false, headRepositoryOwner: { __typename: "Organization", login: "Acme" } }] } } } },
      waiting: [{ id: 21, name: "CI", html_url: "https://github.com/Acme/App/actions/runs/21", status: "completed", conclusion: "action_required", head_sha: sha, head_branch: "feature/one", head_repository: { owner: { login: "Acme" } }, event: "pull_request", pull_requests: [{ number: 7 }] }],
    }),
  ],
  [
    "workflows are not approved once the head has moved",
    action("approve-workflows"),
    github({
      replies: { ...heads, PullRequestCore: inTurn(core(), core(), core({ headRefOid: "2222222222222222222222222222222222222222" })) },
      waiting: [run(21), run(22)],
    }),
  ],
  [
    "a run that stopped waiting is left alone",
    action("approve-workflows"),
    github({ replies: heads, waiting: inTurn([run(21), run(22)], [run(21), run(22)], []) }),
  ],
  ["merged where GitHub has no ref for the head", action("merge", { mergeMethod: "squash", expectedHeadSha: sha }), github({ pull: uncompared, problems: [noRef] })],
  ["auto-merge where GitHub has no ref for the head", action("enable-auto-merge", { mergeMethod: "merge" }), github({ pull: { ...uncompared, mergeStateStatus: "BLOCKED" }, problems: [noRef] })],
  ["updated where GitHub has no ref for the head", action("update-branch"), github({ pull: uncompared, problems: [noRef] })],
  ["another problem beside the missing ref", action("merge"), github({ pull: uncompared, problems: [noRef, { type: "FORBIDDEN", path: ["repository", "autoMergeAllowed"], message: "Resource not accessible by integration" }] })],
  ["a layer merged alone takes the rules under its stack", action("merge"), github({ pull: layer, replies: { PullRequestBaseMergeRules: branchRules(rules([squashOnly])) } })],
  ["a method the branch under the stack refuses", action("merge", { mergeMethod: "merge" }), github({ pull: layer, replies: { PullRequestBaseMergeRules: branchRules(rules([squashOnly])) } })],
  [
    "the rules of a second page hold",
    action("merge"),
    github({
      pull: { baseRef: { compare: { behindBy: 2 }, rules: rules([], "page-2"), refUpdateRule: null } },
      replies: { PullRequestBaseMergeRules: branchRules(rules([squashOnly])) },
    }),
  ],
  ["refused without write access", action("merge"), github({ repo: { viewerPermission: "READ" } })],
  ["refused by GitHub", action("close"), github({ fail: { ClosePullRequest: "Pull request is already closed" } })],
  ["a comment", ["comment", { body: "Looks good to me." }], github()],
  ["a title and body", ["update", { title: "A better title", body: "Why.\n" }], github()],
  ["an approval", ["submitReview", { verdict: "approve", body: "", comments: [] }], github()],
  [
    "changes requested with a comment on a line",
    [
      "submitReview",
      {
        verdict: "request-changes",
        body: "Please look.",
        comments: [{ path: "src/a.rs", position: { kind: "added", newLine: 4 }, body: "Why this?" }],
      },
    ],
    github(),
  ],
];

const recorded = [];
for (const [name, [method, over], answer] of cases) {
  const input = { projectId: "app", repository: "Acme/App", number: 7, ...over };
  const service = serve(answer, projects);
  const answered = await service.call((pullRequests) => pullRequests[method](input));
  recorded.push({ name, method, input, exchanges: service.exchanges(), answer: answered });
  await service.dispose();
}

writeExpected("act", JSON.parse(JSON.stringify(recorded, (key, value) => (key === "cause" ? undefined : value))));
