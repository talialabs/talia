// What upstream asks GitHub for one pull request and what it makes of the
// answer (`getChangeRequestSummary`). The answers are invented.

import { api, Effect } from "./harness.mjs";
import { file, writeExpected } from "./lib.mjs";

const Provider = await file("packages/source-control-github/src/server/GitHubPullRequestProvider.ts");

const reviews = (...states) => ({
  nodes: states.map((state, at) => ({
    state,
    isMinimized: false,
    author: { __typename: "User", login: `reviewer${at}` },
  })),
});
const rollup = (state) => ({
  nodes: [{ commit: { statusCheckRollup: state === null ? null : { state } } }],
});
const pullRequest = (over = {}) => ({
  number: 7,
  title: "Add the thing",
  url: "https://github.com/example/repo/pull/7",
  state: "OPEN",
  isDraft: false,
  mergeable: "MERGEABLE",
  reviewDecision: null,
  additions: 12,
  deletions: 3,
  changedFiles: 2,
  updatedAt: "2026-01-02T03:04:05Z",
  mergedAt: null,
  closedAt: null,
  headRefName: "feature/one",
  baseRefName: "main",
  author: { __typename: "User", login: "author-one", avatarUrl: "https://example.test/a.png", name: "Author One" },
  latestReviews: reviews(),
  commits: rollup("SUCCESS"),
  ...over,
});
const answer = (pull) => ({ data: { rateLimit: { cost: 1 }, _0_repository: { pullRequest: pull } } });
// github.com is also asked where the pull request stands in a stack.
const unstacked = { stack: null, stackEntry: null };

const cases = [
  {
    name: "open-in-a-stack",
    answer: answer(
      pullRequest({
        reviewDecision: "REVIEW_REQUIRED",
        latestReviews: reviews("COMMENTED", "APPROVED"),
        stack: { number: 4, size: 3, baseRefName: "main" },
        stackEntry: { position: 2 },
      }),
    ),
  },
  {
    name: "merged-by-a-bot",
    answer: answer(
      pullRequest({
        state: "MERGED",
        mergedAt: "2026-01-03T00:00:00Z",
        closedAt: "2026-01-03T00:00:00Z",
        mergeable: "UNKNOWN",
        author: { __typename: "Bot", login: "helper-bot", avatarUrl: "" },
        latestReviews: reviews("APPROVED"),
        commits: rollup("FAILURE"),
        ...unstacked,
      }),
    ),
  },
  {
    name: "closed-conflicting",
    answer: answer(
      pullRequest({
        ...unstacked,
        state: "CLOSED",
        closedAt: "2026-01-03T00:00:00Z",
        mergeable: "CONFLICTING",
        reviewDecision: "APPROVED",
        latestReviews: reviews("CHANGES_REQUESTED"),
        author: null,
        commits: rollup("PENDING"),
      }),
    ),
  },
  {
    name: "draft-without-checks",
    host: "git.example.com",
    answer: answer(
      pullRequest({
        isDraft: true,
        latestReviews: reviews("CHANGES_REQUESTED", "APPROVED"),
        author: { __typename: "User", login: "a b", avatarUrl: "", name: "" },
        commits: rollup(null),
      }),
    ),
  },
  { name: "no-such-pull-request", answer: answer(null) },
  { name: "no-such-repository", answer: { data: { rateLimit: { cost: 1 }, _0_repository: null } } },
];

const recorded = [];
for (const { name, host = "github.com", answer: body } of cases) {
  const client = await api(() => ({ body }));
  const result = await client.run(() =>
    Effect.flatMap(Provider.make, (provider) =>
      provider.getChangeRequestSummary({ cwd: "/", host, repository: "example/repo", number: 7 }),
    ),
  );
  recorded.push({ name, host, answer: body, request: client.requests.map((seen) => seen.body), result });
  await client.dispose();
}
writeExpected("summary", recorded);

// Several asked for at the same moment: one request, of which one that is
// missing or refused fails alone; more than 25 are more requests.
const numbered = (number) => ({ pullRequest: pullRequest({ number, ...unstacked }) });
const together = async (count, body) => {
  const client = await api((request) => ({ body: body(request.body) }));
  const results = await client.run(() =>
    Effect.flatMap(Provider.make, (provider) =>
      Effect.all(
        Array.from({ length: count }, (_, i) =>
          provider
            .getChangeRequestSummary({ cwd: "/", host: "github.com", repository: "example/repo", number: i + 1 })
            .pipe(
              Effect.map((found) => ({ number: found.number })),
              Effect.catch((error) => Effect.succeed({ reason: error.reason })),
            ),
        ),
        { concurrency: "unbounded" },
      ),
    ),
  );
  await client.dispose();
  return { requests: client.requests.map((seen) => seen.body), results };
};
const three = {
  data: { rateLimit: { cost: 1 }, _0_repository: numbered(1), _1_repository: { pullRequest: null }, _2_repository: numbered(3) },
  errors: [{ type: "NOT_FOUND", path: ["_1_repository", "pullRequest"], message: "Could not resolve to a PullRequest with the number of 2." }],
};
const every = ({ variables }) => ({
  data: Object.fromEntries([
    ["rateLimit", { cost: 1 }],
    ...Object.keys(variables)
      .filter((name) => name.endsWith("_number"))
      .map((name) => [name.replace("_number", "_repository"), numbered(variables[name])]),
  ]),
});
writeExpected("summary_batch", {
  three: { answer: three, ...(await together(3, () => three)) },
  thirty: await together(30, every),
});
