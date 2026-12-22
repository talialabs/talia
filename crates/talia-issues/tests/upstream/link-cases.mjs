// The decisions about a thread's issues that tests/it/links.rs compares with,
// for tools/upstream-decide. Run record.sh links after changing them.
const threadId = "thread:example";
const projectId = "project:example";
const model = { instanceId: "claudeAgent", model: "claude-opus-5-5" };

const command = (type, extra = {}) => ({ type, commandId: "command:decide", threadId, ...extra });
const step = (type, extra = {}, id = type) => ({
  dispatch: command(type, { commandId: `command:${id}`, ...extra }),
});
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
const fresh = [{ project: projectId }, create, later];

const key = (number, extra = {}) => ({
  tracker: "github",
  host: "github.com",
  scope: "Example/Repo",
  key: String(number),
  ...extra,
});
const linkWith = (number, extra = {}) => ({
  ...key(number),
  projectId,
  url: `https://github.com/Example/Repo/issues/${number}`,
  displayKey: `#${number}`,
  title: `Issue ${number}`,
  source: "manual",
  ...extra,
});
const link = (number, extra, id = `link:${number}`) => step("thread.issue.link", linkWith(number, extra), id);
const unlink = (number) => step("thread.issue.unlink", key(number), `unlink:${number}`);

const once = [...fresh, link(7), later];

const decide = (name, prepare, type, extra = {}) => ({ name, prepare, command: command(type, extra) });
const linking = (name, prepare, number, extra) =>
  decide(name, prepare, "thread.issue.link", linkWith(number, extra));
const unlinking = (name, prepare, number, extra) =>
  decide(name, prepare, "thread.issue.unlink", key(number, extra));

export default [
  linking("link-first", fresh, 7),
  linking("link-shouting", fresh, 7, { host: "GitHub.COM", scope: "Example/Repo" }),
  linking("link-again", once, 7),
  linking("link-again-in-other-case", once, 7, { host: "GITHUB.com", scope: "example/repo", title: "Renamed" }),
  linking("link-second", once, 8, { source: "agent" }),
  linking("link-other-tracker", once, 7, { tracker: "linear", host: "linear.app", scope: "ENG", key: "ENG-7" }),
  unlinking("unlink", once, 7),
  unlinking("unlink-in-other-case", once, 7, { host: "GitHub.com", scope: "EXAMPLE/repo" }),
  unlinking("unlink-unknown", once, 9),
  unlinking("unlink-of-two", [...once, link(8), later], 7),
  unlinking("unlink-never-linked", fresh, 7),
  linking("relink", [...once, unlink(7), later], 7),
  linking("link-archived", [...fresh, step("thread.archive"), later], 7),
  linking("link-deleted", [...fresh, step("thread.delete"), later], 7),
  unlinking("unlink-deleted", [...once, step("thread.delete"), later], 7),
];
