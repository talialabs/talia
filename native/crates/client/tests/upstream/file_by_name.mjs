// The web app's answers for the file a link means, for `src/file_by_name.rs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source, withPackages } from "./web.mjs";

// The order the app's search goes in, which a component holds and nothing exports.
const chat = source("apps/web/src/components/ChatMarkdown.tsx");
let from = chat.indexOf("const findWorkspaceFileMatch = async");
for (const needed of [
  "workspaceRelativePath.replace(/^(?:\\.[\\\\/]+)+/, \"\")",
  "if (workspaceLinkLookupQuery(exactPath, cwd) === null) return null;",
  "if (!basenameLookup) {",
  "metadata.value.entries[0] !== null) return null;",
  "const own = await searchRoot(cwd);",
  "if (ownMatch !== null) return ownMatch;",
  "if (otherRoots.length === 0 && !agentDirectories) return caseInsensitiveMatch();",
  "if (basenameLookup) {",
  "metadata.value.entries[0] !== null) return null;",
  "pickProjectLinkMatch(workspaceRelativePath, [own, ...projectSearches])",
  "findAgentReplyFile(workspaceRelativePath, groups, literalFile, searchRoot)",
  "caseInsensitiveMatch()",
]) {
  const at = chat.indexOf(needed, from);
  if (from < 0 || at < 0) throw new Error(`findWorkspaceFileMatch no longer has ${needed}`);
  from = at + needed.length;
}

const FILES = [
  "server/src/cloud/http.ts", "web/src/api/http.ts", "server/src/index.ts", "web/src/index.ts",
  "docs/Lamp.md", "old/lamp.MD", "src/signal.rs", "app/src/signal.rs", "Makefile", "keys.txt", "a/Keys.txt",
];
const PATHS = [
  "http.ts", "signal.rs", "lamp.md", "Lamp.md", "makefile", "KEYS.TXT", "keys.txt", "none.rs", " signal.rs ", "",
  ".", "..", "cloud/http.ts", "ud/http.ts", "src/index.ts", "Cloud/http.ts", "harbour/src/signal.rs",
  "work/harbour/src/signal.rs", "harbour//src/signal.rs", "Harbour/src/signal.rs", "src\\signal.rs", "src/", "./src/signal.rs",
  "../x.rs", "~/x.rs", "/etc/hosts", "C:\\x.rs", "harbour/", "harbour/none.rs",
];
const CWDS = ["/work/harbour", "/work/harbour/", "C:\\work\\harbour", "\\\\host\\work\\harbour"];
const SEARCHES = [
  [["/work/pier", []], ["/work/harbour", ["src/api/rules.rs"]]],
  [["/work/pier", ["src/rules.rs"]], ["/work/harbour", ["src/api/rules.rs"]]],
  [["/work", ["harbour/src/rules.rs"]], ["/work/harbour", ["src/rules.rs"]]],
  [["/work/pier", ["Rules.rs", "a/RULES.rs"]], ["/work/harbour", ["rules.rs"]]],
  [["C:\\pier", ["src/rules.rs"]], ["C:/pier", ["src/rules.rs"]]],
  [["C:\\pier", ["src/api/Rules.rs"]], ["C:\\harbour", []]],
  [["C:\\pier", ["src/api/Rules.rs", "old/API/rules.rs"]], ["C:\\harbour", ["api/RULES.rs"]]],
];
const NAMED = ["rules.rs", "api/rules.rs", "src/rules.rs", "RULES.rs", "pier/src/rules.rs"];
const COMMANDS = [
  ["cd /work/c && cd /work/b && git diff", "git status", "cd '/work/my repo'; ls"],
  ['bash -ce "cd /work/d && ls"', 'sh -cl -- "cd /work/e && ls"', 'bash -- -ce "cd /work/no"', 'bash -co "cd /work/no"'],
  ["cd -P /work/a # not this; cd /work/no", 'cat <<< "text"; cd /work/c\npwd', "cat << END\ncd /work/no\nEND"],
  ["cd ~/f:1-2 && cd '~/no' && cd ~other/no", "cd", "cd -", "cd -- -", "cd ~", "cd --", "cd ~\\g"],
  ["cd $HOME/a", "cd /work/*", "cd //host/x", "cd rel", "(cd /work/x; ls)", "echo cd /work/no", 'echo "cd /work/no"'],
  ['cd "/work/a"b', "cd /work/a\\ b", "/bin/zsh -lc \"cd '/work/q'; ls\"", "cd C:\\x", "cd /work/a#b", "cd\t/work/t"],
];
const HOMES = ["/home/someone/work", "/srv/work", "/root", "/Users/someone/x", "C:\\Users\\someone\\work"];

await withPackages(async (dir) => {
  const at = join(dir, "packages/client-runtime/src/workspaceBasenameLookup.ts");
  const web = await import(pathToFileURL(at).href);
  const entries = (files) => files.map((path) => ({ path, kind: "file" }));
  const own = CWDS.flatMap((cwd) =>
    PATHS.map((path) => ({
      path, cwd,
      query: web.workspaceLinkLookupQuery(path, cwd),
      match: web.pickWorkspaceLinkMatch(path, cwd, entries(FILES)),
    })),
  );
  const projects = SEARCHES.flatMap((searches) => {
    const all = searches.map(([root, files]) => ({ root, entries: entries(files) }));
    return NAMED.map((path) => ({
      path, searches,
      match: web.pickProjectLinkMatch(path, all),
      folded: web.pickCaseInsensitiveLinkMatch(path, all[0], all.slice(1)),
    }));
  });
  const visited = HOMES.flatMap((cwd) =>
    COMMANDS.map((commands) => {
      const row = (input, index) => ({
        sourceThreadId: "t", sourceItemId: `${index}`, item: { type: "command_execution", input },
      });
      const items = [...commands, "the answer", "cd /work/later"].map(row);
      return { cwd, commands, folders: web.agentWorkingDirectories(items, items[commands.length], cwd) };
    }),
  );
  const lines = (list) => `[\n${list.map((one) => `    ${JSON.stringify(one)}`).join(",\n")}\n  ]`;
  const said = `{\n  "files": ${JSON.stringify(FILES)},\n  "own": ${lines(own)},\n  "projects": ${lines(projects)},\n  "visited": ${lines(visited)}\n}\n`;
  writeFileSync(new URL("expected/file_by_name.json", import.meta.url), said);
});
