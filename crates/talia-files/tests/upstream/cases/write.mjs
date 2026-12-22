// `projects.writeFile` over trees/write.json, in the order they run.

const write = (name, cwd, relativePath, contents = "text\n") => [
  name,
  { cwd: `<root>/${cwd}`, relativePath, contents },
];

const registered = "write/registered";
const at = (name, path, contents) => write(name, registered, path, contents);

export const writeCases = [
  at("a new file", "new.txt", "hello\n"),
  at("over it", "new.txt", "bye"),
  at("nothing at all", "empty.txt", ""),
  at("a file with a byte order mark keeps it", "bom.txt", "changed"),
  at("a mark is not doubled", "bom.txt", "\ufeffagain"),
  at("a mark is added", "README.md", "\ufeffmarked"),
  at("new folders", "a/b/c.txt", "deep\n"),
  at("dots on the way", "./dir/../dots.txt"),
  at("a backslash is a name", "back\\slash.txt"),
  at("unicode", "café/naïve 🎉.txt", "é 🎉\u0000"),
  at("above the project", "../outside/x.txt"),
  at("an absolute path", "/etc/passwd"),
  at("the project itself", "."),
  at("the project by way of a folder", "dir/.."),
  write("a folder nobody registered", "write/outside", "x.txt"),
  write("a folder that is not there", "write/nowhere", "x.txt"),
  write("above a registered one", "write", "x.txt"),
  at("through a link that stays", "link-inside/linked.txt"),
  at("through a link that leaves", "link-outside/f.txt"),
  at("a link out to a file", "file-outside"),
  at("a dangling link", "dangling"),
  at("below a dangling link", "dangling/x.txt"),
  at("git's config", ".git/config"),
  at("git's folder in any case", "dir/.GIT/x"),
  at("git's short name", "dir/git~1/x"),
  at("git's name with dots", "dir/.git. /x"),
  at("git's name with a stream", "dir/.git::$INDEX_ALLOCATION/x"),
  at("a link into git", "config-link"),
  at("a git folder by another name", "mirror/config"),
  at("a folder as the file", "dir"),
  at("below a file", "README.md/x.txt"),
  at("in a folder that cannot be written", "closed/new.txt"),
  at("making a folder there", "closed/sub/new.txt"),
  at("a file that cannot be written", "locked.txt"),
  at("a name too long", "x".repeat(300)),
  write("a folder of the project", "write/registered/dir", "sub.txt"),
  write("a file as the folder", "write/registered/README.md", "x.txt"),
  write("the project through a link", "write/link-to-registered", "via-link.txt"),
  write("a tracked folder", "write/tracked", "t.txt"),
  write("a managed worktree", "base/worktrees/repo/feat", "m.txt"),
  write("the set worktree folder", "home/wt/x", "s.txt"),
  write("an earlier worktree folder", "home/old-wt/y", "o.txt"),
  write("a thread's worktree", "write/threadwt", "w.txt"),
  write("a folder a thread only claims", "write/stray", "w.txt"),
];

/** What makes the folders above known, before the first case. */
export const writeSetup = [
  [
    "projects.mutate",
    {
      type: "project.create",
      commandId: "command:project",
      projectId: "project:write",
      title: "Write",
      workspaceRoot: "<root>/write/registered",
      trackedFolders: [{ path: "<root>/write/tracked", name: "tracked" }],
    },
  ],
  ...["threadwt", "stray"].map((folder) => [
    "orchestration.dispatchCommand",
    {
      type: "thread.create",
      commandId: `command:${folder}`,
      threadId: `thread:${folder}`,
      projectId: "project:write",
      title: folder,
      modelSelection: { instanceId: "claudeAgent", model: "claude-sonnet-5-5" },
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: `<root>/write/${folder}`,
      createdBy: "user",
      creationSource: "web",
    },
  ]),
];

export const writeSettings = {
  enableProviderUpdateChecks: false,
  worktreesDirectory: "~/wt",
  previousWorktreesDirectories: ["~/old-wt"],
};
