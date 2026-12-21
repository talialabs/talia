// The folders and the client calls the fixtures are made from. Everything here
// is made up. `{root}` stands for the temporary directory that holds the
// folders.

/** What both sides create below `{root}` before the first step. */
export const tree = [
  ["mkdir", "a"],
  ["mkdir", "a/inside"],
  ["mkdir", "b"],
  ["mkdir", "c"],
  ["mkdir", "d"],
  ["mkdir", "moved"],
  ["mkdir", "shared"],
  ["mkdir", "other"],
  ["write", "file.txt", "not a folder\n"],
  ["symlink", "shared", "alias-of-shared"],
  ["symlink", "a", "alias-of-a"],
  // A folder that only holds a bare repository and its worktrees.
  ["git", "", ["init", "--quiet", "--initial-branch=main", "seed"]],
  [
    "git",
    "seed",
    ["-c", "user.name=t", "-c", "user.email=t@example.test", "commit", "--quiet", "--allow-empty", "-m", "one"],
  ],
  ["git", "", ["clone", "--quiet", "--bare", "seed", "container/.bare"]],
  ["write", "container/.git", "gitdir: ./.bare\n"],
  ["git", "container", ["worktree", "add", "--quiet", "main", "main"]],
];

const claude = { instanceId: "claudeAgent", model: "claude-test" };
const script = (id, more = {}) => ({
  id,
  name: "Test",
  command: "pnpm test",
  icon: "test",
  runOnWorktreeCreate: false,
  ...more,
});

const create = (commandId, projectId, workspaceRoot, more = {}) => ({
  type: "project.create",
  commandId,
  projectId,
  title: more.title ?? `Project ${projectId}`,
  workspaceRoot,
  ...more,
});
const update = (commandId, projectId, more) => ({
  type: "project.update",
  commandId,
  projectId,
  ...more,
});
const remove = (commandId, projectId, more = {}) => ({
  type: "project.delete",
  commandId,
  projectId,
  ...more,
});

/**
 * In order. `call` is a `projects.mutate` payload, `bootstrap` the server's own
 * create at start, `threads` rows written as a turn would leave them.
 */
export const steps = [
  // Create.
  { call: create("c1", "p-a", "  {root}/a/  ", { title: "  Alpha  " }) },
  { call: create("c1", "p-a", "  {root}/a/  ", { title: "  Alpha  " }) },
  { call: create("c2", "p-missing", "{root}/nowhere") },
  { call: create("c3", "p-made", "{root}/made/deeper", { createWorkspaceRootIfMissing: true }) },
  { call: create("c4", "p-file", "{root}/file.txt") },
  { call: create("c4b", "p-file", "{root}/file.txt/below", { createWorkspaceRootIfMissing: true }) },
  { call: create("c5", "p-dup", "{root}/a/inside/..") },
  { call: create("c5", "p-dup", "{root}/a") },
  { call: create("c6", "p-a", "{root}/b") },
  { call: create("c7", "p-container", "{root}/container") },
  { call: create("c8", "p-bad-script", "{root}/b", { scripts: [script("Not Valid")] }) },
  {
    call: create("c9", "p-b", "{root}/b", {
      defaultModelSelection: claude,
      scripts: [script("test", { previewUrl: "http://localhost:3000" })],
    }),
  },
  { call: create("c10", "p-c", "{root}/c", { defaultModelSelection: null }) },

  // Tracked folders.
  {
    call: create("t1", "p-t", "{root}/d", {
      trackedFolders: [{ path: "relative/path", name: "x" }],
    }),
  },
  { call: create("t2", "p-t", "{root}/d", { trackedFolders: [{ path: "{root}/d", name: "own" }] }) },
  { call: create("t3", "p-t", "{root}/d", { trackedFolders: [{ path: "{root}", name: "up" }] }) },
  {
    call: create("t4", "p-t", "{root}/d", {
      trackedFolders: [
        { path: "{root}/shared", name: "one" },
        { path: "{root}/alias-of-shared", name: "two" },
      ],
    }),
  },
  {
    call: create("t5", "p-t", "{root}/d", {
      trackedFolders: [{ path: "{root}/nowhere", name: "gone" }],
    }),
  },
  {
    call: create("t6", "p-t", "{root}/d", {
      trackedFolders: [{ path: "{root}/shared/../shared/", name: " Shared " }],
    }),
  },
  {
    call: update("t7", "p-t", {
      trackFolders: [
        { path: "{root}/shared", name: "again" },
        { path: "{root}/other", name: "Other" },
      ],
    }),
  },
  { call: update("t8", "p-t", { untrackFolders: ["{root}/shared/"] }) },
  { call: update("t9", "p-t", { trackedFolders: [] }) },

  // Rename and the other settings.
  { call: update("u1", "p-a", { title: "Renamed" }) },
  { call: update("u2", "p-a", { defaultModelSelection: claude, autoPull: true }) },
  { call: update("u3", "p-a", { projectIcon: { kind: "monogram", text: "ab", color: "red" } }) },
  { call: update("u4", "p-a", { projectIcon: { kind: "monogram", text: "abc", color: "red" } }) },
  { call: update("u4b", "p-a", { projectIcon: { kind: "monogram", text: "e\u0301a", color: "red" } }) },
  { call: update("u5", "p-a", { projectIcon: { kind: "emoji", emoji: "🚀" } }) },
  { call: update("u6", "p-a", { faviconPath: "icon.svg", defaultThreadEnvMode: "worktree" }) },
  { call: update("u7", "p-a", { scripts: [script("lint"), script("dev-server")] }) },
  { call: update("u8", "p-a", { scripts: [script("lint"), script("Bad Id")] }) },
  {
    call: update("u9", "p-a", {
      defaultModelSelection: null,
      projectIcon: null,
      faviconPath: null,
      defaultThreadEnvMode: null,
    }),
  },
  { call: update("u10", "p-a", { pinned: true }) },
  { call: update("u11", "p-a", { pinned: true, archived: true }) },
  { call: update("u12", "p-a", { pinned: false, archived: true }) },
  { call: update("u13", "p-a", { archived: false }) },
  { call: update("u14", "p-a", {}) },
  { call: update("u15", "p-nope", { title: "x" }) },

  // Moving the folder.
  { call: update("m1", "p-c", { workspaceRoot: "{root}/a" }) },
  { call: update("m1", "p-c", { workspaceRoot: "{root}/a" }) },
  { call: update("m2", "p-c", { workspaceRoot: "{root}/nowhere" }) },
  { call: update("m3", "p-c", { workspaceRoot: "{root}/container" }) },
  { call: update("m4", "p-c", { workspaceRoot: "{root}/moved/" }) },
  // A command id used for another project, and for another command.
  { call: update("m4", "p-a", { title: "stolen" }) },
  { call: remove("m4", "p-c") },

  // Bootstrap: an existing folder, then a new one.
  { bootstrap: { commandId: "boot1", projectId: "boot-p1", title: "a", workspaceRoot: "{root}/a" } },
  { bootstrap: { commandId: "boot2", projectId: "boot-p2", title: "other", workspaceRoot: "{root}/other" } },

  // Delete.
  { call: remove("d1", "p-nope") },
  {
    threads: [
      { id: "thread:one", projectId: "p-b", minute: 1 },
      { id: "thread:two", projectId: "p-b", minute: 2 },
      { id: "thread:archived", projectId: "p-b", minute: 3, archived: true },
      { id: "thread:gone", projectId: "p-b", minute: 4, deleted: true },
      { id: "thread:side", projectId: "p-b", minute: 5, sideChat: true },
    ],
  },
  { call: remove("d2", "p-b") },
  {
    call: remove("d3", "p-b", {
      force: true,
      expectedThreadIds: ["thread:one"],
      snapshotSequence: 0,
    }),
  },
  {
    call: remove("d4", "p-b", {
      force: true,
      expectedThreadIds: ["thread:one", "thread:two"],
      snapshotSequence: 0,
    }),
  },
  { call: remove("d4", "p-b", { force: true }) },
  { call: remove("d5", "p-b", { force: true }) },
  { call: update("u16", "p-b", { title: "after delete" }) },
  { call: create("c11", "p-b", "{root}/b") },
  { call: create("c12", "p-again", "{root}/b") },
  { call: remove("d6", "p-made") },
];
