// What is asked about a pull request's stack and artifacts, and what
// `PullRequestService` answers. Everything is invented.

import { writeExpected } from "./lib.mjs";
import { project, serve } from "./service.mjs";

const projects = [project("app", "Acme/App")];

const layer = (number, over = {}) => ({ number, head: { ref: `step-${number}` }, ...over });
const summary = {
  id: 91,
  number: 4,
  url: "https://api.github.test/repos/Acme/App/stacks/4",
  html_url: "https://github.com/Acme/App/stacks/4",
  base: { ref: "main" },
  pull_requests: [layer(6), layer(7)],
};
const detailed = {
  number: 4,
  node_id: "ST_4",
  url: "https://api.github.test/repos/Acme/App/stacks/4",
  base: "main",
  pull_requests: [
    layer(6, { title: "First", draft: false, state: "closed", merged_at: "2026-01-02T03:04:05Z", head: { ref: "step-6", sha: "a".repeat(40) } }),
    layer(7, { title: "Second", draft: true, state: "open", merged_at: null }),
    layer(8, { state: "closed" }),
  ],
};

const stacks =
  ({ found = [summary], status = 200 } = {}) =>
  (request) => {
    if (status !== 200) return { status, body: { message: status === 404 ? "Not Found" : "Server Error" } };
    return { body: request.path.endsWith("/stacks/4") ? detailed : found };
  };

const row = (number, type, body, over = {}) => ({
  number,
  name: `report-${number}`,
  type,
  body,
  commit_oid: "c".repeat(40),
  updated_at: "2026-01-02T03:04:05Z",
  updated_by_actor: { login: "builder" },
  ...over,
});
const rows = [
  row(1, "generic", "# Coverage\n\nAll of it."),
  row(2, "embedded_html", "<h1>Report</h1>", { updated_by_actor: null, commit_oid: null }),
  row(3, "generic", "x".repeat(65_537)),
  row(4, "something_else", "plain"),
];
const artifacts =
  ({ next = false, status = 200, body = rows } = {}) =>
  () => {
    if (status !== 200) return { status, body: { message: "Not Found" } };
    return {
      body,
      ...(next ? { headers: { link: '<https://api.github.test/x?page=2>; rel="next"' } } : {}),
    };
  };

// `ws.ts`, `pullRequestsArtifacts`: the reports themselves stay on the server
// until one is asked for.
const shaped = (input) => ({ items, hasNextPage }) => {
  const requested = input.html;
  if (requested) {
    const report = items.find((item) => item.number === requested.number && item.updatedAt === requested.updatedAt);
    return { items: [], hasNextPage, html: report?.html };
  }
  return {
    items: items.map(({ number, name, author, commitSha, markdown, html, updatedAt }) => ({
      number,
      name,
      author,
      commitSha,
      markdown,
      htmlUpdatedAt: html === undefined ? undefined : updatedAt,
    })),
    hasNextPage,
  };
};

const cases = [
  ["a stack", "stack", {}, stacks()],
  ["no stack", "stack", {}, stacks({ found: [] })],
  ["a repository without stacks", "stack", {}, stacks({ status: 404 })],
  ["a stack that cannot be read", "stack", {}, stacks({ status: 500 })],
  ["reports", "artifacts", { page: 1 }, artifacts()],
  ["no reports", "artifacts", { page: 1 }, artifacts({ body: [] })],
  ["a later page of one commit", "artifacts", { page: 2, headSha: "c".repeat(40) }, artifacts({ next: true })],
  ["one report's page", "artifacts", { page: 1, html: { number: 2, updatedAt: "2026-01-02T03:04:05Z" } }, artifacts()],
  ["a report that has changed", "artifacts", { page: 1, html: { number: 2, updatedAt: "2020-01-01T00:00:00Z" } }, artifacts()],
  ["no artifacts here", "artifacts", { page: 1 }, artifacts({ status: 404 })],
];

const recorded = [];
for (const [name, method, over, answer] of cases) {
  const input = { projectId: "app", repository: "Acme/App", number: 7, ...over };
  const service = serve(answer, projects);
  const answered = await service.call((pullRequests) => pullRequests[method](input));
  if (method === "artifacts" && "ok" in answered) answered.ok = shaped(input)(answered.ok);
  recorded.push({ name, method, input, exchanges: service.exchanges(), answer: answered });
  await service.dispose();
}

writeExpected("around", JSON.parse(JSON.stringify(recorded, (key, value) => (key === "cause" ? undefined : value))));
