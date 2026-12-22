// `projects.searchEntries` over trees/find.json.

const QUERIES = [
  "", "a", "s", "app", "apps/web", "index", "index.ts", "indx", "ind.ts", "button", "Button",
  "btn", "useT", "chat", "chatview", "ChatView.tsx", "src/index", "web/src/comp", "components/",
  "wsentries", "WorkspaceEntries", "entries.ts", "lib.rs", "mod", ".ts", "*.ts", "*.md",
  "src/ button", "button !test", "test", "!test", "git status", "chat store", "store test",
  "docs/design", "./apps/web", "@apps/server", "../docs", "/docs", ".env", "env", "README",
  "readme", "node_modules", "bundle", "secret", "private", "notes", "keep", "excluded", "log",
  "[id]", "app/[id]/page", "{slug}", "a{b}", "{nothing}", "café", "cafe", "My Notes", "logo",
  "png", "icon", "zzzzz", "x", "settings", "thread", ".github", "ci.yml", "workflows", "link",
  "readme-link", "shared", "outside", "broken", "dist", "vendor", "dropped", "kept", "made.tmp",
  "lib.ts", "empty", "deep", "entry-0001", "server/src/ws", "apps server index",
];

const FILES = ["", "index", "readme", "link", "button test", "src/", "*.tsx", "[id]", "{slug}"];
const FOLDERS = ["", "src", "web", "link", "comp", "[id]", "empty", "docs/", "shared"];
const IMAGES = ["", "icon", "logo", "png", "fav", "assets/hero", "apps/web/public", "my", "*.svg"];

const at = (query, extra = {}) => ({ cwd: "<root>/find", query, limit: 12, ...extra });

export const searchCases = [
  ...QUERIES.map((query) => [`query ${query}`, at(query)]),
  ...FILES.map((query) => [`files ${query}`, at(query, { kind: "file" })]),
  ...FOLDERS.map((query) => [`folders ${query}`, at(query, { kind: "directory" })]),
  ...IMAGES.map((query) => [`images ${query}`, at(query, { imageOnly: true })]),
  ...["", "index", "button", "link"].flatMap((query) =>
    [1, 3, 200].map((limit) => [`${limit} of ${query}`, at(query, { limit })]),
  ),
  ["a subfolder of the repository", { cwd: "<root>/find/apps/web", query: "", limit: 50 }],
  ["a subfolder, a query", { cwd: "<root>/find/apps/web", query: "index", limit: 10 }],
  ["a plain folder", { cwd: "<root>/plain", query: "", limit: 50 }],
  ["a plain folder, a query", { cwd: "<root>/plain", query: "ta", limit: 10 }],
  ["a relative folder", { cwd: "../plain", query: "alpha", limit: 10 }],
  ["a trailing slash", { cwd: "<root>/plain/", query: "alpha", limit: 10 }],
  ["under home", { cwd: "~/homely", query: "notes", limit: 10 }],
  ["a file of a nested worktree", at("notes/only-in-worktree.md")],
  ["one named from the project", at(".worktrees/feat/README.md")],
  ["one the index has too", at("apps/web/src/index.ts")],
  ["with ./ before it", at("./notes/only-in-worktree.md")],
  ["no such file in a worktree", at("notes/none.md")],
  ["a folder of files only", at("notes/only-in-worktree.md", { kind: "file" })],
  ["a missing folder", { cwd: "<root>/nowhere", query: "a", limit: 10 }],
  ["a file as the folder", { cwd: "<root>/plain/alpha.txt", query: "abc", limit: 10 }],
  ["a folder below a file", { cwd: "<root>/plain/alpha.txt/x", query: "abc", limit: 10 }],
];

// Over trees/find.json, with the submodule and the excluded file. The limit
// takes every match, so only the order among equals is left open.
export const walkerCases = [
  "exclude", "vendor", "vendor/sub", "lib.ts", ".git", "made", "gitignore", "gitmodules",
].map((query) => [`query ${query}`, at(query, { limit: 200 })]);
