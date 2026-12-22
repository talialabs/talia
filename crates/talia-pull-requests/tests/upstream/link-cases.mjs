// The decisions about a thread's pull requests that tests/it/links.rs compares
// with, for tools/upstream-decide. Run record.sh links after changing them.
const threadId = "thread:example";
const projectId = "project:example";
const root = "/workspace-of-the-project";
const model = { instanceId: "claudeAgent", model: "claude-opus-5-5" };

const command = (type, extra = {}) => ({ type, commandId: "command:decide", threadId, ...extra });
const step = (type, extra = {}, id = type) => ({
  dispatch: command(type, { commandId: `command:${id}`, ...extra }),
});

const project = [
  { project: projectId },
  {
    sql: `UPDATE projection_projects SET workspace_root = '${root}' WHERE project_id = '${projectId}'`,
  },
];
const create = {
  dispatch: command("thread.create", {
    commandId: "command:create",
    projectId,
    title: "Example",
    modelSelection: model,
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: "feature/one",
    worktreePath: null,
    createdBy: "user",
    creationSource: "web",
  }),
};
const later = { advance: 1000 };
const fresh = [...project, create, later];

const url = (number, repository = "example/repo") =>
  `https://github.com/${repository}/pull/${number}`;
const key = (number, repository = "example/repo") => ({
  host: "github.com",
  repository,
  number,
});
const linkWith = (number, extra = {}, repository = "example/repo") => ({
  ...key(number, repository),
  url: url(number, repository),
  source: "manual",
  ...extra,
});
const link = (number, extra, repository, id = `link:${number}`) =>
  step("thread.pull-request.link", linkWith(number, extra, repository), id);
const unlink = (number) => step("thread.pull-request.unlink", key(number), `unlink:${number}`);
const linked = (number, repository = "example/repo") => ({
  projectId,
  repository,
  number,
  url: url(number, repository),
});

// The state a sync expects, and what it writes.
const sync = (branchPullRequest, extra = {}, expected = {}) => ({
  projectId,
  snapshotSequence: 1000,
  expected: {
    workspaceRoot: root,
    branch: "feature/one",
    worktreePath: null,
    linkedPullRequest: null,
    branchPullRequest: null,
    ...expected,
  },
  branchPullRequest,
  ...extra,
});
const onBranch = [
  ...fresh,
  step("thread.pull-request.sync", sync(linked(5)), "sync:branch"),
  later,
];

const snapshot = {
  state: "open",
  title: "Add the thing",
  headBranch: "feature/one",
  baseBranch: "main",
  isDraft: false,
  updatedAt: "2026-01-02T03:04:05Z",
  syncedAt: "2026-01-02T03:05:00.000Z",
};
const stack = {
  kind: "native",
  id: "stack-1",
  number: 1,
  url: "https://github.com/example/repo/stacks/1",
  base: "main",
  layers: [{ number: 7, headBranch: "feature/one", state: "open" }],
};
const linkSync = (number, extra = {}) =>
  command("thread.pull-request-link.sync", { ...key(number), snapshot, stack: null, ...extra });

const once = [...fresh, link(7), later];
const unlinked = [...once, unlink(7), later];

const decide = (name, prepare, type, extra = {}) => ({
  name,
  prepare,
  command: command(type, extra),
});
const linking = (name, prepare, number, extra, repository) =>
  decide(name, prepare, "thread.pull-request.link", linkWith(number, extra, repository));

export default [
  linking("link-first", fresh, 7),
  linking("link-again", once, 7),
  linking("link-second", once, 8, { source: "agent", repositoryWebUrl: "https://github.com/example/repo" }),
  linking("link-same-url", once, 8, { url: url(7) }),
  linking("link-null-web", fresh, 7, { repositoryWebUrl: null }),
  linking("link-shouting", once, 7, { repository: "Example/Repo" }),
  linking("link-escaped", fresh, 3, {}, "Example/a%20(b)"),
  linking("link-nested", fresh, 4, {
    host: "gitlab.com",
    url: "https://gitlab.com/group/sub/project/-/merge_requests/4",
  }, "group/sub/project"),
  linking("link-keeps-branch", onBranch, 7),
  linking("link-created-same-repository", onBranch, 7, { source: "created" }),
  linking("link-created-elsewhere", onBranch, 7, { source: "created" }, "example/other"),
  linking("link-agent-on-branch", onBranch, 7, { source: "agent" }),
  linking("link-the-branch-one", onBranch, 5),
  linking("link-second-on-branch", [...onBranch, link(7), later], 8),
  decide("unlink", once, "thread.pull-request.unlink", key(7)),
  decide("unlink-unknown", once, "thread.pull-request.unlink", key(9)),
  decide(
    "unlink-watched",
    [...once, step("thread.pull-request.watch", { ...key(7), watching: true }, "watch"), later],
    "thread.pull-request.unlink",
    key(7),
  ),
  linking("relink-dismissed", unlinked, 7),
  linking("relink-by-stack", unlinked, 7, { source: "stack" }),
  linking("relink-watched", [
    ...once,
    step("thread.pull-request.watch", { ...key(7), watching: true }, "watch"),
    unlink(7),
    later,
  ], 7),
  { name: "sync-state", prepare: once, command: linkSync(7, { url: url(7, "Example/Repo"), stack }) },
  { name: "sync-state-no-url", prepare: once, command: linkSync(7) },
  { name: "sync-state-unknown", prepare: once, command: linkSync(9) },
  decide("sync-branch", fresh, "thread.pull-request.sync", sync(linked(5))),
  decide(
    "sync-branch-gone",
    onBranch,
    "thread.pull-request.sync",
    sync(null, {}, { branchPullRequest: linked(5) }),
  ),
  decide(
    "sync-linked",
    once,
    "thread.pull-request.sync",
    sync(linked(5), { linkedPullRequest: linked(5) }),
  ),
  // `null` says nothing: the one link stays.
  decide(
    "sync-linked-null",
    [...once, step("thread.pull-request.sync", sync(linked(5), { linkedPullRequest: linked(5) }), "sync:one"), later],
    "thread.pull-request.sync",
    sync(linked(5), { linkedPullRequest: null }, {
      linkedPullRequest: linked(5),
      branchPullRequest: linked(5),
    }),
  ),
  decide(
    "sync-linked-other",
    [...once, step("thread.pull-request.sync", sync(linked(5), { linkedPullRequest: linked(5) }), "sync:one"), later],
    "thread.pull-request.sync",
    sync(linked(6), { linkedPullRequest: linked(6) }, {
      linkedPullRequest: linked(5),
      branchPullRequest: linked(5),
    }),
  ),
  decide("sync-stale-branch", onBranch, "thread.pull-request.sync", sync(linked(6))),
  decide(
    "sync-stale-folder",
    fresh,
    "thread.pull-request.sync",
    sync(linked(5), {}, { workspaceRoot: "/elsewhere" }),
  ),
  decide(
    "sync-replaced-since",
    once,
    "thread.pull-request.sync",
    { ...sync(linked(5), { linkedPullRequest: linked(5) }), snapshotSequence: 0 },
  ),
  decide(
    "sync-archived",
    [...fresh, step("thread.archive"), later],
    "thread.pull-request.sync",
    sync(linked(5)),
  ),
  linking("link-archived", [...fresh, step("thread.archive"), later], 7),
  linking("link-deleted", [...fresh, step("thread.delete"), later], 7),
];
