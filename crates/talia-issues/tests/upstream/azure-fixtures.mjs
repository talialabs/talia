// What the scripted `az` answers. Organizations, projects and people are
// invented.

const identity = (name) => ({
  displayName: name === "alan" ? "Alan Example" : "Bea Example",
  uniqueName: `${name}@example.test`,
  imageUrl: `https://dev.azure.com/acme/_apis/identities/${name}/avatar`,
});

const PROJECTS = { shop: "Web Shop", tool: "Tool" };
const ORGANIZATION = "https://dev.azure.com/acme";

const item = (id, more = {}, project = PROJECTS.shop) => ({
  id,
  url: `${ORGANIZATION}/_apis/wit/workItems/${id}`,
  fields: {
    "System.Title": `Item ${id}`,
    "System.State": "Active",
    "System.WorkItemType": "Issue",
    "System.TeamProject": project,
    "System.CreatedDate": `2026-01-0${id % 10}T00:00:00.000Z`,
    "System.ChangedDate": `2026-02-0${id % 10}T00:00:00.5Z`,
    "System.CreatedBy": identity("alan"),
    "System.Description": `About ${id}`,
    "System.CommentCount": 2,
    ...more,
  },
});

const BUG = item(7, {
  "System.State": "Resolved",
  "System.WorkItemType": "Bug",
  "System.Description": null,
  "Microsoft.VSTS.TCM.ReproSteps": "Press it",
  "System.Tags": "ui; crash; ui",
  "System.AssignedTo": "Bea Example <bea@example.test>",
  "Microsoft.VSTS.Common.ClosedDate": "2026-02-07T00:00:00Z",
});
const relation = (number) => ({
  rel: "ArtifactLink",
  url: `vstfs:///Git/PullRequestId/p%2Fr%2F${number}`,
});
BUG.relations = [relation(41), relation(42), relation(41), relation(43), { rel: "Hyperlink", url: "https://example.test" }];

const ITEMS = {
  7: BUG,
  8: item(8, {}, PROJECTS.tool),
  9: item(9, { "System.State": "Done", "System.AssignedTo": identity("bea") }),
  10: item(10, { "System.Title": " " }),
};

const TYPES = {
  value: [
    {
      name: "Feature",
      isDisabled: true,
      states: [{ name: "New", category: "Proposed" }],
    },
    {
      name: "Issue",
      isDisabled: false,
      states: [
        { name: "To Do", category: "Proposed" },
        { name: "Active", category: "InProgress" },
        { name: "Done", category: "Completed" },
      ],
    },
    {
      name: "Bug",
      isDisabled: false,
      states: [
        { name: "New", category: "Proposed" },
        { name: "Active", category: "InProgress" },
        { name: "Resolved", category: "Resolved" },
        { name: "Closed", category: "Completed" },
      ],
    },
  ],
};

const COMMENTS = {
  comments: [
    {
      id: 102,
      text: "Second",
      createdDate: "2026-01-03T00:00:00Z",
      createdBy: identity("bea"),
      reactions: [
        { type: "heart", count: 2, isCurrentUserEngaged: true },
        { type: "Like", count: 1 },
        { type: "eyes", count: 1 },
        { type: "smile", count: 0 },
      ],
    },
    { id: 101, text: "First", createdDate: "2026-01-02T00:00:00Z", createdBy: identity("alan") },
    { id: 100, text: "Gone", createdDate: "2026-01-01T00:00:00Z", isDeleted: true },
    { id: "bad" },
  ],
  continuationToken: "older",
};

const change = (oldValue, newValue) => ({ oldValue, newValue });
const UPDATES = {
  value: [
    { id: 1, revisedDate: "2026-01-01T00:00:00Z", fields: { "System.State": change(undefined, "New") } },
    {
      id: 2,
      revisedDate: "9999-01-01T00:00:00Z",
      revisedBy: identity("alan"),
      fields: {
        "System.ChangedDate": change("2026-01-01T00:00:00Z", "2026-01-02T00:00:00Z"),
        "System.State": change("New", "Active"),
        "System.Title": change("Old", " Item 7 "),
        "System.Tags": change("ui; old", "ui; crash"),
        "System.AssignedTo": change(identity("alan"), identity("bea")),
      },
    },
    { id: 3, revisedDate: "2026-01-04T00:00:00Z", fields: { "System.State": change("Active", "Closed") } },
    { id: 4, revisedDate: "2026-01-05T00:00:00Z", fields: { "System.State": change("Closed", "Active") } },
    { id: "bad" },
  ],
};

const PULL = {
  pullRequestId: 41,
  title: "Fix the button",
  status: "completed",
  isDraft: false,
  sourceRefName: "refs/heads/fix",
  targetRefName: "refs/heads/main",
  creationDate: "2026-01-05T00:00:00Z",
  url: `${ORGANIZATION}/_apis/git/repositories/r/pullRequests/41`,
  repository: { name: "site", project: { name: PROJECTS.shop } },
};

const ok = (body) => ({ body });
const failed = (stderr) => ({ code: 1, stderr });

const value = (args, option) => args[args.indexOf(option) + 1];
const has = (args, ...words) => words.every((word, index) => args[index] === word);

export const az = (args, stdin, body) => {
  if (has(args, "devops", "invoke")) {
    const resource = value(args, "--resource");
    const workItem = args.find((arg) => arg.startsWith("workItemId="))?.slice("workItemId=".length);
    switch (resource) {
      case "workitemtypes":
        return ok(TYPES);
      case "wiql": {
        const query = body.query;
        if (query.includes("'explode'")) return failed("boom");
        if (query.includes("'limit'")) return failed("TF400733: the request was blocked");
        if (query.includes("'signed out'")) return failed("Please run 'az login' to setup account.");
        if (query.includes("'none'")) return ok({ workItems: [] });
        if (query.includes("'garbage'")) return { stdout: "{" };
        return ok({ workItems: [{ id: 9 }, { id: 7 }, { id: 10 }, { id: 8 }] });
      }
      case "workitemsbatch":
        return ok({ count: body.ids.length + 1, value: [...body.ids.toSorted().map((id) => ITEMS[id]), { id: "bad" }] });
      case "comments":
        if (args.includes("POST")) return ok({ id: 103 });
        if (args.includes("continuationToken=older")) return ok({ comments: [COMMENTS.comments[1]] });
        return ok(COMMENTS);
      case "updates":
        return ok(UPDATES);
      case "commentsReactions":
        return workItem === "7" ? ok({}) : failed("boom");
      case "tags":
        return ok({ value: [{ name: "ui" }, { name: "crash" }] });
    }
  }
  if (has(args, "devops", "team", "list")) return ok([{ id: "t1" }, { id: "t2" }]);
  if (has(args, "devops", "team", "list-member")) {
    const member = (name, more = {}) => ({ identity: { ...identity(name), ...more } });
    return ok(
      value(args, "--team") === "t1"
        ? [member("alan"), member("bea", { isContainer: false, displayName: " " })]
        : [member("alan"), member("alan", { uniqueName: "ALAN@example.test" }), member("bea", { uniqueName: "group", isContainer: true })],
    );
  }
  if (has(args, "boards", "work-item", "show")) {
    const id = value(args, "--id");
    if (id === "401") {
      return failed("Before you can run Azure DevOps commands, you need to run the login command (az devops login).");
    }
    if (id === "429") return failed("TF400733: the request was blocked");
    return ITEMS[id] ? ok(ITEMS[id]) : failed(`TF401232: Work item ${id} does not exist.`);
  }
  if (has(args, "boards", "work-item", "create")) return ok(item(11, { "System.State": "To Do" }));
  if (has(args, "boards", "work-item", "update")) return ok(item(Number(value(args, "--id"))));
  if (has(args, "repos", "pr", "show")) {
    const id = value(args, "--id");
    if (id === "41") return ok(PULL);
    if (id === "43") return ok({ ...PULL, pullRequestId: 43, repository: null });
    return failed("TF401180: The requested pull request was not found.");
  }
  return failed("unexpected");
};
