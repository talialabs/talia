// What a reader of a pull request page asks for one part at a time, and what
// upstream asked GitHub and answered: the lines around a diff
// (`diffFileContents`), the rest of a review thread (`threadComments`) and
// the completion of labels, authors and references (`filterOptions`).
// Everything is invented.

import { writeExpected } from "./lib.mjs";
import { graphql, named, project, serve } from "./service.mjs";

const projects = [project("app", "Acme/App"), project("tool", "Acme/Tool"), project("copy", "Acme/App")];
const sha = (digit) => digit.repeat(40);
const missing = { status: 404, body: { message: "Not Found" } };

// --- the lines around a diff ---

const hunk = "@@ -1 +1 @@\n-old\n+new\n";
const renamed =
  "diff --git a/src/old name.rs b/src/new # name.rs\nsimilarity index 90%\n" +
  "rename from src/old name.rs\nrename to src/new # name.rs\nindex 1111111..2222222 100644\n" +
  `--- a/src/old name.rs\t\n+++ b/src/new # name.rs\t\n${hunk}`;
const added = (name) =>
  `diff --git a/${name} b/${name}\nnew file mode 100644\nindex 0000000..2222222\n--- /dev/null\n+++ b/${name}\n@@ -0,0 +1 @@\n+new\n`;
const patch =
  renamed +
  "diff --git a/src/gone.rs b/src/gone.rs\ndeleted file mode 100644\nindex 1111111..0000000\n--- a/src/gone.rs\n+++ /dev/null\n@@ -1 +0,0 @@\n-old\n" +
  added("src/added.rs") +
  added("src/vanished.rs") +
  'diff --git "a/odd \\"name\\".txt" "b/odd \\"name\\".txt"\nindex 1111111..2222222 100644\n' +
  "diff --git a/blob.bin b/blob.bin\nindex 1111111..2222222 100644\nBinary files a/blob.bin and b/blob.bin differ\n";

const committed = [
  { filename: "src/new # name.rs", previous_filename: "src/old name.rs", status: "renamed", additions: 1, deletions: 1, patch: hunk.trimEnd() },
  { filename: "src/added.rs", status: "added", additions: 1, deletions: 0, patch: "@@ -0,0 +1 @@\n+new" },
];
const paged = Array.from({ length: 30 }, (_, at) => ({
  filename: `src/${at}.rs`,
  status: "modified",
  additions: 1,
  deletions: 1,
  patch: hunk.trimEnd(),
}));

const files = {
  [`src/old%20name.rs ${sha("c")}`]: "fn old() {}\n",
  [`src/old%20name.rs ${sha("a")}`]: "fn older() {}\n",
  [`src/new%20%23%20name.rs ${sha("b")}`]: "fn new() {}\n",
  [`src/old%20name.rs ${sha("e")}`]: "fn parent() {}\n",
  [`src/new%20%23%20name.rs ${sha("d")}`]: "fn commit() {}\n",
  [`src/added.rs ${sha("b")}`]: "added\n",
  [`src/added.rs ${sha("d")}`]: "added by the commit\n",
  [`src/gone.rs ${sha("c")}`]: "gone\n",
  [`odd%20%22name%22.txt ${sha("b")}`]: "odd\n",
  [`odd%20%22name%22.txt ${sha("c")}`]: "odd before\n",
  [`blob.bin ${sha("b")}`]: "\u0000\u0001",
  [`blob.bin ${sha("c")}`]: "text",
  [`src/40.rs ${sha("b")}`]: "forty\n",
  [`src/40.rs ${sha("c")}`]: "forty before\n",
};

// The commit list of the conversation, which a commit's files are read against.
const none = { pageInfo: { hasNextPage: false, endCursor: null }, nodes: [] };
const conversation = {
  PullRequestActivity: {
    repository: {
      pullRequest: {
        author: null,
        commits: {
          nodes: [
            {
              commit: {
                id: "C_1",
                oid: sha("d"),
                messageHeadline: "Commit",
                committedDate: "2026-01-01T00:00:00Z",
                parents: { totalCount: 2 },
                authors: { nodes: [] },
              },
            },
          ],
        },
        comments: none,
        reviews: none,
      },
    },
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

const contents =
  ({ pull = { base: { sha: sha("a") }, head: { sha: sha("b") } }, compare, commit, diff = { body: patch } } = {}) =>
  ({ path, body, accept }) => {
    const operation = named(body);
    if (conversation[operation] !== undefined) return graphql(conversation[operation]);
    const asDiff = accept?.endsWith(".diff") === true;
    if (path === "/repos/Acme/App/pulls/7") return asDiff ? diff : { body: pull };
    if (path === "/repos/Acme/App/pulls/7/files?per_page=30&page=1") return { body: paged };
    if (path === "/repos/Acme/App/pulls/7/files?per_page=30&page=2")
      return { body: [{ filename: "src/40.rs", status: "modified", additions: 1, deletions: 1, patch: hunk.trimEnd() }] };
    if (path.startsWith("/repos/Acme/App/compare/"))
      return compare ?? { body: { merge_base_commit: { sha: sha("c") } } };
    if (path === `/repos/Acme/App/commits/${sha("d")}?per_page=30&page=1`) return { body: { files: committed } };
    if (path === `/repos/Acme/App/commits/${sha("d")}`)
      return { body: commit ?? { sha: sha("d"), parents: [{ sha: sha("e") }] } };
    const file = /^\/repos\/Acme\/App\/contents\/(.*)\?ref=(.*)$/.exec(path);
    const found = file === null ? undefined : files[`${file[1]} ${file[2]}`];
    return found === undefined ? missing : { body: found };
  };

const side = (over = {}) => ({
  projectId: "app",
  repository: "Acme/App",
  number: 7,
  changeType: "rename-changed",
  oldPath: "src/old name.rs",
  newPath: "src/new # name.rs",
  ...over,
});
const one = (path, over = {}) => side({ changeType: "change", oldPath: path, newPath: path, ...over });

const contentCases = [
  ["a renamed file", side(), contents()],
  ["without a merge base", side(), contents({ compare: missing })],
  ["a commit's file", side({ commit: sha("d").slice(0, 8) }), contents()],
  [
    "a file a root commit added",
    one("src/added.rs", { commit: sha("d"), changeType: "new" }),
    contents({ commit: { sha: sha("d"), parents: [] } }),
  ],
  ["a deleted file", one("src/gone.rs", { changeType: "deleted" }), contents()],
  ["an added file", one("src/added.rs", { changeType: "new" }), contents()],
  ["a quoted path", one('odd "name".txt'), contents()],
  ["a file of a diff sent in pages", one("src/40.rs"), contents({ diff: { status: 406, body: { message: "diff too large" } } })],
  ["a binary file", one("blob.bin"), contents()],
  ["no usable revisions", side(), contents({ pull: { base: { sha: "main" }, head: { sha: sha("b") } } })],
  [
    "no usable revisions of a commit",
    side({ commit: sha("d") }),
    contents({ commit: { sha: sha("d"), parents: [] } }),
  ],
  ["a commit of another pull request", side({ commit: sha("f") }), contents()],
  ["a file the diff does not have", one("Cargo.toml"), contents()],
  ["a file that is not there", one("src/vanished.rs", { changeType: "new" }), contents()],
];

// --- the rest of a review thread ---

const comment = (id, over = {}) => ({
  id,
  author: { __typename: "User", login: "reviewer-two", avatarUrl: "" },
  body: `Line ${id}`,
  createdAt: "2026-01-02T00:00:00Z",
  lastEditedAt: null,
  url: `https://github.com/Acme/App/pull/7#discussion_r${id}`,
  isMinimized: false,
  pullRequestReview: { url: "https://github.com/Acme/App/pull/7#pullrequestreview-1" },
  reactionGroups: [],
  ...over,
});

const threadPage = ({ of = "PR_1", next = null, nodes } = {}) =>
  graphql({
    viewer: { login: "octo" },
    repository: { pullRequest: { id: "PR_1" } },
    node: {
      __typename: "PullRequestReviewThread",
      pullRequest: { id: of },
      comments: {
        pageInfo: { hasNextPage: next !== null, endCursor: next },
        nodes: nodes ?? [
          comment("11", {
            lastEditedAt: "2026-01-03T00:00:00Z",
            reactionGroups: [
              {
                content: "HEART",
                viewerHasReacted: true,
                reactors: { totalCount: 2, nodes: [{ __typename: "User", login: "octo" }] },
              },
            ],
          }),
          comment("12", { isMinimized: true }),
          comment("13", { pullRequestReview: null, author: null }),
        ],
      },
    },
  });

const threadInput = { projectId: "app", repository: "Acme/App", number: 7, threadId: "T_1", cursor: "c1" };
const threadCases = [
  ["the next comments", threadInput, () => threadPage({ next: "c2" })],
  ["the last comments", threadInput, () => threadPage({ nodes: [comment("14")] })],
  ["a thread of another pull request", threadInput, () => threadPage({ of: "PR_2" })],
  [
    "no such thread",
    threadInput,
    () => ({
      body: {
        data: { rateLimit: { cost: 1 }, viewer: { login: "octo" }, repository: { pullRequest: { id: "PR_1" } }, node: null },
        errors: [{ type: "NOT_FOUND", path: ["node"], message: "Could not resolve to a node with the global id of 'T_1'" }],
      },
    }),
  ],
];

// --- completion ---

const labels = {
  App: { more: false, nodes: [["bug", "d73a4a"], ["Éléphant", "ffffff"], ["debug", "ededed"], ["area/bud", "0e8a16"]] },
  Tool: { more: true, nodes: [["Bug", "000000"], ["bu", "111111"], ["zeta", "222222"], ["Alpha", "333333"]] },
};
const authors = {
  App: [["octo", "Octo Cat"], ["renée", null], ["zoe", "Zoë Ann"]],
  Tool: [["Octo", "Other name"], ["ann", "Ann Octavia"], ["bot-one", ""]],
};
const issue = (number, title, state = "OPEN") => ({ __typename: "Issue", number, title, issueState: state });
const pull = (number, title, state) => ({ __typename: "PullRequest", number, title, pullRequestState: state });
const references = {
  App: [issue(71, "Seven and one"), pull(70, "Fix \"quoted\" title", "MERGED"), issue(9, "Sept: 7 days", "CLOSED")],
  Tool: [pull(7, "A tool change", "CLOSED"), pull(12, "Open one", "OPEN")],
};
const lookup = { App: pull(7, "The one asked for", "OPEN"), Tool: null };

const completion =
  ({ refused = null, unfound = false } = {}) =>
  (request) => {
    const operation = named(request.body);
    const { name, exact, q } = request.body.variables;
    const repository = name ?? /repo:Acme\/(\w+)/.exec(q)[1];
    if (repository === refused)
      return {
        body: { data: null, errors: [{ type: "FORBIDDEN", message: "Resource not accessible" }] },
      };
    if (operation === "RepositoryLabels")
      return graphql({
        repository: {
          labels: {
            pageInfo: { hasNextPage: labels[repository].more },
            nodes: labels[repository].nodes.map(([name, color]) => ({ name, color })),
          },
        },
      });
    if (operation === "RepositoryAuthors")
      return graphql({
        repository: {
          mentionableUsers: {
            pageInfo: { hasNextPage: false },
            nodes: authors[repository].map(([login, name]) => ({
              login,
              name,
              avatarUrl: `https://example.test/${login}.png`,
            })),
          },
        },
      });
    if (exact && (unfound || lookup[repository] === null))
      return {
        body: {
          data: { rateLimit: { cost: 1 }, search: null, repository: { issueOrPullRequest: null } },
          errors: [
            {
              type: "NOT_FOUND",
              path: ["repository", "issueOrPullRequest"],
              message: "Could not resolve to an issue or pull request with the number of 7.",
            },
          ],
        },
      };
    return graphql({
      search: { pageInfo: { hasNextPage: false }, nodes: references[repository] },
      ...(exact ? { repository: { issueOrPullRequest: lookup[repository] } } : {}),
    });
  };

const completionCases = [
  ["every label", { kind: "labels" }, completion()],
  ["labels matching", { kind: "labels", query: "bu" }, completion()],
  ["a label without its accents", { kind: "labels", query: "ele" }, completion()],
  ["labels of one project", { kind: "labels", projectId: "tool" }, completion()],
  ["authors matching", { kind: "authors", query: "oct" }, completion()],
  ["every author", { kind: "authors" }, completion()],
  ["one repository refused", { kind: "authors" }, completion({ refused: "Tool" })],
  ["references by number", { kind: "references", query: "7", sigil: "#" }, completion()],
  ["a number nobody holds", { kind: "references", query: "7" }, completion({ unfound: true })],
  ["references by title", { kind: "references", query: 'say "quoted\\' }, completion()],
  ["the newest references", { kind: "references" }, completion()],
];

const recorded = [];
for (const [method, cases] of [
  ["diffFileContents", contentCases],
  ["threadComments", threadCases],
  ["filterOptions", completionCases],
]) {
  for (const [name, input, answer] of cases) {
    const service = serve(answer, projects, { media: true });
    const answered = await service.call((pullRequests) => pullRequests[method](input));
    recorded.push({ name, method, input, exchanges: service.exchanges(), answer: answered });
    await service.dispose();
  }
}

writeExpected("parts", JSON.parse(JSON.stringify(recorded, (key, value) => (key === "cause" ? undefined : value))));
