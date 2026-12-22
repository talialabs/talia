// talia: an invented GitHub for the recorders of the pull request tools. Not upstream code.
//
// `answer(request)` gets `{method, path, body, accept}` and returns `{status?, body}`. What a
// pull request is depends on its number alone, so that a recording can be replayed in any order.

export interface Seen {
  readonly method: string;
  readonly path: string;
  readonly body: any;
  readonly accept?: string;
}
export interface Reply {
  readonly status?: number;
  readonly body: unknown;
}

const graphql = (data: Record<string, unknown>): Reply => ({
  body: { data: { rateLimit: { cost: 1 }, ...data } },
});
export const named = (body: any): string | null =>
  /^\s*(?:query|mutation)\s+(\w+)/.exec(body?.query ?? "")?.[1] ?? null;
const at = (day: number) => `2026-01-0${day}T00:00:00Z`;
const page = (next: string | null = null) => ({ hasNextPage: next !== null, endCursor: next });
const sha = "1111111111111111111111111111111111111111";

const user = (login: string, over: Record<string, unknown> = {}) => ({
  __typename: "User",
  login,
  avatarUrl: "",
  ...over,
});
const run = (name: string, status: string, conclusion: string | null) => ({
  __typename: "CheckRun",
  name,
  status,
  conclusion,
  startedAt: at(2),
  completedAt: conclusion === null ? null : at(3),
  detailsUrl: `https://github.com/Acme/App/actions/runs/11/job/${name.length}`,
  isRequired: false,
  checkSuite: {
    workflowRun: { event: "pull_request", runNumber: 3, workflow: { id: "W1", name: "CI" } },
  },
});

/** A check that is a job of a GitHub Actions run, with a conclusion. */
const job = (name: string, conclusion: string, id: number) => ({
  ...run(name, "COMPLETED", conclusion),
  detailsUrl: `https://github.com/Acme/App/actions/runs/11/job/${id}`,
});
const elsewhere = {
  __typename: "StatusContext",
  context: "external",
  state: "FAILURE",
  targetUrl: "https://ci.example.com/build/4",
  description: null,
  createdAt: at(2),
  isRequired: false,
};
/** The checks of the pull requests whose logs are read and whose runs are run again. */
const checksOf: Record<number, ReadonlyArray<unknown>> = {
  50: [
    job("tests", "FAILURE", 101),
    job("deploy", "FAILURE", 102),
    elsewhere,
    job("silent", "FAILURE", 103),
    job("broken", "CANCELLED", 104),
    job("sixth", "FAILURE", 106),
    job("build", "SUCCESS", 105),
  ],
  51: [job("one", "FAILURE", 201), job("two", "FAILURE", 202)],
  52: [],
};
/** The run each job is part of, and the failed jobs of each run. */
const runOfJob: Record<number, number> = { 101: 11, 102: 11, 103: 12, 106: 13, 201: 21, 202: 21 };
const failedOfRun: Record<number, ReadonlyArray<number>> = { 11: [101, 102], 21: [201, 202, 203] };
const longLog = `${Array.from({ length: 300 }, (_, line) => `line ${line + 1}`).join("\n")}\n`;

const actions = (path: string, method: string): Reply | null => {
  const log = /\/actions\/jobs\/(\d+)\/logs$/.exec(path);
  if (log) {
    const id = Number(log[1]);
    if (id === 101) return { body: longLog };
    if (id === 102 || id === 106) return { body: `deploying\nerror: ${id} 😀\n` };
    return { status: id === 103 ? 404 : 410, body: { message: "Gone" } };
  }
  if (path.endsWith("/check-runs/103")) {
    return {
      body: { conclusion: "failure", output: { title: "Timed out", summary: null, text: null } },
    };
  }
  if (path.includes("/check-runs/103/annotations")) {
    return {
      body: [
        { annotation_level: "failure", message: "Process completed with exit code 1." },
        { annotation_level: null, message: "  " },
      ],
    };
  }
  const rerun = /\/actions\/(?:jobs|runs)\/(\d+)\/(?:rerun|rerun-failed-jobs)$/.exec(path);
  if (rerun && method === "POST") {
    return rerun[1] === "106"
      ? { status: 403, body: { message: "This workflow run cannot be retried" } }
      : { status: 201, body: {} };
  }
  const listed = /\/actions\/runs\/(\d+)\/jobs\?/.exec(path);
  if (listed) {
    const jobs = (failedOfRun[Number(listed[1])] ?? []).map((id) => ({
      id,
      conclusion: "failure",
    }));
    return { body: { total_count: jobs.length, jobs } };
  }
  const read = /\/actions\/jobs\/(\d+)$/.exec(path);
  if (read) {
    const run = runOfJob[Number(read[1])];
    return run === undefined
      ? { status: 404, body: { message: "Not Found" } }
      : { body: { run_id: run } };
  }
  return null;
};

/** The head branch of a pull request: 7 is the branch `feature/one`. */
export const headBranch = (number: number) => (number === 7 ? "feature/one" : `feature/${number}`);
const stateOf = (number: number) => (number === 40 ? "MERGED" : number === 41 ? "CLOSED" : "OPEN");

const pull = (number: number) => ({
  number,
  title: `Change ${number}`,
  url: `https://github.com/Acme/App/pull/${number}`,
  body: `Body of **${number}**.\n`,
  state: stateOf(number),
  isDraft: number === 42,
  mergeable: "MERGEABLE",
  mergeStateStatus: number === 43 ? "CLEAN" : "BLOCKED",
  reviewDecision: "REVIEW_REQUIRED",
  additions: 12,
  deletions: 3,
  changedFiles: 2,
  createdAt: at(1),
  updatedAt: "2026-01-02T03:04:05Z",
  mergedAt: stateOf(number) === "MERGED" ? at(4) : null,
  mergeCommit: null,
  mergedBy: null,
  closedAt: stateOf(number) === "OPEN" ? null : at(4),
  headRefName: headBranch(number),
  baseRefName: "main",
  headRefOid: sha,
  isCrossRepository: false,
  maintainerCanModify: false,
  headRepositoryOwner: { __typename: "Organization", login: "Acme" },
  headRepository: { nameWithOwner: "Acme/App", viewerPermission: "ADMIN" },
  headRef: { id: "ref-1" },
  author: { __typename: "User", login: "author-one", avatarUrl: "", id: "U1", name: "Author" },
  autoMergeRequest: null,
  mergeQueueRemovals: { nodes: [] },
  isInMergeQueue: false,
  mergeQueueEntry: null,
  viewerCanUpdate: true,
  viewerDidAuthor: false,
  viewerCanUpdateBranch: true,
  reviewRequests: { nodes: [] },
  labels: { nodes: [{ name: "bug", color: "d73a4a", description: "Broken" }] },
  commits: {
    nodes: [
      {
        commit: {
          statusCheckRollup: {
            state: "FAILURE",
            contexts: {
              nodes: checksOf[number] ?? [
                run("build", "COMPLETED", "SUCCESS"),
                run("lint it", "IN_PROGRESS", null),
                run("tests", "COMPLETED", "FAILURE"),
                run("skipped one", "COMPLETED", "SKIPPED"),
                run("neutral one", "COMPLETED", "NEUTRAL"),
              ],
              pageInfo: page(),
            },
          },
        },
      },
    ],
  },
  stack: null,
  baseRef: {
    compare: { behindBy: 2 },
    rules: { nodes: [], pageInfo: page() },
    refUpdateRule: { requiresLinearHistory: false },
  },
});

const repositoryOf = (pullRequest: unknown) => ({
  mergeCommitAllowed: true,
  squashMergeAllowed: true,
  rebaseMergeAllowed: false,
  autoMergeAllowed: true,
  viewerPermission: "WRITE",
  pullRequest,
});

const remark = (id: string, day: number, body = `Remark ${id}`) => ({
  id,
  body,
  createdAt: at(day),
  lastEditedAt: day === 3 ? at(4) : null,
  url: `https://github.com/Acme/App/pull/7#issuecomment-${id}`,
  isMinimized: false,
  author: user("reviewer-one", { name: "Reviewer One" }),
});
/** Comments long enough that pull request 8's conversation takes several pages. */
const remarks = (number: number) =>
  number === 8
    ? Array.from({ length: 5 }, (_, i) => remark(`IC_${i}`, 2, "x".repeat(14_000) + i))
    : [remark("IC_1", 2), remark("IC_2", 3)];

const activity = (number: number) => ({
  repository: {
    pullRequest: {
      author: user("author-one", { name: "Author" }),
      commits: {
        nodes: [
          {
            commit: {
              id: "C_1",
              oid: sha,
              messageHeadline: "Commit 1",
              committedDate: at(1),
              parents: { totalCount: 1 },
              authors: { nodes: [] },
            },
          },
        ],
      },
      comments: { pageInfo: page(), nodes: remarks(number) },
      reviews: {
        pageInfo: page(),
        nodes: [
          {
            ...remark("R_1", 4, "Looks close."),
            createdAt: undefined,
            submittedAt: at(4),
            state: "CHANGES_REQUESTED",
            url: `https://github.com/Acme/App/pull/7#pullrequestreview-R_1`,
          },
        ],
      },
    },
  },
});

const lineComment = (id: string, day: number) => ({
  id,
  author: user("reviewer-two"),
  body: `Line ${id}`,
  createdAt: at(day),
  lastEditedAt: null,
  url: `https://github.com/Acme/App/pull/7#discussion_r${id}`,
  isMinimized: false,
  pullRequestReview: null,
  reactionGroups: [],
});
const reviewThread = (id: string, resolved: boolean, more = false) => ({
  id,
  isResolved: resolved,
  isOutdated: resolved,
  path: "src/a.rs",
  line: 1,
  diffSide: "RIGHT",
  comments: {
    totalCount: more ? 30 : 1,
    pageInfo: page(more ? "m2" : null),
    nodes: [lineComment(`${id}-1`, 2)],
  },
});

const threads = (number: number) => ({
  repository: {
    pullRequest: {
      reviewThreads: {
        totalCount: 2,
        pageInfo: page(),
        nodes: [reviewThread("T_1", false, number === 9), reviewThread("T_2", true)],
      },
      viewerCanUpdate: true,
      viewerDidAuthor: false,
      author: user("author-one"),
      reactionGroups: [],
      comments: { nodes: [] },
      reviews: { nodes: [] },
      reviewRequests: { nodes: [] },
      latestReviews: { nodes: [] },
      reviewDismissals: { pageInfo: page(), nodes: [] },
      commits: { nodes: [] },
    },
  },
  viewer: { login: "octo" },
});

const row = (number: number) => ({
  __typename: "PullRequest",
  id: `id-${number}`,
  number,
  title: `Change ${number}`,
  url: `https://github.com/Acme/App/pull/${number}`,
  author: user("author-one", { name: "Author" }),
  headRefName: headBranch(number),
  baseRefName: "main",
  state: "OPEN",
  isDraft: number === 8,
  mergeable: "MERGEABLE",
  reviewDecision: number === 8 ? "REVIEW_REQUIRED" : null,
  latestReviews: { nodes: [] },
  createdAt: at(1),
  updatedAt: `2026-01-02T00:00:${String(number).padStart(2, "0")}Z`,
  mergedAt: null,
  repository: { nameWithOwner: "Acme/App" },
  reviewRequests: { nodes: [] },
  labels: { nodes: [] },
  commits: { nodes: [{ commit: { statusCheckRollup: { state: "SUCCESS" } } }] },
  stack: null,
  stackEntry: null,
});

const hunk = "@@ -1,2 +1,2 @@\n-old\n+new\n same";
const diff = `diff --git a/src/a.rs b/src/a.rs\nindex 1111111..2222222 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n${hunk}\n`;

const summary = (number: number) => ({
  number,
  title: `Change ${number}`,
  url: `https://github.com/Acme/App/pull/${number}`,
  state: stateOf(number),
  isDraft: false,
  mergeable: "UNKNOWN",
  reviewDecision: null,
  additions: 1,
  deletions: 1,
  changedFiles: 1,
  updatedAt: at(3),
  mergedAt: null,
  closedAt: null,
  headRefName: headBranch(number),
  baseRefName: "main",
  author: null,
  latestReviews: { nodes: [] },
  commits: { nodes: [] },
  stack: null,
  stackEntry: null,
});

export const answer = (request: Seen): Reply => {
  const { path, method, body } = request;
  const name = named(body);
  const variables = body?.variables ?? {};
  const number: number = variables.number ?? variables._0_number ?? 0;
  if (path === "/user") return { body: { id: 1, login: "octo" } };
  const ran = actions(path, method);
  if (ran !== null) return ran;
  if (path.includes("status=action_required") || path.includes("/actions/runs")) {
    return { body: { total_count: 0, workflow_runs: [] } };
  }
  const files = /\/pulls\/(\d+)\/files/.exec(path);
  if (files) {
    return {
      body: [{ filename: "src/a.rs", status: "modified", additions: 1, deletions: 1, patch: hunk }],
    };
  }
  if (request.accept?.endsWith(".diff")) return { body: diff };
  switch (name) {
    case "PullRequestCore":
      return number === 99
        ? graphql({ repository: repositoryOf(null) })
        : graphql({ repository: repositoryOf(pull(number)) });
    case "PullRequestActivity":
      return graphql(activity(number));
    case "PullRequestCommitStats":
      return graphql({ nodes: [] });
    case "ReviewThreads":
      return graphql(threads(number));
    case "ReviewThreadComments":
      return graphql({
        viewer: { login: "octo" },
        repository: { pullRequest: { id: "PR_1" } },
        node: {
          __typename: "PullRequestReviewThread",
          pullRequest: { id: "PR_1" },
          comments: { pageInfo: page(), nodes: [lineComment("T_1-2", 3)] },
        },
      });
    case "PullRequestSearchWithStacks":
      return graphql({
        search: {
          pageInfo: page(),
          nodes: String(variables.q).includes("nothing") ? [] : [row(9), row(8), row(7)],
        },
      });
    case "PullRequestSummaryWithStacks":
      return graphql({ _0_repository: { pullRequest: summary(variables._0_number ?? number) } });
    case "ViewerPermissions":
    case "PullRequestViewerAccess":
    case "PullRequestActionState":
    case "ViewerAccess":
    case "PullRequestNodeId":
      return graphql({
        repository: repositoryOf({
          ...pull(number || 7),
          id: "PR_1",
          isMergeQueueEnabled: false,
          author: null,
        }),
      });
    case "PullRequestLabels":
    case "RepositoryLabels":
      return graphql({
        repository: { labels: { nodes: [{ id: "L1", name: "bug", color: "d73a4a" }] } },
      });
    case "ReviewerCandidates":
      return graphql({
        repository: {
          assignableUsers: {
            pageInfo: { hasNextPage: false },
            nodes: [{ login: "reviewer-two", name: "Reviewer Two", avatarUrl: "" }],
          },
          pullRequest: {
            author: { __typename: "User", login: "author-one" },
            reviewRequests: { nodes: [] },
          },
        },
      });
    case "PullRequestConversation": {
      const all = activity(number).repository.pullRequest;
      return graphql({
        repository: {
          pullRequest: {
            ...(variables.withComments ? { comments: all.comments } : {}),
            ...(variables.withReviews ? { reviews: all.reviews } : {}),
            ...(variables.withThreads
              ? { reviewThreads: threads(number).repository.pullRequest.reviewThreads }
              : {}),
            ...(variables.withDismissals
              ? { reviewDismissals: { pageInfo: page(), nodes: [] } }
              : {}),
          },
        },
      });
    }
    case "PullRequestMergeMessage":
      return graphql({
        repository: {
          pullRequest: {
            isMergeQueueEnabled: false,
            headRefOid: sha,
            viewerMergeBodyText:
              "What it does\n\nCo-authored-by: Claude <noreply@anthropic.com>\n",
          },
        },
      });
    case "PullRequestSubject":
      return graphql({
        repository: { pullRequest: { id: "PR_1" } },
        node: {
          __typename: "PullRequestReviewThread",
          id: "T_1",
          threadPullRequest: { id: "PR_1" },
        },
      });
    case "AddReviewThreadReply":
      return graphql({ addPullRequestReviewThreadReply: { comment: { id: "C_1" } } });
    case "ResolveReviewThread":
      return graphql({ resolveReviewThread: { thread: { isResolved: true } } });
    case "UnresolveReviewThread":
      return graphql({ unresolveReviewThread: { thread: { isResolved: false } } });
    case "ConversationThreadComments":
      return graphql({
        repository: { pullRequest: { id: "PR_1" } },
        node: {
          __typename: "PullRequestReviewThread",
          pullRequest: { id: "PR_1" },
          comments: { pageInfo: page(), nodes: [lineComment("T_1-2", 3)] },
        },
      });
    default:
      if (body?.query?.startsWith("mutation") && name !== null) {
        return graphql({ [name[0]!.toLowerCase() + name.slice(1)]: null });
      }
      // A label the repository does not let be added.
      if (path.endsWith("/labels") && JSON.stringify(body).includes("missing")) {
        return { status: 403, body: { message: "Forbidden" } };
      }
      if (path.startsWith("/repos/") && method !== "GET") {
        return { status: 201, body: { id: 5, node_id: "C_5", number: 7 } };
      }
      return { status: 404, body: { message: "Not Found" } };
  }
};
