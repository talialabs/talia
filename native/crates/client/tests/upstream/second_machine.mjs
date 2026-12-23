// Writes expected/second_machine.json with upstream's own code: what it makes of clone addresses,
// of the folder below a repository and of the names of ignored files. Needs
// `. scripts/upstream-env.sh`, then `node second_machine.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const scratch = mkdtempSync(join(tmpdir(), "talia-second-machine-"));
const source = (path) =>
  execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { encoding: "utf8" });
// The functions alone: the files around them need the whole workspace.
const take = (text, name) => {
  const at = text.search(new RegExp(`^(export )?(function|const) ${name}\\b`, "m"));
  const rest = text.slice(at);
  const end = rest.search(/^\}[^\n]*\n/m);
  const line = rest.slice(0, rest.indexOf("\n"));
  return line.endsWith(";") ? `${line}\n` : `${rest.slice(0, rest.indexOf("\n", end) + 1)}`;
};
const cloneUrl = source("packages/shared/src/cloneUrl.ts").replace(/^import .*$/m, "");
const projects = source("packages/client-runtime/src/operations/projects.ts");
const add = source("apps/web/src/lib/addProjectToMachine.ts");
writeFileSync(
  join(scratch, "all.ts"),
  [
    `const isWindowsDrivePath = (value: string) => /^[a-zA-Z]:([/\\\\]|$)/.test(value);`,
    cloneUrl,
    take(projects, "projectSubdirectory"),
    take(add, "DEFAULT_COPIED_FILE_NAME"),
    take(add, "isDefaultCopiedFile"),
  ].join("\n"),
);
const upstreamCode = await import(join(scratch, "all.ts"));
const urls = [
  "git@github.com:owner/repo.git",
  "https://github.com/owner/repo.git",
  "https://user:secret@example.test/owner/repo?token=abc",
  "ssh://git@example.test/owner/repo",
  "ssh://git:secret@example.test:2222/owner/repo.git",
  "git+ssh://someone:pw@example.test/a/b",
  "https://example.test:8443/owner/repo",
  "http://token@example.test/group/sub/repo.git",
  "example.test:owner/repo",
  "git@example.test:/srv/git/repo.git",
  "git@example.test:owner/a repo",
  "https://example.test/owner/a%20repo",
  "ssh://example.test/owner/100%",
  "/srv/git/repo",
  "../repo",
  "C:\\code\\repo",
  "helper::https://user:pw@example.test/x",
  "git@example.test:../repo",
  "https://[::1]/owner/repo",
  "file:///srv/git/repo.git",
  "",
  "git@example.test:owner/repo.git?ref=main",
  "git@example.test:owner/repo?branch=a.git",
  "git@example.test:owner/repo/?tab=readme",
  "git@example.test:owner/re?po/x",
  "git@example.test:owner/repo?plain",
  "https://example.test/owner/nul",
  "https://example.test/owner/com1.git",
  "https://example.test/owner/console",
  "ssh://example.test/owner/a#b?c",
  "https://example.test/owner/a%2Fb",
  "https://example.test/owner/%ZZ",
  "https://dev.azure.com/org/project/_git/repo",
];
const names = [".env", ".env.local", "a/.envrc", ".dev.vars", ".environment", ".env.", "env", "x.env"];
const below = [
  ["/srv/repo", "/srv/repo"],
  ["/srv/repo", "/srv/repo/apps/web"],
  ["/srv/repo/", "/srv/repo/apps"],
  ["/srv/repo", "/srv/repository"],
  [null, "/srv/repo"],
  ["C:\\repo", "C:\\repo\\a\\b"],
];
const expected = {
  urls: urls.map((url) => ({
    url,
    clean: upstreamCode.withoutRemoteUrlCredentials(url),
    protocol: upstreamCode.cloneUrlProtocol(url),
    ssh: upstreamCode.cloneUrlForProtocol(url, "ssh"),
    https: upstreamCode.cloneUrlForProtocol(url, "https"),
    // Without a repository path the folder is the clone's name, which `projects.rs` has.
    ghq: upstreamCode.cloneUrlRepositoryPath(url),
  })),
  names: names.map((path) => ({ path, copied: upstreamCode.isDefaultCopiedFile(path) })),
  below: below.map(([root, workspace]) => ({
    root,
    workspace,
    is: upstreamCode.projectSubdirectory(root ?? undefined, workspace),
  })),
};
rmSync(scratch, { recursive: true });
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/second_machine.json", import.meta.url),
  `${JSON.stringify(expected, null, 2)}\n`,
);
