// The web app's answers for inline code that names a file, for `src/code_path.rs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source, withPackages } from "./web.mjs";

// What the program below puts together as the web app does.
for (const [path, needed] of [
  ["apps/web/src/markdown-links.ts", "inlineCodeFilePathCandidate(codeText)"],
  ["apps/web/src/markdown-links.ts", "workspaceRelativePath: workspaceRelativeFilePath(path, cwd)"],
  ["apps/web/src/components/ChatMarkdown.tsx", "isHostPath(fileLinkMeta.filePath) ? fileLinkMeta.filePath : null"],
]) {
  if (!source(path).includes(needed)) throw new Error(`${path} no longer has ${needed}`);
}

const PROGRAM = `
import { inlineCodeFilePathCandidate, resolveMarkdownFileLink } from "@t3tools/shared/markdownLinks";
import { isHostPath, workspaceRelativeFilePath } from "@t3tools/shared/path";

export const answer = (code, cwd, home) => {
  const candidate = inlineCodeFilePathCandidate(code);
  const link = candidate === null ? null : resolveMarkdownFileLink(candidate, cwd, cwd, home);
  if (link === null) return { code, candidate, target: null, panel: null };
  const { path, line } = link.position;
  const panel = workspaceRelativeFilePath(path, cwd) ?? (isHostPath(path) ? path : null);
  return { code, candidate, target: link.targetPath, panel, ...(line && { line }) };
};
`;

const CWD = "/home/someone/work/app";
const HOME = "/home/someone";
const CODES = [
  "docs/notes.md", "keep.txt", "src/signal.rs", "src/signal.rs:41", "src/signal.rs:41:7", "src/signal.rs:42-64",
  "src/signal.rs#L12", "src/signal.rs#L12C3-L20C1", "src/signal.rs#l5", "src/signal.rs:0", "src/signal.rs#L0",
  "signal.rs:41", "signal.rs#L4", "signal.rs", "Makefile", "Makefile:12", "src/Makefile", "docs/LICENSE", "bin/run",
  "bin/run:3", "I/W217:220", "src/v1.2", "release/1.2.3", "src/app.v2.ts", "node/18.0", ".gitignore", ".gitignore:2",
  "config/.env", "src/.env.local", "./run.sh", "../other/a.ts", "../../../../../a.ts", "a/b/../c.ts", "./a/./b.ts",
  "~/notes/todo.md", "~/.zshrc", "~/", "./", "../", "/", "C:\\", "\\\\", "src/", "docs/My Folder/", "./build/", "/tmp/out/",
  "/home/someone/work/app/src/a.ts", "/home/someone/work/app/src/a.ts:9", "/home/someone/work/app",
  "/home/someone/work/app/../x/a.ts", "/home/someone/other/a.ts", "/etc/hosts", "/tmp/build.log:120", "/var/log/syslog",
  "/custom/root/a.ts", "/custom/root/thing", "/custom/thing:3", "/custom/thing#L3", "/api/users", "/api/users.json",
  "/v1/chat/completions", "src/components/Button.tsx", "src\\components\\Button.tsx", "src\\a.ts:3",
  "C:\\Users\\someone\\a.ts", "C:/Users/someone/a.ts:4", "\\\\server\\share\\a.ts", "//server/share/a.ts",
  "example.com/index.html", "github.com/owner/repo", "google.de/search.php", "google.de/search.php:3",
  "allocator.cc:217", "src/allocator.cc:217", "example.com:8080", "127.0.0.1:4176", "localhost:3000", "localhost/a.ts",
  "1.2.3/a.ts", ".storybook/main.ts", "foo.io/a.ts:3", "https://example.com/a.rs", "http://localhost:3000/a.js",
  "git@github.com:org/repo.git", "me@example.com", "mailto:me@example.com", "@scope/pkg", "@scope/pkg/index.js",
  "routes/(group)/[id]/+page.svelte", "routes/[id=integer]/+page.ts", "routes/{-$locale}/about.tsx",
  "routes/$.tsx", "app/posts.$id.tsx", "${dir}/file.ts", "$HOME/.zshrc", "$x/a.ts", "\\$0.50", "~\\$235/mo", "src/.../a.ts",
  ".../a.ts", "…/src/a.ts", "a.ts,b.ts", "dist/!a.js", "make&&./run.sh", "docs/R&D/notes.md", "./docs/R&D/notes.md",
  "docs/My%20File.md", "docs/100%.md", "./docs/100%.md", "src/a.ts?raw", "src/a.ts#section", "src/#tmp/a.ts",
  "a b/c.ts", "src/a.ts b", "git add src/a.ts", "/usr/bin/python3 -m venv .venv", "/usr/local/bin/node server.js",
  "/Users/someone/Mobile Documents/a - b.md", "/home/someone/My Folder/", "/home/someone/My Notes.txt",
  "/opt/My App/run", "/opt/my file.txt", "~/My Folder/notes.md", "C:\\Program Files\\app\\a.exe", "/custom/My Dir/a.ts",
  "線性代數/考試.pdf", "données/été.csv", "src/naïve résumé.md", "`x`/a.ts", "Vec<u8>/a.rs", "a<b", "i/o", "and/or",
  "TCP/IP", "text/html", "application/vnd.ms-excel", "origin/main", "feat/native-code-paths", "package.json",
  "package.json:5", "README", "README.md", "docs/README", "std::fs::read", "key: value", "12:30", "v1.2.3", "@/lib/a.ts",
  "#/components/a", "--out=dist/a.js", "out=dist/a.js", "PATH=/usr/bin", "x = a/b.c", "file:///tmp/a.txt",
  "file:///home/someone/work/app/a%20b.txt", "file://localhost/tmp/a.txt:3", "file://server/share/a.txt",
  "file:///tmp/100%/a.txt", "file:a.txt", "file:///tmp/a.txt#L7", "sandbox:/mnt/data/report.csv",
  "sandbox:/mnt/data/a.py:3", "sandbox:relative/a.py", "vscode://file/a.ts", "data:text/plain,a", "a:b/c.ts",
  "src/a.ts:12:3:4", "  src/a.ts  ", "", "   ", "src//a.ts", "src/a.ts/", "..", ".", "a/b", "a/.hidden",
  "foo/bar.d.ts:1:1", "Dockerfile.dev", "docker/Dockerfile.dev", "target/debug/app", "target/debug/app.exe",
];
const ELSEWHERE = [
  { code: "docs/notes.md", cwd: "/Users/someone/app" },
  { code: "~/a.md", cwd: "/Users/someone/app", noHome: true },
  { code: "~/a.md", cwd: "/root/app", noHome: true },
  { code: "~/a.md", cwd: "/srv/app", noHome: true },
  { code: "~/a.md", cwd: "/srv/app" },
  { code: "src/a.ts", cwd: "/" },
  { code: "../a.ts", cwd: "/" },
  { code: "src/a.ts", cwd: "/srv/app/" },
];

await withPackages(async (dir) => {
  const at = join(dir, "packages/client-runtime");
  writeFileSync(join(at, "web_code_path.ts"), PROGRAM);
  const web = await import(pathToFileURL(join(at, "web_code_path.ts")).href);
  const cases = [
    ...CODES.map((code) => web.answer(code, CWD, HOME)),
    ...ELSEWHERE.map(({ code, cwd, noHome }) => ({
      ...web.answer(code, cwd, noHome ? undefined : HOME),
      cwd,
      ...(noHome && { noHome }),
    })),
  ];
  const lines = cases.map((one) => `  ${JSON.stringify(one)}`).join(",\n");
  writeFileSync(
    new URL("expected/code_path.json", import.meta.url),
    `{"cwd":${JSON.stringify(CWD)},"home":${JSON.stringify(HOME)},"cases":[\n${lines}\n]}\n`,
  );
});
