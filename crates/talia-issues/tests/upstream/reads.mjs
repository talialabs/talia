// What the reads of GitHub issues ask GitHub and answer (`IssueService` over
// `GitHubIssueTracker`). Everything is invented.

import { comment, group, issue, page, reference, row, searched, status, STATUSES, user, bot } from "./fixtures.mjs";
import { writeExpected } from "./lib.mjs";
import { graphql, named, project, record, refusal } from "./service.mjs";

const app = project("app", "Acme/App");
const tools = project("tools", "acme/tools");
const open = { state: "open" };

const searches = (answer) => (request) => {
  if (named(request) === "IssueViewer") return graphql({ viewer: { login: "octo" } });
  return answer(request.body.variables, named(request));
};
const perRepository = (byRepository) =>
  searches(({ q }) => byRepository[/repo:(\S+)/.exec(q)[1]] ?? graphql(searched([])));

const at = (updatedAt, createdAt = "2026-01-01T00:00:00Z") => ({ updatedAt, createdAt });

const lists = [
  {
    name: "two repositories, newest first",
    projects: [app, tools],
    github: perRepository({
      "Acme/App": graphql(
        searched(
          [
            row(1, { ...at("2026-01-03T00:00:00Z"), status: STATUSES[1] }),
            row(2, { ...at("2026-01-01T00:00:00Z"), state: "CLOSED", stateReason: "NOT_PLANNED", closedAt: "2026-01-01T00:00:00Z", status: null }),
            { __typename: "PullRequest" },
          ],
          "Y3Vyc29yOjU=",
        ),
      ),
      "acme/tools": graphql(
        searched([
          row(3, { ...at("2026-01-02T00:00:00Z"), author: bot("robot"), state: "CLOSED", stateReason: "COMPLETED", status: null }),
          row(4, { ...at("2026-01-01T00:00:00Z"), author: null, state: "CLOSED", stateReason: "DUPLICATE", assignees: { nodes: null }, labels: null, status: null }),
          row(5, { ...at("2026-01-01T00:00:00+00:00"), state: "CLOSED", stateReason: null, status: null }),
        ]),
      ),
    }),
    steps: [["list", open]],
  },
  {
    name: "narrowed by everything",
    projects: [app],
    github: searches(() => graphql(searched([row(1, { status: null })]))),
    steps: [
      [
        "list",
        {
          state: "closed",
          involvement: "assigned",
          labels: ["needs \"work\"", "a\\b"],
          assignee: "octo",
          query: "  two   words ",
          sort: "created",
          limit: 200,
        },
      ],
      ["list", { state: "all", involvement: "authored", limit: 1 }],
      ["list", { state: "open", involvement: "mentioned" }],
    ],
  },
  {
    name: "carried on where it left off",
    projects: [app, tools],
    github: searches(() => graphql(searched([row(1, { status: null })]))),
    steps: [
      ["list", { ...open, cursors: { "github.com acme/app": "Y3Vyc29yOjU=" } }],
      ["list", { ...open, cursors: {} }],
    ],
  },
  {
    name: "one host, one project, projects left out",
    projects: [app, tools, project("other", "Acme/Other", { host: "github.example.com" })],
    github: searches((_, name) => graphql(searched([row(1, name === "IssueSearchWithStatus" ? { status: null } : {})]))),
    steps: [
      ["list", { ...open, host: "GitHub.Example.com" }],
      ["list", { ...open, host: "gitlab.com" }],
      ["list", { ...open, projectId: "other" }],
      ["list", { ...open, projectId: "nothing" }],
      ["list", { ...open, excludeProjectIds: ["app", "other"], projectId: undefined }],
    ],
  },
  {
    name: "worktrees, a fork and hosts nothing reads",
    projects: [
      app,
      project("app-again", "Acme/App"),
      project("fork", "me/app", { origin: "Acme/App" }),
      project("elsewhere", "group/thing", { host: "gitlab.example.org", provider: "gitlab" }),
      project("unheard", "a/b", { host: "code.example.org", provider: "unknown" }),
      project("plain", null),
    ],
    github: perRepository({
      "me/app": { body: { errors: [{ type: "SERVICE_UNAVAILABLE", message: "Something is down" }], data: null } },
      "Acme/App": graphql(searched([row(1, { status: null })])),
    }),
    steps: [["list", open]],
  },
  {
    name: "a login GitHub refuses",
    projects: [app, tools],
    github: () => ({ status: 401, body: { message: "Bad credentials" } }),
    steps: [
      ["list", open],
      ["list", { ...open, involvement: "assigned" }],
    ],
  },
  {
    name: "one repository out of reach",
    projects: [app, tools],
    github: perRepository({
      "Acme/App": { status: 404, body: { message: "Not Found" } },
      "acme/tools": graphql(searched([row(1, { status: null })])),
    }),
    steps: [["list", open]],
  },
  {
    name: "statuses refused",
    projects: [app],
    github: searches((_, name) =>
      name === "IssueSearchWithStatus"
        ? refusal("Field 'status' doesn't exist on type 'Issue'", "undefinedField", ["query", "search", "nodes", "status"])
        : graphql(searched([row(1)])),
    ),
    steps: [["list", open]],
  },
  {
    name: "a rate limit",
    projects: [app],
    github: () => ({
      status: 403,
      headers: { "x-ratelimit-remaining": "0", "x-ratelimit-reset": "1700000600", "x-ratelimit-resource": "graphql" },
      body: { message: "API rate limit exceeded" },
    }),
    steps: [["list", open]],
  },
  {
    name: "an answer that is no search",
    projects: [app],
    github: () => graphql({ search: null }),
    steps: [["list", open]],
  },
];

const ref = { projectId: "app", tracker: "github", scope: "Acme/App", key: "7" };
const statuses = { nodes: STATUSES };
const viewed = (issueNode, repository = {}) =>
  graphql({ viewer: { login: "octo" }, repository: { viewerPermission: "WRITE", issue: issueNode, ...repository } });
const reads = (answers) => (request) => {
  const answer = answers[named(request)];
  if (answer === undefined) throw new Error(`no answer for ${named(request)}`);
  return typeof answer === "function" ? answer(request.body.variables) : answer;
};
const enterprise = project("other", "Acme/App", { host: "github.example.com" });

const details = [
  {
    name: "an issue with statuses",
    github: reads({
      IssueDetailWithStatus: viewed(issue(7, { status: STATUSES[1], viewerCanSetStatus: false }), { planningStatuses: statuses }),
    }),
    steps: [["detail", ref]],
  },
  {
    name: "a repository without statuses",
    github: reads({
      IssueDetailWithStatus: viewed(
        issue(7, { status: null, viewerCanSetStatus: true, state: "CLOSED", stateReason: "COMPLETED", closedAt: "2026-01-03T00:00:00Z", viewerCanReopen: false }),
        { planningStatuses: null, viewerPermission: "READ" },
      ),
    }),
    steps: [["detail", ref]],
  },
  {
    name: "statuses refused for an issue",
    github: reads({
      IssueDetailWithStatus: refusal("You cannot read planningStatuses of this repository"),
      IssueDetail: viewed(issue(7, { viewerCanUpdate: false }), { viewerPermission: "TRIAGE" }),
    }),
    steps: [["detail", ref]],
  },
  {
    name: "on a GitHub of a company",
    projects: [enterprise],
    github: reads({ IssueDetail: viewed(issue(7, { comments: { totalCount: 0, pageInfo: { hasPreviousPage: false, startCursor: null }, nodes: [] }, timelineItems: { nodes: [] }, closedByPullRequestsReferences: null })) }),
    steps: [["detail", { ...ref, projectId: "other", host: "github.example.com" }]],
  },
  {
    name: "more labels, people and pull requests than one page",
    github: reads({
      IssueDetailWithStatus: viewed(
        issue(7, {
          status: null,
          viewerCanSetStatus: true,
          labels: page([{ name: "one", color: "111111" }], "L1"),
          assignees: page([{ login: "a", name: null, avatarUrl: "" }], "A1"),
          closedByPullRequestsReferences: page([reference(8)], "C1"),
        }),
        { planningStatuses: null },
      ),
      IssueCollections: ({ labelsCursor, assigneesCursor, closingPullRequestsCursor }) =>
        graphql({
          repository: {
            issue: {
              ...(labelsCursor === "L1" ? { labels: page([{ name: "two", color: "222222" }], "L2") } : {}),
              ...(labelsCursor === "L2" ? { labels: page([{ name: "three", color: "333333" }]) } : {}),
              ...(assigneesCursor === null ? {} : { assignees: page([{ login: "b", name: "B", avatarUrl: "u" }]) }),
              ...(closingPullRequestsCursor === null ? {} : { closedByPullRequestsReferences: page([reference(12)]) }),
            },
          },
        }),
    }),
    steps: [["detail", ref]],
  },
  {
    name: "pages that do not move",
    github: reads({
      IssueDetailWithStatus: viewed(issue(7, { status: null, viewerCanSetStatus: true, labels: page([], "L1") }), { planningStatuses: null }),
      IssueCollections: graphql({ repository: { issue: { labels: page([], "L1") } } }),
    }),
    steps: [["detail", ref]],
  },
  {
    name: "no such issue",
    github: reads({
      IssueDetailWithStatus: viewed(null, { planningStatuses: null }),
    }),
    steps: [
      ["detail", ref],
      ["detail", { ...ref, key: "seven" }],
      ["detail", { ...ref, key: "007" }],
      ["detail", { ...ref, key: "2147483648" }],
      ["detail", { ...ref, scope: "Acme" }],
      ["detail", { ...ref, scope: "Acme/.." }],
    ],
  },
  {
    name: "GitHub says there is none",
    github: reads({
      IssueDetailWithStatus: refusal("Could not resolve to an Issue with the number of 7.", "NOT_FOUND"),
    }),
    steps: [["detail", ref]],
  },
  {
    name: "another repository, and a tracker the project has not",
    github: reads({
      IssueDetailWithStatus: viewed(issue(7, { status: null, viewerCanSetStatus: true }), { planningStatuses: null }),
    }),
    steps: [
      ["detail", { ...ref, scope: "Other/Repo" }],
      ["detail", { ...ref, scope: "acme/app" }],
      ["detail", { ...ref, tracker: "gitlab" }],
      ["detail", { ...ref, host: "github.example.com" }],
      ["detail", { ...ref, projectId: "nothing" }],
      ["create", { projectId: "app", tracker: "github", scope: "Other/Repo", title: "T", body: "", labels: [], assignees: [] }],
    ],
  },
];

const comments = [
  {
    name: "older comments",
    github: reads({
      IssueComments: graphql({
        viewer: { login: "octo" },
        repository: {
          issue: {
            comments: {
              pageInfo: { hasPreviousPage: true, startCursor: "Y3Vyc29yOjM=" },
              nodes: [comment("IC_0", { reactionGroups: [group("LAUGH", ["OCTO", "x"]), group("UNHEARD", ["x"])] }), null],
            },
          },
        },
      }),
    }),
    steps: [["comments", { ...ref, cursor: "Y3Vyc29yOjI=" }]],
  },
  {
    name: "comments of no issue",
    github: reads({ IssueComments: graphql({ viewer: { login: "octo" }, repository: { issue: null } }) }),
    steps: [["comments", { ...ref, cursor: "x" }]],
  },
  {
    name: "a tracker without batched summaries",
    github: reads({}),
    steps: [["summaries", { projectId: "app", tracker: "github", scope: "Acme/App", keys: ["7"] }]],
  },
];

const scope = { projectId: "app", tracker: "github", scope: "Acme/App" };
const template = (filename, over = {}) => ({
  filename,
  name: `Name of ${filename}`,
  about: "About",
  title: "Title: ",
  body: "Body\n",
  assignees: { nodes: [{ login: "octo" }, null] },
  labels: { nodes: [{ name: "bug" }] },
  ...over,
});
const blob = (name, text, over = {}) => ({ name, object: { __typename: "Blob", text, isTruncated: false, ...over } });
const FORM = `name: " Bug report "
description: Something is wrong
title: "[Bug] "
labels: bug, triage
assignees:
  - octo
  - 7
  - true
body:
  - type: markdown
    attributes:
      value: Thanks for the report.
  - type: input
    id: version
    attributes:
      label: Version
      description: Which one?
      placeholder: |
        1.2.3
        or newer
    validations:
      required: true
  - type: textarea
    attributes:
      label: Log
      render: shell
      value: 1.50
    validations:
      accept: ".log,.txt"
  - type: dropdown
    id: system
    attributes:
      multiple: true
      default: 1
      options:
        - Linux
        - macOS
        - 11
  - type: dropdown
    attributes:
      label: One
      default: [0]
      options: [yes, no]
  - type: checkboxes
    attributes:
      label: Checks
      options:
        - label: I searched
          required: true
        - label: I am sure
        - plain
  - type: upload
`;
const directory = (entries) => ({ __typename: "Tree", entries });
const templates = [
  {
    name: "templates and forms",
    github: reads({
      IssueTemplates: graphql({
        repository: {
          templateDirectory: directory([
            blob("bug.yml", FORM),
            blob("feature.yaml", "name: Feature\ndescription: New\nbody: []\ntitle:\nlabels:\n"),
            blob("broken.yml", "name: [unclosed\n"),
            blob("odd.yml", "name: Odd\ndescription: 5\nbody: []\n"),
            blob("notes.md", "not yaml"),
            blob("config.yml", "blank_issues_enabled: false\ncontact_links: []\n"),
          ]),
          issueTemplates: [template("old.md"), template(".github/ISSUE_TEMPLATE/bug.yml", { about: null, title: null, body: null }), template("  ")],
        },
      }),
    }),
    steps: [["templates", scope]],
  },
  {
    name: "no templates",
    github: reads({ IssueTemplates: graphql({ repository: { templateDirectory: null, issueTemplates: null } }) }),
    steps: [["templates", scope]],
  },
  {
    name: "an empty configuration",
    github: reads({
      IssueTemplates: graphql({ repository: { templateDirectory: directory([blob("config.yaml", "")]), issueTemplates: [] } }),
    }),
    steps: [["templates", scope]],
  },
  {
    name: "a configuration nobody can read",
    github: reads({
      IssueTemplates: graphql({ repository: { templateDirectory: directory([blob("config.yml", "blank_issues_enabled: maybe\n")]), issueTemplates: [] } }),
    }),
    steps: [["templates", scope]],
  },
  {
    name: "a template GitHub cut short",
    github: reads({
      IssueTemplates: graphql({ repository: { templateDirectory: directory([blob("bug.yml", "name:", { isTruncated: true })]), issueTemplates: [] } }),
    }),
    steps: [["templates", scope]],
  },
  {
    name: "templates of no repository",
    github: reads({ IssueTemplates: graphql({ repository: null }) }),
    steps: [["templates", scope]],
  },
];

const person = (login, name = null) => ({ login, name, avatarUrl: "" });
const candidates = [
  {
    name: "labels and people",
    github: reads({
      IssueCandidates: graphql({
        repository: {
          labels: { pageInfo: { hasNextPage: false }, nodes: [{ name: "bug", color: "d73a4a", description: null }, null] },
          assignableUsers: { pageInfo: { hasNextPage: true }, nodes: [person("octo", "Octo"), person(" ")] },
        },
      }),
    }),
    steps: [["candidates", { ...scope, query: "  oc " }]],
  },
  {
    name: "candidates of no repository",
    github: reads({ IssueCandidates: graphql({ repository: null }) }),
    steps: [["candidates", scope]],
  },
];

for (const [file, cases, projects] of [
  ["list", lists],
  ["detail", details, [app]],
  ["comments", comments, [app]],
  ["templates", templates, [app]],
  ["candidates", candidates, [app]],
]) {
  const recorded = [];
  for (const each of cases) recorded.push(await record(each.name, { projects, ...each }));
  writeExpected(file, recorded);
}
process.exit(0);
