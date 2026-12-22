// What the calls that change an issue ask GitHub, and in which order
// (`IssueService` over `GitHubIssueTracker`). Everything is invented.

import { STATUSES, status } from "./fixtures.mjs";
import { writeExpected } from "./lib.mjs";
import { graphql, named, project, record, refusal } from "./service.mjs";

const app = project("app", "Acme/App");
const enterprise = project("other", "Acme/App", { host: "github.example.com" });
const ref = { projectId: "app", tracker: "github", scope: "Acme/App", key: "7" };
const scope = { projectId: "app", tracker: "github", scope: "Acme/App" };

const node = (over = {}) => graphql({ repository: { issue: { id: "I_7", state: "OPEN", stateReason: null, ...over } } });
const noNode = graphql({ repository: { issue: null } });
const statuses = (nodes, issue = { viewerCanSetStatus: true, status: null }) =>
  graphql({ repository: { planningStatuses: nodes === null ? null : { nodes }, issue } });

// GraphQL by operation name, REST by "METHOD /path" with any query left off.
const answers = (byName) => (request) => {
  const key = request.path.endsWith("/graphql") ? named(request) : `${request.method} ${request.path.split("?")[0]}`;
  const answer = byName[key];
  if (answer === undefined) throw new Error(`no answer for ${key}`);
  return typeof answer === "function" ? answer(request.body) : answer;
};

const create = { ...scope, title: "A title", body: "A body", labels: ["bug"], assignees: ["octo"] };
const cases = [
  {
    name: "a new issue",
    github: answers({ "POST /repos/Acme/App/issues": { body: { number: 12, html_url: " https://github.com/Acme/App/issues/12 " } } }),
    steps: [["create", create]],
  },
  {
    name: "a new issue GitHub answers strangely",
    github: answers({ "POST /repos/Acme/App/issues": { body: { number: 12, html_url: "  " } } }),
    steps: [["create", create]],
  },
  {
    name: "a new issue GitHub refuses",
    github: answers({ "POST /repos/Acme/App/issues": { status: 422, body: { message: "Validation Failed" } } }),
    steps: [["create", create]],
  },
  {
    name: "a comment",
    github: answers({
      IssueNodeId: node(),
      "POST /repos/Acme/App/issues/7/comments": { status: 201, body: {} },
    }),
    steps: [
      ["comment", { ...ref, body: "Thanks." }],
      ["comment", { ...ref, body: "  \n " }],
      ["comment", { ...ref, body: "Hidden.", audience: "internal" }],
      ["comment", { ...ref, body: "For all.", audience: "public" }],
    ],
  },
  {
    name: "a comment on a pull request number",
    github: answers({ IssueNodeId: noNode }),
    steps: [["comment", { ...ref, body: "Thanks." }]],
  },
  {
    name: "a comment on another repository",
    github: answers({}),
    steps: [["comment", { ...ref, scope: "Other/Repo", body: "Thanks." }]],
  },
  {
    name: "a new title and labels",
    github: answers({
      IssueNodeId: node(),
      "PATCH /repos/Acme/App/issues/7": { body: { labels: [{ name: "Bug" }, "triage"], assignees: [{ login: "Octo" }] } },
    }),
    steps: [
      ["update", { ...ref, title: "New", body: "Changed", labels: ["bug", "Triage", "BUG"], assignees: ["octo"] }],
      ["update", { ...ref, title: "New" }],
    ],
  },
  {
    name: "labels GitHub did not apply",
    github: answers({ IssueNodeId: node(), "PATCH /repos/Acme/App/issues/7": { body: { labels: [], assignees: [] } } }),
    steps: [
      ["update", { ...ref, labels: ["bug"] }],
      ["update", { ...ref, assignees: ["octo"] }],
      ["update", { ...ref, labels: [] }],
    ],
  },
  {
    name: "nothing to change",
    github: answers({}),
    steps: [["update", ref]],
  },
  {
    name: "a status of the repository",
    github: answers({
      IssueNodeId: node(),
      IssueStatuses: statuses(STATUSES),
      SetIssueStatus: graphql({ setIssueStatus: { clientMutationId: null } }),
      "PATCH /repos/Acme/App/issues/7": { body: {} },
    }),
    steps: [
      ["setState", { ...ref, state: "Doing" }],
      ["setState", { ...ref, state: "Same as another" }],
      ["setState", { ...ref, state: "Open" }],
    ],
  },
  {
    name: "a status with a reason it was not made for",
    github: answers({
      IssueNodeId: node({ state: "CLOSED", stateReason: "COMPLETED" }),
      IssueStatuses: statuses([status("Dropped", "not_planned", "CLOSED", "NOT_PLANNED")]),
    }),
    steps: [["setState", { ...ref, state: "Completed" }]],
  },
  {
    name: "a repository with no statuses",
    github: answers({
      IssueNodeId: node(),
      IssueStatuses: statuses([]),
      "PATCH /repos/Acme/App/issues/7": { body: {} },
    }),
    steps: [
      ["setState", { ...ref, state: "Not planned" }],
      ["setState", { ...ref, state: "Duplicate" }],
      ["setState", { ...ref, state: "Open" }],
      ["setState", { ...ref, state: "Parked" }],
    ],
  },
  {
    name: "statuses refused to the one who sets",
    github: answers({
      IssueNodeId: node(),
      IssueStatuses: refusal("viewerCanSetStatus is not available"),
      "PATCH /repos/Acme/App/issues/7": { body: {} },
    }),
    steps: [["setState", { ...ref, state: "Completed" }]],
  },
  {
    name: "why a closed issue was closed",
    github: answers({
      IssueNodeId: node({ state: "CLOSED", stateReason: "COMPLETED" }),
      IssueStatuses: statuses(null),
      "PATCH /repos/Acme/App/issues/7": { body: {} },
    }),
    steps: [
      ["setState", { ...ref, state: "Not planned" }],
      ["setState", { ...ref, state: "Completed" }],
    ],
  },
  {
    name: "closing on a GitHub of a company",
    projects: [enterprise],
    github: answers({ IssueNodeId: node(), "PATCH /api/v3/repos/Acme/App/issues/7": { body: {} } }),
    steps: [["setState", { ...ref, projectId: "other", host: "github.example.com", state: "Completed" }]],
  },
  {
    name: "a reaction to the issue",
    github: answers({
      IssueNodeId: node(),
      AddReaction: graphql({ addReaction: { reaction: { content: "THUMBS_UP" } } }),
      RemoveReaction: graphql({ removeReaction: { reaction: { content: "ROCKET" } } }),
    }),
    steps: [
      ["react", { ...ref, content: "thumbs-up", reacted: true }],
      ["react", { ...ref, content: "rocket", reacted: false }],
    ],
  },
  {
    name: "a reaction to a comment",
    github: answers({
      IssueCommentScope: graphql({ repository: { issue: { id: "I_7" } }, node: { __typename: "IssueComment", issue: { id: "I_7" } } }),
      AddReaction: graphql({ addReaction: { reaction: { content: "HEART" } } }),
    }),
    steps: [["react", { ...ref, content: "heart", reacted: true, subjectId: "IC_1" }]],
  },
  {
    name: "a comment of another issue",
    github: answers({
      IssueCommentScope: graphql({ repository: { issue: { id: "I_7" } }, node: { __typename: "IssueComment", issue: { id: "I_8" } } }),
    }),
    steps: [["react", { ...ref, content: "heart", reacted: true, subjectId: "IC_1" }]],
  },
  {
    name: "what is no comment at all",
    github: answers({
      IssueCommentScope: graphql({ repository: { issue: { id: "I_7" } }, node: { __typename: "Issue" } }),
    }),
    steps: [["react", { ...ref, content: "heart", reacted: true, subjectId: "I_8" }]],
  },
  {
    name: "a repository that does not let in",
    github: answers({ IssueNodeId: refusal("Resource not accessible by integration") }),
    steps: [["react", { ...ref, content: "eyes", reacted: true }]],
  },
];

const recorded = [];
for (const each of cases) recorded.push(await record(each.name, { projects: each.projects ?? [app], ...each }));
writeExpected("writes", recorded);
process.exit(0);
