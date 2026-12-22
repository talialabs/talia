// `projects.listEntries` over trees/find.json.

const at = (directoryPath, cwd = "<root>/find") =>
  directoryPath === undefined ? { cwd } : { cwd, directoryPath };

export const listCases = [
  ["everything", at()],
  ["a subfolder of the repository", at(undefined, "<root>/find/apps/web")],
  ["a plain folder", at(undefined, "<root>/plain")],
  ...[
    "", "apps", "apps/web", "apps/web/src/routes", "apps/web/src/routes/app",
    "apps/web/src/routes/app/[id]", "docs", "docs/private", "dist", "node_modules",
    "node_modules/react", "big", "vendor", "vendor/clone", "vendor/sub", ".worktrees",
    ".worktrees/feat", "link-to-web", "link-to-web/src", "apps/web/shared", "outside-link", "loop",
    "loop/loop", "dist-link", "empty", "./apps", "apps/", "apps/../docs",
  ].map((path) => [`folder ${path}`, at(path)]),
  ...[
    ".git", "apps/../.git", "vendor/clone/.git", "missing", "README.md", "README.md/x",
    "broken-link", "..", "../plain", "/etc", ".",
  ].map((path) => [`refused ${path}`, at(path)]),
  ["a plain folder's own", at("", "<root>/plain")],
  ["a plain link", at("beta-link", "<root>/plain")],
  ["a missing folder", at(undefined, "<root>/nowhere")],
  ["a missing folder, one of its own", at("x", "<root>/nowhere")],
  ["a file as the folder", at(undefined, "<root>/plain/alpha.txt")],
  ["a folder below a file", at(undefined, "<root>/plain/alpha.txt/x")],
];
