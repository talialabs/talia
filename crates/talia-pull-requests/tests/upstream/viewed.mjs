// What GitHub is asked about the files a reader has seen, and what
// `PullRequestService` answers. Everything is invented.

import { writeExpected } from "./lib.mjs";
import { graphql, named, project, serve } from "./service.mjs";

const projects = [project("app", "Acme/App")];

const files = (nodes, endCursor = null) =>
  graphql({
    repository: {
      pullRequest: { files: { pageInfo: { hasNextPage: endCursor !== null, endCursor }, nodes } },
    },
  });
const file = (path, viewerViewedState) => ({ path, viewerViewedState });

const two = (request) =>
  request.body.variables.after === undefined || request.body.variables.after === null
    ? files([file("src/a.rs", "VIEWED"), file("src/b.rs", "DISMISSED"), file("", "VIEWED")], "c1")
    : files([file("src/c.rs", "UNVIEWED"), file("docs/d.md", "SOMETHING_NEW")]);

const endless = (request) => {
  const page = Number((request.body.variables.after ?? "c0").slice(1)) + 1;
  return files([file(`src/${page}.rs`, "VIEWED")], `c${page}`);
};

const stuck = () => files([file("src/a.rs", "VIEWED")], "c1");

const gone = () => graphql({ repository: { pullRequest: null } });

const writes = (request) => {
  if (named(request.body) === "PullRequestNodeId") {
    return graphql({ repository: { pullRequest: { id: "PR_7" } } });
  }
  const data = {};
  for (const alias of request.body.query.matchAll(/(\w+):(?:unmarkFileAsViewed|markFileAsViewed)\b/g)) {
    data[alias[1]] = { clientMutationId: null };
  }
  return graphql(data);
};

const many = Array.from({ length: 101 }, (_, at) => ({ path: `f/${at}`, viewed: at % 2 === 0 }));

const cases = [
  ["two pages of files", "filesViewed", {}, two],
  ["more pages than are read", "filesViewed", {}, endless],
  ["a cursor handed back unchanged", "filesViewed", {}, stuck],
  ["a pull request that is gone", "filesViewed", {}, gone],
  ["one file ticked", "setFilesViewed", { files: [{ path: "src/a.rs", viewed: true }] }, writes],
  [
    "ticked and unticked together",
    "setFilesViewed",
    {
      files: [
        { path: "src/a.rs", viewed: true },
        { path: "src/b.rs", viewed: false, revision: "abc" },
        { path: "src/a.rs", viewed: false },
      ],
    },
    writes,
  ],
  ["nothing to write", "setFilesViewed", { files: [] }, writes],
  ["more files than one request takes", "setFilesViewed", { files: many }, writes],
];

const recorded = [];
for (const [name, method, over, answer] of cases) {
  const input = { projectId: "app", repository: "Acme/App", number: 7, ...over };
  const service = serve(answer, projects);
  const answered = await service.call((pullRequests) => pullRequests[method](input));
  recorded.push({ name, method, input, exchanges: service.exchanges(), answer: answered });
  await service.dispose();
}

writeExpected("viewed", JSON.parse(JSON.stringify(recorded, (key, value) => (key === "cause" ? undefined : value))));
