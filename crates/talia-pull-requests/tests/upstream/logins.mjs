// Which login each read of a repository is asked under when Settings choose one
// for the repository and not for the host, and what of it is held for another
// login: `PullRequestService` over the GitHub provider. Two projects, whose
// repositories have a login each or one together, are listed, counted and read
// one kind of read after another, first as one login and then as another. What
// GitHub answers is taken from the other recorders. Everything is invented.

import * as NodeFS from "node:fs";

import { writeExpected } from "./lib.mjs";
import { graphql, named, project, serve } from "./service.mjs";

const projects = [project("app", "Acme/App"), project("tool", "Acme/Tool")];

const expected = (name) => JSON.parse(NodeFS.readFileSync(new URL(`./expected/${name}.json`, import.meta.url), "utf8"));
/** A request without the words of its query, which differ between the trees recorded from. */
const alike = ({ path, body }, accept) => JSON.stringify([path, named(body) ?? body, body?.variables, accept]);
/** One recorded case: its input, and GitHub's answers to it. */
const taken = (recorder, name, method) => {
  const found = expected(recorder).find((each) => each.name === name);
  if (found === undefined) throw new Error(`no case ${recorder}: ${name}`);
  const answers = new Map(found.exchanges.map(({ request, reply }) => [alike(request, request.accept), reply]));
  return {
    method,
    input: found.input,
    // Not every recorder wrote down which form of an answer was wanted.
    answer: (request) => answers.get(alike(request, request.accept)) ?? answers.get(alike(request)),
  };
};

const row = (repository, number) => ({
  __typename: "PullRequest",
  id: `id-${repository}-${number}`,
  number,
  title: `Change ${number}`,
  url: `https://github.com/${repository}/pull/${number}`,
  author: { __typename: "User", login: "author-one", avatarUrl: "", name: "Author One" },
  headRefName: `feature/${number}`,
  baseRefName: "main",
  state: "OPEN",
  isDraft: false,
  mergeable: "MERGEABLE",
  reviewDecision: null,
  latestReviews: { nodes: [] },
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: `2026-01-02T00:00:0${number}Z`,
  mergedAt: null,
  repository: { nameWithOwner: repository },
  reviewRequests: { nodes: [] },
  labels: { nodes: [] },
  commits: { nodes: [] },
  stack: null,
  stackEntry: null,
});
const page = (nodes) => ({ pageInfo: { hasNextPage: false, endCursor: null }, nodes });

// Who may see what: each login its own repository, and `both` the two.
const sees = { octo: [], worker: ["Acme/App"], hubot: ["Acme/Tool"], both: ["Acme/App", "Acme/Tool"] };
/** GitHub for the list and the counts. */
const listed = (signedOut) => (request, login) => {
  const operation = named(request.body);
  const may = sees[login];
  if (signedOut.includes(login)) return { status: 401, body: { message: "Bad credentials" } };
  const variables = request.body?.variables ?? {};
  if (request.path === "/user") return { body: { id: 1, login } };
  if (operation?.startsWith("PullRequestSearch")) {
    const found = may.filter((repository) => variables.q.includes(`repo:${repository}`));
    return graphql({ search: page(found.map((repository) => row(repository, repository === "Acme/App" ? 7 : 3))) });
  }
  if (operation === "PullRequestList") {
    if (may.includes(`${variables.owner}/${variables.name}`)) return graphql({ repository: { pullRequests: page([]) } });
    return {
      body: { data: { repository: null }, errors: [{ type: "NOT_FOUND", path: ["repository"], message: "Could not resolve to a Repository." }] },
    };
  }
  if (operation === "PullRequestStats") {
    const data = {};
    for (const key of Object.keys(variables)) {
      const at = /^(_\d+_)number$/.exec(key)?.[1];
      if (at === undefined) continue;
      const seen = may.includes(`${variables[`${at}owner`]}/${variables[`${at}name`]}`);
      data[`${at}repository`] = seen ? { pullRequest: { additions: variables[key] * 10, deletions: variables[key] } } : { pullRequest: null };
    }
    return graphql(data);
  }
  return undefined;
};

let rules = {};
let signedOut = [];
let answer;
let asked = [];
let service;
const recorded = [];

const start = () => {
  service = serve(
    (request, headers) => {
      const login = headers.authorization.replace("Bearer token-", "");
      const reply = answer(request, login) ?? { status: 404, body: { message: "Not Found" } };
      asked.push({ login, request, reply });
      return reply;
    },
    projects,
    { media: true, login: (_host, repository) => rules[repository?.toLowerCase()] ?? "octo" },
  );
  recorded.push({ step: "start" });
};
const choose = (chosen) => {
  rules = chosen;
  recorded.push({ step: "choose", repositories: chosen });
};
const read = async (name, { method, input, answer: given }) => {
  asked = [];
  answer = given;
  const said = await service.call((pullRequests) => pullRequests[method](input));
  // What was started behind the answer ends too.
  await new Promise((resolve) => setTimeout(resolve, 50));
  recorded.push({ step: "read", name, method, input, exchanges: asked, answer: said });
};
const list = (input = {}) => ({ method: "list", input: { state: "open", ...input }, answer: listed(signedOut) });
const stats = () => ({
  method: "listStats",
  input: {
    refs: [
      { projectId: "app", repository: "Acme/App", number: 7 },
      { projectId: "tool", repository: "Acme/Tool", number: 3 },
    ],
  },
  answer: listed(signedOut),
});

// The list and the counts, whose repositories may have a login each. Each choice
// begins anew: a change of the settings drops what is held.
const slices = {
  cursors: {
    "github.com acme/app": "2026-01-02T00:00:08Z|1|8",
    "github.com acme/tool": "2026-01-02T00:00:08Z|1|8",
  },
};
const choices = [
  ["a login each", { "acme/app": "worker", "acme/tool": "hubot" }],
  ["one login for both", { "acme/app": "both", "acme/tool": "both" }],
  ["a login for one", { "acme/app": "worker" }],
  ["a login each, the second refused", { "acme/app": "worker", "acme/tool": "hubot" }, ["hubot"]],
  ["a login each, the first refused", { "acme/app": "worker", "acme/tool": "hubot" }, ["worker"]],
  ["a login each, both refused", { "acme/app": "worker", "acme/tool": "hubot" }, ["worker", "hubot"]],
];
for (const [name, chosen, refused = []] of choices) {
  start();
  choose(chosen);
  signedOut = refused;
  await read(`${name}: a list`, list());
  await read(`${name}: the list again`, list());
  await read(`${name}: a later slice`, list(slices));
  await read(`${name}: a list of the second`, list({ projectId: "tool" }));
  await read(`${name}: counts`, stats());
  await read(`${name}: the counts again`, stats());
  await service.dispose();
}
signedOut = [];

// Every read of one repository, as one login and then as another.
const reads = {
  "a page of the conversation": taken("activity", "a conversation", "activity"),
  "the detail with workflow runs that wait": taken("detail", "one with workflow runs that wait and run", "detail"),
  "the checks alone": taken("detail", "the checks of one with runs that wait", "checks"),
  "a preview": taken("detail", "a preview", "preview"),
  "a diff in pages": taken("diff", "too many files for one diff", "diff"),
  "the contents of a file": taken("parts", "a renamed file", "diffFileContents"),
  "more comments of a thread": taken("parts", "the next comments", "threadComments"),
  labels: taken("parts", "every label", "filterOptions"),
  authors: taken("parts", "every author", "filterOptions"),
  references: taken("parts", "references by number", "filterOptions"),
  "the ticked files": taken("viewed", "two pages of files", "filesViewed"),
  "changed lines by kind": taken("breakdown", "one page of files", "changeBreakdown"),
  "a stack": taken("around", "a stack", "stack"),
  artifacts: taken("around", "reports", "artifacts"),
};
for (const [name, each] of Object.entries(reads)) {
  start();
  choose({ "acme/app": "worker" });
  await read(name, each);
  choose({ "acme/app": "hubot", "acme/tool": "worker" });
  await read(`${name}, as another login`, each);
  choose({ "acme/app": "worker" });
  await read(`${name}, as the first again`, each);
  await service.dispose();
}

writeExpected("logins", recorded);
