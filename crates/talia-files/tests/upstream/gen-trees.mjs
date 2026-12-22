// Writes trees/find.json and trees/recent.json, the folders searched and
// listed. Deterministic: run it again after changing it.
//
//   find    a repository with every kind of thing the search treats apart,
//           and a plain folder. All its files are clean and in one commit too
//           large to count as recent work, so ranking does not depend on how
//           far the engine's background git status has got.
//   ranked  the same without what only makes upstream's engine see more.
//   recent  a small repository where it does: changed, new and recently
//           committed files.
import { writeFileSync } from "node:fs";

const OLD = 1_600_000_000;
const entries = [];
const file = (path, text = `${path}\n`) => entries.push({ path, text, mtime: OLD });
const dir = (path) => entries.push({ path, dir: true });
const link = (path, target) => entries.push({ path, link: target });
const git = (path, ...args) => entries.push({ path, git: args });
const touch = (path) => entries.push({ path, touch: OLD });
const many = (path, count, ext) => entries.push({ path, many: count, ext, mtime: OLD });

// `walkers`: a submodule and a `.git/info/exclude`, which the walker upstream's
// engine is built with lists and ours does not. The requests hide them either
// way, but they change which of equally ranked entries make a short page, so
// ranking is compared on a tree without them.
const project = (walkers) => {
  const web = "find/apps/web/src";
  for (const name of [
    "Button", "ButtonGroup", "ChatView", "ChatHeader", "Composer", "Sidebar", "SidebarItem",
    "DiffPanel", "Terminal", "ThreadList", "SettingsDialog", "Icon", "Tooltip", "Popover",
  ]) file(`${web}/components/${name}.tsx`);
  file(`${web}/components/Button.test.tsx`);
  for (const name of ["useTheme", "useChat", "useSettings", "useMediaQuery", "useHotkeys"]) {
    file(`${web}/hooks/${name}.ts`);
  }
  for (const name of ["index", "__root", "settings", "thread.$threadId"]) {
    file(`${web}/routes/${name}.tsx`);
  }
  file(`${web}/routes/app/[id]/page.tsx`);
  file(`${web}/routes/app/{slug}.ts`);
  for (const name of ["utils", "search", "git", "time", "index"]) file(`${web}/lib/${name}.ts`);
  for (const name of ["chatStore", "uiStore", "terminalStore"]) {
    file(`${web}/stores/${name}.ts`);
    file(`${web}/stores/${name}.test.ts`);
  }
  file(`${web}/index.ts`);
  file(`${web}/main.tsx`);
  for (const area of ["workspace", "project", "git", "auth", "provider"]) {
    for (const name of ["index", "Service", "Layer", "errors"]) {
      file(`find/apps/server/src/${area}/${name}.ts`);
    }
  }
  for (const name of ["WorkspaceEntries", "WorkspacePaths", "WorkspaceSearchIndex"]) {
    file(`find/apps/server/src/workspace/${name}.ts`);
    file(`find/apps/server/src/workspace/${name}.test.ts`);
  }
  for (const crate of ["core", "files", "git"]) {
    file(`find/crates/${crate}/Cargo.toml`);
    for (const name of ["lib", "main", "mod"]) file(`find/crates/${crate}/src/${name}.rs`);
  }
  file("find/crates/files/src/search/index.rs");
  file("find/crates/files/src/search/mod.rs");
  for (const name of ["project", "filesystem", "git", "server"]) {
    file(`find/packages/contracts/src/${name}.ts`);
  }
  for (const path of [
    "README.md", "package.json", "tsconfig.json", "Cargo.toml",
    "docs/README.md", "docs/design/plan.md", "docs/design/interfaces.md", "docs/upstream/ws.md",
    "docs/private/notes.md", "docs/My Notes.md", "docs/café.md", "docs/naïve.ts", "docs/a{b}.txt",
    "UPPER/CASE/README.MD", "a/b/c/d/e/f/deep.txt",
    ".github/workflows/ci.yml", ".vscode/settings.json", ".env.example",
    "assets/logo.svg", "assets/Icon.PNG", "assets/hero.JPG", "assets/photo.jpeg",
    "assets/anim.gif", "assets/favicon.ico", "assets/shot.webp", "assets/not-an-image.pngx",
    "assets/png.ts", "assets/icons/app.icns", "apps/web/public/favicon.svg",
    "apps/web/public/apple-touch-icon.png", "dist/keep.js",
  ]) file(`find/${path}`);
  file(
    "find/.gitignore",
    "node_modules/\ndist/*\n!dist/keep.js\n*.log\n.env*\n!.env.example\n/build\ntmp-*/\nsecret.txt\n.worktrees/\nbig/\n",
  );
  // Hides one folder from search and takes one ignored file back.
  file("find/.ignore", "docs/private/\n!app.log\n");

  // Ignored: none of these may show up, except what .ignore takes back.
  file("find/.env", "A=1\n");
  file("find/.env.local", "B=22\n");
  file("find/app.log", "log\n");
  file("find/apps/web/debug.log", "debug\n");
  file("find/node_modules/react/index.js");
  file("find/node_modules/react/package.json");
  file("find/dist/bundle.js");
  file("find/build/out.txt");
  file("find/tmp-1/scratch.txt");
  file("find/secret.txt", "hush\n");
  file("find/apps/server/secret.txt", "hush too\n");
  if (walkers) file("find/excluded-by-info.txt");
  many("find/big/entry-", 1100, ".dat");
  dir("find/empty");

  link("find/link-to-web", "apps/web");
  link("find/readme-link.md", "README.md");
  link("find/broken-link", "nowhere");
  link("find/outside-link", "../project");
  link("find/dist-link", "dist");
  link("find/ignored.log", "README.md");
  link("find/apps/web/shared", "../../crates");
  link("find/apps/web/env-link", "../../.env");
  link("find/loop", ".");

  // A clone inside the project, with rules of its own.
  file("find/vendor/clone/kept.ts");
  file("find/vendor/clone/.gitignore", "dropped.ts\n");
  file("find/vendor/clone/dropped.ts");
  link("find/vendor/clone/dropped-link", "kept.ts");
  git("find/vendor/clone", "init", "-q", "-b", "main");
  git("find/vendor/clone", "add", "kept.ts", ".gitignore");
  git("find/vendor/clone", "commit", "-qm", "clone");

  git("find", "init", "-q", "-b", "main");
  if (walkers) {
    // A submodule.
    file("library/lib.ts");
    file("library/.gitignore", "*.tmp\n");
    git("library", "init", "-q", "-b", "main");
    git("library", "add", "-A");
    git("library", "commit", "-qm", "library");
    file("find/.git/info/exclude", "excluded-by-info.txt\n");
    git("find", "-c", "protocol.file.allow=always", "submodule", "add", "-q", "../library", "vendor/sub");
    file("find/vendor/sub/made.tmp", "tmp\n");
  }
  git("find", "add", "-A");
  git("find", "commit", "-qm", "all");
  git("find", "worktree", "add", "-q", "-b", "feat", ".worktrees/feat");
  file("find/.worktrees/feat/notes/only-in-worktree.md");

  // Not a repository.
  for (const path of [
    "plain/alpha.txt", "plain/beta/gamma.md", "plain/beta/delta.ts", "plain/.hidden/epsilon",
    "plain/node_modules/pkg/index.js", "plain/skipped/zeta.txt", "plain/Makefile",
  ]) file(path);
  file("plain/.ignore", "skipped/\n");
  link("plain/beta-link", "beta");
  link("plain/alpha-link.txt", "alpha.txt");

  file("home/homely/notes.txt");

  // Files git wrote have the time of the run, which would order them by it.
  touch("find");
};

const write = (name) => {
  writeFileSync(
    new URL(`trees/${name}.json`, import.meta.url),
    `[\n${entries.map((entry) => ` ${JSON.stringify(entry)}`).join(",\n")}\n]\n`,
  );
  console.log(`${name}: ${entries.length} entries`);
  entries.length = 0;
};

project(true);
write("find");
project(false);
write("ranked");

const recent = () => {
  for (const name of ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel"]) {
    file(`recent/src/${name}.ts`);
    file(`recent/test/${name}.spec.ts`);
  }
  git("recent", "init", "-q", "-b", "main");
  git("recent", "add", "-A");
  git("recent", "commit", "-qm", "all");
  git("recent", "checkout", "-q", "-b", "work");
  file("recent/src/golf.ts", "golf again\n");
  git("recent", "commit", "-qam", "golf");
  file("recent/src/golf.ts", "golf once more\n");
  file("recent/src/charlie.ts", "charlie again\n");
  git("recent", "commit", "-qam", "golf and charlie");
  // Changed, not committed.
  file("recent/src/foxtrot.ts", "foxtrot changed\n");
  // Not tracked.
  file("recent/src/india.ts");
};

recent();
write("recent");
