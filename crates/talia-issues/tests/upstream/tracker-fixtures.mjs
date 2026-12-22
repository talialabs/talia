// What the invented Linear workspace and Jira site answer. No real tracker, key
// or person.

export const LINEAR_KEY = "lin_api_invented_1";
export const LINEAR_KEY_2 = "lin_api_invented_2";
export const JIRA_KEY = "jira-invented-token";
export const JIRA_SITE = "https://acme.atlassian.net";

const ada = { id: "u1", name: "Ada Lovelace", displayName: "ada", email: "ada@example.com", avatarUrl: null };
const bob = { id: "u2", name: "Bob", displayName: "bob", email: "bob@example.com", avatarUrl: "https://example.com/bob.png" };
const bot = { name: "github", userDisplayName: "GitHub", avatarUrl: null };

const state = (id, name, type, position) => ({ id, name, type, position });
const STATES = [
  state("s-done", "Done", "completed", 3),
  state("s-todo", "Todo", "unstarted", 1),
  state("s-progress", "In Progress", "started", 2),
  state("s-cancel", "Canceled", "canceled", 4),
  state("s-back", "Backlog", "backlog", 0),
];
const bug = { id: "l-bug", name: "bug", color: "#eb5757" };
const ui = { id: "l-ui", name: "UI", color: "#4ea7fc" };
const infra = { id: "l-infra", name: "infra", color: "#bec2c8" };

const issue = (identifier, over = {}) => ({
  id: `id-${identifier}`,
  identifier,
  number: Number(identifier.split("-")[1]),
  title: `Title of ${identifier}`,
  url: `https://linear.app/acme/issue/${identifier}/title`,
  createdAt: "2026-03-01T10:00:00.000Z",
  updatedAt: "2026-03-05T10:00:00.000Z",
  completedAt: null,
  canceledAt: null,
  state: state("s-todo", "Todo", "unstarted", 1),
  team: { key: identifier.split("-")[0] },
  creator: ada,
  botActor: null,
  assignee: bob,
  labels: { nodes: [bug] },
  ...over,
});

const reaction = (id, emoji, user) => ({ id, emoji, user });
const comment = (id, over = {}) => ({
  id,
  body: `Comment ${id}`,
  createdAt: "2026-03-02T10:00:00.000Z",
  url: `https://linear.app/acme/issue/ENG-7#comment-${id}`,
  user: bob,
  botActor: null,
  reactions: [],
  ...over,
});

const history = (id, over) => ({
  id,
  createdAt: "2026-03-03T10:00:00.000Z",
  actor: ada,
  botActor: null,
  fromState: null,
  toState: null,
  fromAssignee: null,
  toAssignee: null,
  addedLabels: null,
  removedLabels: null,
  fromTitle: null,
  toTitle: null,
  ...over,
});

const detail = {
  ...issue("ENG-7"),
  allLabels: { nodes: [bug, ui] },
  description: "The body of seven.",
  team: { key: "ENG", states: { nodes: STATES } },
  comments: {
    nodes: [
      comment("c1", { reactions: [reaction("r1", "+1", ada), reaction("r2", "👍", bob), reaction("r3", "🤖", bob)] }),
      comment("c2", { user: null, botActor: bot, body: "From the bot" }),
    ],
    pageInfo: { hasNextPage: true, endCursor: "c2" },
  },
  reactions: [reaction("r4", "tada", bob), reaction("r5", "heart", null)],
  attachments: {
    nodes: [
      { url: "https://github.com/acme/app/pull/3", title: " Fix seven ", sourceType: "github", metadata: { status: "merged" } },
      { url: "https://github.com/acme/app/pull/3", title: "again", sourceType: "github", metadata: {} },
      { url: "https://gitlab.com/acme/group/app/-/merge_requests/9", title: "", sourceType: "gitlab", metadata: { draft: true } },
      { url: "https://example.com/doc", title: "A document", sourceType: null, metadata: {} },
    ],
  },
  history: {
    nodes: [
      history("h1", { fromState: STATES[1], toState: STATES[0] }),
      history("h2", { actor: null, botActor: bot, fromState: STATES[0], toState: STATES[2] }),
      history("h3", { fromState: STATES[1], toState: STATES[2], addedLabels: [ui], removedLabels: [infra] }),
      history("h4", { fromAssignee: ada, toAssignee: bob, fromTitle: "Old", toTitle: "New" }),
    ],
  },
};

const page = (nodes, hasNextPage = false, endCursor = null) => ({ nodes, pageInfo: { hasNextPage, endCursor } });

const team = {
  id: "t-eng",
  key: "ENG",
  name: "Engineering",
  states: page(STATES),
  labels: page([{ ...bug, description: "Broken" }, { ...ui, description: null }]),
  members: page([ada, bob]),
  templates: {
    nodes: [
      { id: "tm1", name: "Bug report", description: "A bug", content: "## Steps", type: "issue", hasFormFields: false, templateData: JSON.stringify({ title: "Bug: ", labelIds: ["l-bug", "l-gone"], assigneeId: "u2" }) },
      { id: "tm2", name: "Form", description: null, content: null, type: "issue", hasFormFields: true, templateData: "{}" },
      { id: "tm3", name: "Object", description: null, content: null, type: "issue", hasFormFields: false, templateData: { description: "From data", title: null } },
      { id: "tm4", name: "Rich", description: "Rich", content: null, type: "issue", hasFormFields: false, templateData: JSON.stringify({ descriptionData: { type: "doc" } }) },
      { id: "tm5", name: "A project", description: null, content: "x", type: "project", hasFormFields: false, templateData: "not json" },
    ],
  },
};

const viewer = (user) => ({
  viewer: user,
  organization: { urlKey: "acme" },
  teams: { nodes: [{ id: "t-eng", key: "ENG", name: "Engineering" }, { id: "t-ops", key: "OPS", name: "Operations" }] },
});

const data = (value) => ({ body: { data: value } });

export const linear = (seen) => {
  const key = seen.authorization;
  if (key !== LINEAR_KEY && key !== LINEAR_KEY_2) {
    return { status: 401, body: { errors: [{ message: `Authentication required for ${key}`, extensions: { code: "AUTHENTICATION_ERROR" } }] } };
  }
  const { operationName: name, variables } = seen.body;
  switch (name) {
    case "T3Viewer":
      return data(viewer(key === LINEAR_KEY ? ada : bob));
    case "T3Issues": {
      const scope = variables.filter.team.key.eq;
      if (scope === "OPS") return data({ issues: page([issue("OPS-1", { updatedAt: "2026-03-09T10:00:00.000Z", assignee: null, labels: { nodes: [] }, creator: null, botActor: bot })]) });
      return data({
        issues: page(
          [
            issue("ENG-7"),
            issue("ENG-6", { updatedAt: "2026-03-04T10:00:00.000Z", state: STATES[3], canceledAt: "2026-03-04T10:00:00.000Z" }),
          ],
          true,
          "next-eng",
        ),
      });
    }
    case "T3Issue":
      if (variables.id === "ENG-404") {
        return { body: { errors: [{ message: "Entity not found: Issue", extensions: { code: "INPUT_ERROR" } }] } };
      }
      if (variables.id === "ENG-429") {
        return { status: 429, headers: { "x-ratelimit-requests-reset": "1800000000000" }, body: { errors: [{ message: "slow down", extensions: { code: "RATELIMITED" } }] } };
      }
      return data({ issue: variables.id.startsWith("OPS") ? { ...detail, identifier: "OPS-1", team: { key: "OPS", states: { nodes: STATES } } } : detail });
    case "T3Comments":
      return data({ issue: { comments: page([comment("c3", { reactions: [reaction("r6", "eyes", ada)] })]) } });
    case "T3Team":
      return data(
        variables.key === "ENG"
          ? { teams: { nodes: [team] }, issueLabels: page([{ ...infra, description: null }]) }
          : { teams: { nodes: [] }, issueLabels: page([]) },
      );
    case "T3IssueCreate":
      return data({ issueCreate: { success: true, issue: { identifier: "ENG-8", url: "https://linear.app/acme/issue/ENG-8/new" } } });
    case "T3IssueUpdate":
      return data({ issueUpdate: { success: variables.input.title !== "refused" } });
    case "T3CommentCreate":
      return data({ commentCreate: { success: true } });
    case "T3ReactionCreate":
      return data({ reactionCreate: { success: true } });
    case "T3ReactionDelete":
      return data({ reactionDelete: { success: true } });
    case "T3IssueReactions":
      return data({ issue: { reactions: [reaction("r4", "tada", bob), reaction("r9", "🎉", ada)] } });
    case "T3CommentReactions":
      return data({ comment: { issue: { id: "id-ENG-7" }, reactions: [reaction("r2", "👍", ada)] } });
    default:
      throw new Error(`Linear was asked ${name}`);
  }
};

const grace = { accountId: "a1", displayName: "Grace Hopper", emailAddress: "grace@example.com", accountType: "atlassian", avatarUrls: { "48x48": "https://example.com/grace.png" } };
const alan = { accountId: "a2", displayName: "Alan", accountType: "atlassian" };
const app = { accountId: "a3", displayName: "Automation", accountType: "app" };

const status = (name, key) => ({ name, statusCategory: { key } });
const TODO = status("To Do", "new");
const DOING = status("In Progress", "indeterminate");
const DONE = status("Done", "done");

export const ADF = {
  type: "doc",
  version: 1,
  content: [
    { type: "heading", attrs: { level: 2 }, content: [{ type: "text", text: "Title #" }] },
    {
      type: "paragraph",
      content: [
        { type: "text", text: "Some " },
        { type: "text", text: " bold ", marks: [{ type: "strong" }] },
        { type: "text", text: "and_under_scored [x] * <b> & ~", marks: [] },
        { type: "hardBreak" },
        { type: "text", text: "# not a heading, 1. not a list" },
        { type: "text", text: "`tick`", marks: [{ type: "code" }] },
        { type: "text", text: "a link", marks: [{ type: "link", attrs: { href: "https://example.com/a (b)" } }, { type: "em" }] },
      ],
    },
    { type: "bulletList", content: [{ type: "listItem", content: [{ type: "paragraph", content: [{ type: "text", text: "one" }] }, { type: "orderedList", attrs: { order: 3 }, content: [{ type: "listItem", content: [{ type: "paragraph", content: [{ type: "text", text: "three" }] }] }] }] }] },
    { type: "taskList", content: [{ type: "taskItem", attrs: { state: "DONE" }, content: [{ type: "text", text: "done" }] }, { type: "taskItem", attrs: { state: "TODO" }, content: [{ type: "text", text: "to do" }] }] },
    { type: "codeBlock", attrs: { language: "rs" }, content: [{ type: "text", text: "let a = ```;" }] },
    { type: "blockquote", content: [{ type: "paragraph", content: [{ type: "text", text: "quoted" }] }, { type: "paragraph", content: [{ type: "text", text: "twice" }] }] },
    { type: "rule" },
    { type: "table", content: [{ type: "tableRow", content: [{ type: "tableHeader", content: [{ type: "paragraph", content: [{ type: "text", text: "a|b" }] }] }, { type: "tableHeader", content: [{ type: "paragraph", content: [{ type: "text", text: "c" }] }] }] }, { type: "tableRow", content: [{ type: "tableCell", content: [{ type: "paragraph", content: [{ type: "text", text: "d" }] }] }] }] },
    { type: "expand", attrs: { title: "More" }, content: [{ type: "paragraph", content: [{ type: "mention", attrs: { text: "@Alan" } }, { type: "emoji", attrs: { shortName: ":smile:" } }, { type: "status", attrs: { text: "OPEN" } }, { type: "date", attrs: { timestamp: "1772360000000" } }, { type: "inlineCard", attrs: { url: "https://example.com/card" } }, { type: "mediaInline", attrs: {} }] }] },
    { type: "mediaSingle", content: [{ type: "media", attrs: {} }] },
    { type: "blockCard", attrs: { url: "https://example.com/block" } },
    { type: "somethingNew", content: [{ type: "paragraph", content: [{ type: "text", text: "inside" }] }] },
  ],
};

const jiraIssue = (key, over = {}, fields = {}) => ({
  id: `10${key.split("-")[1]}`,
  key,
  fields: {
    summary: `Summary of ${key}`,
    status: TODO,
    project: { key: "ENG", projectTypeKey: "software" },
    reporter: grace,
    assignee: alan,
    labels: ["bug"],
    created: "2026-02-01T09:00:00.000+0100",
    updated: "2026-03-06T09:00:00.000+0100",
    resolutiondate: null,
    ...fields,
  },
  ...over,
});

const plainAdf = { type: "doc", version: 1, content: [{ type: "paragraph", content: [{ type: "text", text: "Plain." }] }] };

const details = {
  "ENG-3": jiraIssue(
    "ENG-3",
    {
      transitions: [
        { id: "31", name: "Finish", to: DONE },
        { id: "21", name: "Start", to: DOING },
        { id: "41", name: "Cancel", to: status("Done", "done") },
        { id: "11", name: "Reset", to: TODO },
      ],
      changelog: {
        histories: [
          { id: "90", author: grace, created: "2026-02-02T09:00:00.000+0000", items: [{ field: "status", fromString: "To Do", toString: "Done" }, { field: "resolution", fromString: null, toString: "Fixed" }] },
          { id: "91", author: null, created: "2026-02-03T09:00:00.000+0000", items: [{ field: "status", fromString: "Done", toString: "To Do" }, { field: "resolution", fromString: "Fixed", toString: null }] },
          { id: "92", author: app, created: "2026-02-04T09:00:00.000+0000", items: [{ field: "status", fromString: "To Do", toString: "In Progress" }, { field: "labels", fromString: "old bug", toString: "bug new" }, { field: "assignee", fromString: "Grace Hopper", toString: "Alan" }, { field: "summary", fromString: "a", toString: "b" }, { field: "priority", fromString: "a", toString: "b" }] },
        ],
      },
    },
    { description: ADF },
  ),
  "ENG-4": jiraIssue("ENG-4", { transitions: [] }, { description: plainAdf, status: DONE, resolutiondate: "2026-03-01T12:00:00.000+0100", assignee: null, reporter: app, labels: null }),
};

const jiraComment = (id, over = {}) => ({ id, author: alan, body: plainAdf, created: "2026-02-05T09:00:00.000+0000", ...over });

export const jira = (seen) => {
  const basic = `Basic ${Buffer.from(`grace@example.com:${JIRA_KEY}`).toString("base64")}`;
  const url = new URL(seen.url);
  if (seen.authorization !== basic) {
    return { status: 401, body: { errorMessages: ["nope"] } };
  }
  const path = url.pathname.replace("/rest/api/3", "");
  const at = Number(url.searchParams.get("startAt") ?? 0);
  const route = `${seen.method} ${path}`;
  if (route === "GET /myself") return { body: grace };
  if (route === "GET /project/search") return { body: { values: at === 0 ? [{ key: "ENG", name: "Engineering" }, { key: " ", name: "blank" }] : [] } };
  if (route === "POST /search/jql") {
    if (seen.body.jql.includes('key = "ENG-999"')) return { status: 400, body: { errorMessages: ["An issue with key 'ENG-999' does not exist."] } };
    return { body: { issues: [jiraIssue("ENG-3"), jiraIssue("ENG-4", {}, { status: DONE, resolutiondate: "2026-03-01T12:00:00.000+0100" })], nextPageToken: "tok-2" } };
  }
  if (route === "GET /issue/ENG-404") return { status: 404, body: { errorMessages: ["Issue does not exist or you do not have permission to see it."] } };
  if (route === "GET /issue/ENG-403") return { status: 403, body: "<html>" };
  if (route === "GET /issue/ENG-429") return { status: 429, headers: { "retry-after": "30" }, body: {} };
  const one = /^GET \/issue\/(ENG-\d+)$/.exec(route);
  if (one) {
    const found = details[one[1]];
    if (url.searchParams.get("fields") === "project") return { body: { fields: { project: found.fields.project } } };
    return { body: found };
  }
  if (/^GET \/issue\/ENG-\d+\/comment$/.test(route)) {
    return { body: { total: 3, comments: at === 0 ? [jiraComment("701", { jsdPublic: false }), jiraComment("700", { author: null, body: null })] : [jiraComment("699")] } };
  }
  if (route === "GET /mypermissions") return { body: { permissions: { TRANSITION_ISSUES: { havePermission: true }, ADD_COMMENTS: { havePermission: true }, EDIT_ISSUES: { havePermission: false } } } };
  if (route === "GET /issue/createmeta/ENG/issuetypes") return { body: { issueTypes: [{ id: "1", name: "Sub-task", subtask: true }, { id: "2", name: "Task" }] } };
  if (route === "POST /issue") return { body: { key: "ENG-9" } };
  if (/^PUT \/issue\/ENG-\d+$/.test(route)) return { status: 204, body: null };
  if (/^POST \/issue\/ENG-\d+\/transitions$/.test(route)) return { status: 204, body: null };
  if (/^POST \/issue\/ENG-\d+\/comment$/.test(route)) return { status: 201, body: { id: "702" } };
  if (route === "GET /label") return { body: { values: at === 0 ? ["bug", "new", " "] : [] } };
  if (route === "GET /user/assignable/search") {
    const query = url.searchParams.get("query");
    if (url.searchParams.get("accountId") !== null) return { body: [] };
    return { body: at === 0 ? (query === "gra" ? [grace] : [grace, alan, app]) : [] };
  }
  if (route === "GET /user/search") return { body: url.searchParams.get("query").toLowerCase().startsWith("alan") ? [alan] : [] };
  throw new Error(`Jira was asked ${route}`);
};
