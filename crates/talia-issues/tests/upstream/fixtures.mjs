// Invented issues, in the shapes upstream's GraphQL client decodes.

export const user = (login, name = null) => ({ __typename: "User", login, avatarUrl: `https://example.test/${login}.png`, name });
export const bot = (login) => ({ __typename: "Bot", login, avatarUrl: "" });
/** A person as `author{__typename login avatarUrl}` answers, with no name. */
export const commenter = (login) => ({ __typename: "User", login, avatarUrl: `https://example.test/${login}.png` });
export const status = (name, key, state = "OPEN", stateReason = null) => ({
  id: `STATUS_${key}`,
  name,
  category: { key, state, stateReason },
});
export const STATUSES = [
  status("Todo", "planned"),
  status("Doing", "started"),
  status("Done", "completed", "CLOSED", "COMPLETED"),
  status("Won't do", "not_planned", "CLOSED", "NOT_PLANNED"),
  status("Same as another", "duplicate", "CLOSED", "DUPLICATE"),
];

export const row = (number, over = {}) => ({
  __typename: "Issue",
  number,
  title: `Issue ${number}`,
  url: `https://github.com/Acme/App/issues/${number}`,
  state: "OPEN",
  stateReason: null,
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: "2026-01-02T00:00:00Z",
  closedAt: null,
  author: user("author-one", "Author One"),
  assignees: { nodes: [{ login: "octo", name: "Octo", avatarUrl: "https://example.test/octo.png" }] },
  labels: { nodes: [{ name: "bug", color: "d73a4a" }, { name: "  ", color: "000000" }] },
  comments: { totalCount: 3 },
  ...over,
});

export const searched = (nodes, next = null) => ({
  search: { pageInfo: { hasNextPage: next !== null, endCursor: next ?? "Y3Vyc29yOjE=" }, nodes },
});

export const group = (content, logins, over = {}) => ({
  content,
  viewerHasReacted: logins.includes("octo"),
  reactors: { totalCount: logins.length, nodes: logins.map((login) => ({ __typename: "User", login })) },
  ...over,
});

export const comment = (id, over = {}) => ({
  __typename: "IssueComment",
  id,
  author: commenter("commenter"),
  body: `Comment ${id}`,
  createdAt: "2026-01-02T10:00:00Z",
  url: `https://github.com/Acme/App/issues/7#${id}`,
  reactionGroups: [group("THUMBS_UP", ["octo", "author-one"]), group("HEART", [])],
  ...over,
});

export const reference = (number, over = {}) => ({
  __typename: "PullRequest",
  number,
  title: `Change ${number}`,
  url: `https://github.com/Acme/App/pull/${number}`,
  state: "OPEN",
  isDraft: false,
  repository: { nameWithOwner: "Acme/App" },
  ...over,
});

export const page = (nodes, next = null) => ({
  pageInfo: { hasNextPage: next !== null, endCursor: next },
  nodes,
});

const event = (__typename, id, over = {}) => ({
  __typename,
  id,
  createdAt: "2026-01-02T11:00:00Z",
  actor: commenter("actor"),
  ...over,
});

export const TIMELINE = [
  event("ClosedEvent", "E1"),
  event("ReopenedEvent", "E2"),
  event("LabeledEvent", "E3", { label: { name: "bug" } }),
  event("UnlabeledEvent", "E4", { label: { name: " " } }),
  event("AssignedEvent", "E5", { assignee: { __typename: "User", login: "octo", name: null } }),
  event("UnassignedEvent", "E6", { assignee: { __typename: "Organization" } }),
  event("RenamedTitleEvent", "E7", { currentTitle: "Issue seven" }),
  event("CrossReferencedEvent", "E8", { source: reference(9) }),
  event("CrossReferencedEvent", "E9", {
    source: { __typename: "Issue", number: 4, url: "https://github.com/Other/Repo/issues/4", repository: { nameWithOwner: "Other/Repo" } },
  }),
  // The pull request that closes the issue, referencing it too.
  event("CrossReferencedEvent", "E10", { actor: null, source: reference(8, { state: "MERGED" }) }),
  event("CrossReferencedEvent", "E11", { source: { __typename: "Commit" } }),
  { __typename: "MentionedEvent" },
];

export const issue = (number, over = {}) => ({
  ...row(number),
  assignees: page(row(number).assignees.nodes),
  labels: page(row(number).labels.nodes),
  body: "The **body**.\n",
  viewerCanUpdate: true,
  viewerCanClose: true,
  viewerCanReopen: false,
  reactionGroups: [group("ROCKET", ["author-one"]), group("EYES", ["octo"])],
  comments: {
    totalCount: 101,
    pageInfo: { hasPreviousPage: true, startCursor: "Y3Vyc29yOjI=" },
    nodes: [comment("IC_1"), comment("IC_2", { author: null, url: "", reactionGroups: null })],
  },
  closedByPullRequestsReferences: page([reference(8, { state: "MERGED" })]),
  timelineItems: { nodes: TIMELINE },
  ...over,
});
