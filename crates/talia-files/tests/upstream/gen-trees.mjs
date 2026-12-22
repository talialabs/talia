// Writes the trees of the folders searched and listed. Deterministic: run it
// again after changing it.
//
//   find    a repository with every kind of thing the search treats apart,
//           and a plain folder. All its files are clean and in one commit too
//           large to count as recent work, so ranking does not depend on how
//           far the engine's background git status has got.
//   ranked  the same without what only makes upstream's engine see more.
//   recent  a small repository where it does: changed, new and recently
//           committed files.
//   grep    what the content search reads.
//   write   what a save writes into and is kept out of.
//   favicon projects with icons in every place one is looked for.
import { writeFileSync } from "node:fs";

const OLD = 1_600_000_000;
const entries = [];
const file = (path, text = `${path}\n`, more = {}) =>
  entries.push({ path, text, ...more, mtime: OLD });
const bytes = (path, base64) => entries.push({ path, base64, mtime: OLD });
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

// The content search: a repository with lines that are hard to range, and a
// plain folder. All files have the same age and are clean or plainly new, so
// the order is the path's.
const grep = () => {
  const text = (path, ...lines) => file(path, `${lines.join("\n")}\n`);
  text(
    "grep/src/words.ts",
    "const foo = 1;",
    "const Foo = 2;",
    "const FOO_BAR = foo_bar + foo-bar;",
    "foobar barfoo foo.bar foo(bar)",
    "éfoo fooé αfoo fooß 中foo foo中 🎉foo🎉",
    "\tfoo \t",
    "   foo   foo   ",
    "x = a.b + a_b + axb;",
    "list[0] = $x + \\d + (y) * z?;",
    "return foo",
    "foo",
    "",
    "  if (foo) { bar(); }",
  );
  text(
    "grep/src/unicode.ts",
    "const café = 'CAFÉ Café';",
    "const naive = 'naïve NAÏVE';",
    "ΣΊΓΜΑ σίγμα Σίγμας",
    "İstanbul istanbul ISTANBUL ıstanbul",
    "straße STRASSE STRAẞE",
    "Ǆ ǅ ǆ",
    "Kelvin K k",
    "e\u0301 é",
  );
  file("grep/src/crlf.ts", "const foo = 1;\r\nfoo\r\nbar foo\r\n\r\nfoo\r\r\nlast foo");
  text("grep/src/lookahead.ts", "price: 100USD", "price: 200EUR", "foobar foobaz");
  text("grep/docs/notes.md", "# Foo", "The foo of bar.", "needle in docs", "*.ts needle", "src/ needle", "!test needle");
  text("grep/src/needle.test.ts", "needle in a test");
  text("grep/src/needle.ts", "needle in source", "another needle, and a Needle");

  // Lines longer than the preview.
  const pad = (count, unit = "x") => unit.repeat(count);
  text(
    "grep/long/lines.txt",
    `${pad(600)} needle past the preview`,
    `needle then ${pad(600)} needle`,
    `${pad(508, "a ")}${pad(0)}needle`,
    `${pad(253, "a ")}needle straddles`,
    `${pad(505)} needle`,
    `${pad(506)}needle`,
    `${pad(505)} needle${pad(10)}`,
    `${pad(505)} needleé`,
    `${pad(170, "中")} needle`,
    `${pad(128, "🎉")}needle`,
  );
  text(
    "grep/long/words.txt",
    `${pad(506)} wordwordword`,
    `${pad(508)} word`,
    `${pad(507)} wordé`,
    `${pad(508)} worded`,
    `${pad(600)} word at the end`,
    `${pad(600)} sword`,
    `word ${pad(600)}`,
  );
  // More matches in one file than are kept.
  file("grep/many/lines.txt", "", { repeat: "capped line\n", times: 130 });
  file("grep/many/accented.txt", "", { repeat: "écapped capped\n", times: 120, suffix: "capped\n" });
  file("grep/many/rejected.txt", "", { repeat: "écapped\n", times: 120, suffix: "capped\n" });
  for (let index = 0; index < 30; index++) {
    text(`grep/spread/file-${String(index).padStart(2, "0")}.txt`, `spread ${index}`, "spread again");
  }

  // Not UTF-8: "café needle é needle" in Latin-1, then a NUL far enough in
  // to be text to neither.
  bytes("grep/odd/latin1.txt", "Y2Fm6SBuZWVkbGUg6SBuZWVkbGUKb2sgbmVlZGxlCg==");
  bytes("grep/odd/binary.bin", "bmVlZGxlAG5lZWRsZQo=");
  file("grep/odd/huge.txt", "needle\n", { repeat: `${pad(1023)}\n`, times: 10_300 });
  text("grep/odd/name with space.txt", "needle");
  text("grep/odd/naïve-name.txt", "needle");
  text("grep/odd/colon:and\ttab.txt", "needle");

  text("grep/.gitignore", "ignored/", "*.log");
  text("grep/.ignore", "hidden/", "!kept.log");
  text("grep/ignored/secret.txt", "needle ignored");
  text("grep/hidden/from-search.txt", "needle hidden");
  text("grep/app.log", "needle log");
  text("grep/kept.log", "needle kept", "foo kept");
  link("grep/link-to-src", "src");
  link("grep/needle-link.ts", "src/needle.ts");

  git("grep", "init", "-q", "-b", "main");
  git("grep", "add", "-A");
  git("grep", "commit", "-qm", "all");
  text("grep/new/untracked.txt", "needle untracked", "foo untracked");

  text("words/one.txt", "needle foo", "Foo FOO", "éfoo foo");
  text("words/two/three.md", "needle", "café CAFÉ", "a.b axb");

  touch("grep");
  touch("words");
};

grep();
write("grep");

// What `projects.writeFile` writes into and is kept out of.
const writing = () => {
  const root = "write/registered";
  file(`${root}/README.md`);
  bytes(`${root}/bom.txt`, "77u/bWFya2VkCg==");
  file(`${root}/dir/kept.txt`);
  file("write/outside/target.txt");
  file("write/tracked/kept.txt");
  file("write/stray/kept.txt");
  link(`${root}/link-inside`, "dir");
  link(`${root}/link-outside`, "../outside");
  link(`${root}/file-outside`, "../outside/target.txt");
  link(`${root}/dangling`, "nowhere");
  link(`${root}/config-link`, ".git/config");
  link("write/link-to-registered", "registered");
  file(`${root}/mirror/HEAD`);
  dir(`${root}/mirror/objects`);
  dir(`${root}/mirror/refs`);
  file("base/worktrees/repo/feat/kept.txt");
  file("home/wt/x/kept.txt");
  file("home/old-wt/y/kept.txt");
  git(root, "init", "-q", "-b", "main");
  git(root, "add", "README.md");
  git(root, "commit", "-qm", "all");
  git(root, "worktree", "add", "-q", "-b", "feat", "../threadwt");
  entries.push({ path: `${root}/locked.txt`, text: "locked\n", mode: 0o444 });
  file(`${root}/closed/kept.txt`);
  entries.push({ path: `${root}/closed`, dir: true, mode: 0o555 });
};

writing();
write("write");

// Projects whose icons are found, or not, in every way.
const icons = () => {
  const at = (project, path, text = `${project}/${path}\n`) =>
    file(`favicon/${project}/${path}`, text);
  at("none", "README.md");
  at("usual", "public/favicon.svg");
  at("order", "favicon.ico");
  at("order", "favicon.svg");
  at("folder", "favicon.svg/inside.txt");
  at("folder", "app/icon.png");
  at("declared", "index.html", '<link rel="icon" href="/img/i.png?v=2">\n');
  at("declared", "public/img/i.png");
  at("route", "src/routes/__root.tsx", 'export const links = [{ rel: "icon", href: "/mark.svg" }];\n');
  at("route", "public/mark.svg");
  at("below", "web/index.html", '<link rel="icon" href="./x.png">\n');
  at("below", "web/x.png");
  at("escaped", "index.html", '<link rel="icon" href="my%20icon.png">\n');
  at("escaped", "my icon.png");
  at("remote", "index.html", '<link rel="icon" href="https://example.com/a.png">\n');
  at("remote", "static/favicon.png");
  at("t3", "t3.json", '{ // comment\n "iconPath": " art/logo.png ", }\n');
  at("t3", "art/logo.png");
  at("t3", "favicon.png");
  at("t3bad", "t3.json", '{"iconPath": "art/logo.png", "defaultThreadEnvMode": "nowhere"}\n');
  at("t3bad", "art/logo.png");
  at("t3bad", "favicon.png");
  at("fallback", "src/lib/assets/favicon.svg");
  at("named", "brand/own.webp");
  at("named", "favicon.png");
  at("gone", "favicon.png");
  at("outsider", "README.md");
  at("outsider", "favicon.png");
  file("favicon/elsewhere/shared.png");
  at("wrong", "notes.txt");
  at("wrong", "favicon.png");
  at("leaving", "README.md");
  link("favicon/leaving/favicon.png", "../elsewhere/shared.png");
  at("disguised", "notes.txt");
  link("favicon/disguised/favicon.png", "notes.txt");
  bytes("favicon/mac/AppIcon.icns", "aWNucwAAAlRUT0MgAAAADGFiY2RpYzA3AAAAl4lQTkcNChoKAAAADUlIRFIAAACAAAAAgAgGAAAAwz5hywAAAFZJREFUeNrtwTEBAAAAwqD1T20MH6AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAADgbwCPAAGK+YI+AAAAAElFTkSuQmCCaWNwNAAAAFOJUE5HDQoaCgAAAA1JSERSAAAAEAAAABAIBgAAAB/z/2EAAAASSURBVHjaY2AYBaNgFIwCCAAABBAAAa9FiCwAAAAASUVORK5CYIJpYzA4AAABVolQTkcNChoKAAAADUlIRFIAAAEAAAABAAgGAAAAXHKoZgAAARVJREFUeNrtwTEBAAAAwqD1T+1rCKAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAHgDATwAAdgpQwQAAAAASUVORK5CYII=");
  bytes("favicon/tiny/AppIcon.icns", "aWNucwAAAMJUT0MgAAAADGFiY2RpY3A0AAAAU4lQTkcNChoKAAAADUlIRFIAAAAQAAAAEAgGAAAAH/P/YQAAABJJREFUeNpjYBgFo2AUjAIIAAAEEAABr0WILAAAAABJRU5ErkJggmljcDUAAABbiVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAYAAABzenr0AAAAGklEQVR42u3BAQEAAACCIP+vbkhAAQAAAO8GECAAAcm1w7EAAAAASUVORK5CYII=");
  bytes("favicon/broken/AppIcon.icns", "aWNucwAAAAg=");
  at("locked", "public/favicon.png");
  entries.push({ path: "favicon/locked/public", dir: true, mode: 0o000 });
  at("vanished", "README.md");
};

icons();
write("favicon");
