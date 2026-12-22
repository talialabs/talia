// What reading a pull request's diff asks GitHub and answers
// (`pullRequests.diff` over the GitHub provider). The files are invented.

import { writeExpected } from "./lib.mjs";
import { graphql, named, project, serve } from "./service.mjs";

const projects = [project("app", "Acme/App")];
const sha = "1111111111111111111111111111111111111111";

const hunk = "@@ -1,2 +1,2 @@\n-old\n+new\n same";
const long = `@@ -1 +1 @@\n-${"a".repeat(1010)}\n+${"é".repeat(999)}𝄞${"b".repeat(2000)}\r`;
const section = (name, body) => `diff --git a/${name} b/${name}\nindex 1111111..2222222 100644\n--- a/${name}\n+++ b/${name}\n${body}\n`;
const whole = section("src/a.rs", hunk) + section("src/long.txt", long) + section("docs/b c.md", hunk);

const file = (filename, over = {}) => ({ filename, status: "modified", additions: 1, deletions: 1, patch: hunk, ...over });
const files = [
  file("src/a.rs"),
  file("src/new.rs", { status: "added", deletions: 0 }),
  file("src/gone.rs", { status: "removed", additions: 0 }),
  file("src/moved.rs", { status: "renamed", previous_filename: "src/old.rs" }),
  file("src/only-moved.rs", { status: "renamed", previous_filename: "src/before.rs", additions: 0, deletions: 0, patch: undefined }),
  file("src/huge.rs", { additions: 5000, deletions: 12, patch: undefined }),
  file("assets/logo.png", { status: "added", additions: 0, deletions: 0, patch: undefined }),
  file("big.bin", { additions: 0, deletions: 0, patch: undefined }),
  file('odd "name"\twith\\marks\u0001.txt', { patch: `${hunk}\n` }),
  { status: "modified" },
];
const many = Array.from({ length: 30 }, (_, at) => file(`src/${at}.rs`));

const tooLarge = { status: 406, body: { message: "Sorry, the diff exceeded the maximum number of files (300)." } };

// A commit's diff is only read for a commit the conversation lists.
const page = { hasNextPage: false, endCursor: null };
const none = { pageInfo: page, nodes: [] };
const listed = {
  id: "C_1",
  oid: sha,
  messageHeadline: "Commit",
  committedDate: "2026-01-01T00:00:00Z",
  parents: { totalCount: 2 },
  authors: { nodes: [] },
};
const conversation = {
  PullRequestActivity: {
    repository: { pullRequest: { author: null, commits: { nodes: [{ commit: listed }] }, comments: none, reviews: none } },
  },
  ReviewThreads: {
    viewer: { login: "octo" },
    repository: {
      pullRequest: {
        reviewThreads: { totalCount: 0, ...none },
        viewerCanUpdate: true,
        viewerDidAuthor: false,
        author: null,
        reactionGroups: [],
        comments: { nodes: [] },
        reviews: { nodes: [] },
        reviewRequests: { nodes: [] },
        latestReviews: { nodes: [] },
        reviewDismissals: none,
        commits: { nodes: [] },
      },
    },
  },
};

const github =
  ({ diff = whole, pages = { 1: files }, commit = files } = {}) =>
  (request) => {
    const asked = conversation[named(request.body)];
    if (asked !== undefined) return graphql(asked);
    const [path, query = ""] = request.path.split("?");
    const number = new URLSearchParams(query).get("page") ?? "1";
    if (path === "/repos/Acme/App/pulls/7") {
      return typeof diff === "string" ? { body: diff } : diff;
    }
    if (path === "/repos/Acme/App/pulls/7/files" && pages[number] !== undefined) return { body: pages[number] };
    if (path === `/repos/Acme/App/commits/${sha}`) return { body: { files: commit } };
    return { status: 404, body: { message: "Not Found" } };
  };

const cases = [
  ["the whole diff", {}, github()],
  ["too many files for one diff", {}, github({ diff: tooLarge })],
  ["neither read answers", {}, github({ diff: tooLarge, pages: {} })],
  ["a later page with more after it", { cursor: "2" }, github({ pages: { 2: many } })],
  ["one commit", { commit: "1111111" }, github()],
  ["a commit the change does not have", { commit: "2222222" }, github()],
  ["a commit that is not a sha", { commit: "main" }, github()],
  ["a cursor nobody handed out", { cursor: "0" }, github()],
  ["one withheld file", { path: "src/long.txt" }, github()],
  ["a file the diff does not have", { path: "src/absent.rs" }, github()],
  ["no such pull request", {}, () => ({ status: 404, body: { message: "Not Found" } })],
];

const recorded = [];
for (const [name, over, answer] of cases) {
  const input = { projectId: "app", repository: "Acme/App", number: 7, ...over };
  const service = serve(answer, projects);
  const answered = await service.call((pullRequests) => pullRequests.diff(input));
  recorded.push({ name, input, exchanges: service.exchanges(), answer: answered });
  await service.dispose();
}

writeExpected("diff", JSON.parse(JSON.stringify(recorded, (key, value) => (key === "cause" ? undefined : value))));
