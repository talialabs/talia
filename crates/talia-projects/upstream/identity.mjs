// Asks upstream's repository identity resolver about made-up repositories and
// records what it says, into tests/fixtures/identity.json.
//
//   . scripts/upstream-env.sh
//   node crates/talia-projects/upstream/identity.mjs
//
// tests/it/identity.rs builds the same repositories with the recorded git
// commands.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { load } from "./lib.mjs";

const scratch = NodeFS.realpathSync(
  NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-identity-fixtures-")),
);
const home = NodePath.join(scratch, "home");
NodeFS.mkdirSync(home);
for (const name of Object.keys(process.env)) {
  if (name.startsWith("GIT_")) delete process.env[name];
}
process.env.HOME = home;
process.env.GIT_CONFIG_NOSYSTEM = "1";

// ssh reads the config of whoever runs it, whatever HOME says, so both sides
// get this one instead: `ssh -G [user@]host`.
const ssh = `#!/bin/sh
host=\${2#*@}
case $host in
  work) echo "hostname github.com" ;;
  ssh.corp.example) echo "hostname elsewhere.example" ;;
  *) echo "hostname $host" ;;
esac
`;
const tools = NodePath.join(scratch, "tools");
NodeFS.mkdirSync(tools);
NodeFS.writeFileSync(NodePath.join(tools, "ssh"), ssh, { mode: 0o755 });
process.env.PATH = `${tools}${NodePath.delimiter}${process.env.PATH}`;

const Effect = await load("node_modules/effect/dist/Effect.js");
const Layer = await load("node_modules/effect/dist/Layer.js");
const References = await load("node_modules/effect/dist/References.js");
const NodeServices = await load("node_modules/@effect/platform-node/dist/NodeServices.js");
const Resolver = await load("src/project/RepositoryIdentityResolver.ts");

const repository = (...remotes) => [
  ["init", "-q"],
  ...remotes.map(([name, url]) => ["remote", "add", name, url]),
];
const one = (url) => repository(["origin", url]);

const cases = [
  ["a plain folder", []],
  ["no remote", repository()],
  ["https", one("https://github.com/Acme/Widgets.git")],
  ["scp", one("git@github.com:acme/widgets.git")],
  ["a group below a group", one("ssh://git@gitlab.com/group/sub/project.git")],
  [
    "a fork",
    repository(
      ["origin", "git@github.com:me/widgets.git"],
      ["upstream", "https://github.com/acme/widgets.git"],
    ),
  ],
  [
    "neither name, the first by name",
    repository(["zeta", "https://github.com/z/z.git"], ["Alpha", "https://github.com/a/a.git"]),
  ],
  [
    "marked as the base",
    [
      ...repository(
        ["origin", "https://github.com/me/widgets.git"],
        ["upstream", "https://github.com/acme/widgets.git"],
      ),
      ["config", "remote.origin.gh-resolved", "base"],
    ],
  ],
  [
    "marked with a repository",
    [
      ...repository(
        ["origin", "https://github.com/me/widgets.git"],
        ["other", "https://github.com/Acme/Widgets.git"],
      ),
      ["config", "remote.origin.gh-resolved", "acme/widgets"],
    ],
  ],
  ["a password in the URL", one("https://user:secret@bitbucket.org/Team/Repo.git?x=1")],
  ["azure over ssh", one("git@ssh.dev.azure.com:v3/org/proj/repo")],
  ["azure over https", one("https://dev.azure.com/org/My%20Project/_git/My%20Repo")],
  ["gitlab over 443", one("ssh://git@altssh.gitlab.com:443/group/project.git")],
  ["bitbucket over 443", one("git@altssh.bitbucket.org:team/repo.git")],
  ["tanstack source", one("https://source.tanstack.com/@scope/repo.git")],
  ["codeberg", one("https://codeberg.org/owner/repo")],
  ["gitcafe", one("https://git.cafe/owner/repo.git")],
  ["an unknown host with a port", one("https://git.example.com:8443/team/app.git")],
  ["an uppercase host and a slash", one("https://GitHub.com/Acme/Widgets/")],
  ["a self hosted forge", one("https://gitlab.example.com/team/app")],
  ["a local path", one("/somewhere/else.git")],
  ["a file URL", one("file:///somewhere/else.git")],
  [
    "a shorthand",
    [...one("github:acme/widgets"), ["config", "url.https://github.com/.insteadOf", "github:"]],
  ],
  [
    "rewritten to a mirror",
    [
      ...one("https://github.com/acme/widgets.git"),
      ["config", "url.https://mirror.example.com/.insteadOf", "https://github.com/"],
    ],
  ],
  ["a bare repository", [["init", "-q", "--bare"], ["remote", "add", "origin", "https://github.com/a/bare.git"]]],
  ["an ssh alias", one("git@work:acme/widgets.git")],
  ["a dotted host keeps its name", one("git@ssh.corp.example:team/app")],
  ["below the root", one("https://github.com/acme/widgets.git"), "sub/folder"],
];

const git = (cwd, args) =>
  NodeChildProcess.execFileSync("git", args, { cwd, stdio: "pipe" });

const resolve = (folder) =>
  Effect.runPromise(
    Effect.flatMap(Resolver.RepositoryIdentityResolver, (resolver) => resolver.resolve(folder)).pipe(
      Effect.provide(Resolver.layer.pipe(Layer.provideMerge(NodeServices.layer))),
      Effect.provideService(References.MinimumLogLevel, "Error"),
    ),
  );

const recorded = [];
for (const [index, [name, setup, below = ""]] of cases.entries()) {
  const root = NodePath.join(scratch, `case-${index}`);
  NodeFS.mkdirSync(NodePath.join(root, below), { recursive: true });
  for (const args of setup) git(root, args);
  const identity = await resolve(NodePath.join(root, below));
  recorded.push({ name, setup, below, identity: JSON.parse(JSON.stringify(identity).replaceAll(root, "{root}")) });
}

const fixtures = NodePath.join(import.meta.dirname, "../tests/fixtures/identity.json");
NodeFS.writeFileSync(fixtures, `${JSON.stringify({ ssh, cases: recorded }, null, 1)}\n`);
NodeFS.rmSync(scratch, { recursive: true, force: true });
console.log(`${recorded.length} cases`);
