// Records what upstream's server answers to `sourceControl.publishRepository`,
// `publishHost`, `appAccess`, `starred`, `star` and the sign-in calls of a
// server without the GitHub app: the server itself is started, in the sandbox
// of `parity/`, with a `gh` that sends it to a GitHub of this script, which
// makes a bare repository on disk for each one asked for. Each case notes what
// GitHub was asked and what became of the checkout.
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
import http from "node:http";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { createRoot, createSandbox, removeRoot, withServer } from "./sandbox.mjs";

const here = dirname(fileURLToPath(import.meta.url));

// `{dir}` stands for the folder of the recording: the bare repositories are in
// `{dir}/remotes`. A repository's name says what becomes of it, below.
const publish = (repository, more = {}) => ({
  method: "sourceControl.publishRepository",
  input: { provider: "github", repository, visibility: "private", ...more },
});
const CASES = [
  { name: "a name of its own", ...publish("new-tool") },
  { name: "the viewer's by owner, over https", ...publish("Octo/named", { protocol: "https", visibility: "public" }) },
  { name: "an organization's, with a remote name", ...publish("acme/org-tool", { remoteName: "mine" }) },
  { name: "nothing committed yet", setup: ["rm -rf .git", "git init -q"], ...publish("empty") },
  { name: "ssh refused, then https", ...publish("octo/ssh-refused") },
  { name: "ssh asked for and refused", ...publish("octo/ssh-refused-only", { protocol: "ssh" }) },
  { name: "a push that fails", ...publish("octo/gone", { protocol: "https" }) },
  { name: "a detached head", setup: ["git checkout -q --detach"], ...publish("octo/detached") },
  { name: "origin is taken", setup: ["git remote add origin https://example.test/other.git"], ...publish("octo/second") },
  { name: "the remote is there", setup: ["git remote add already {dir}/remotes/kept.git"], ...publish("octo/kept") },
  { name: "a taken name", ...publish("octo/taken") },
  { name: "an organization not there", ...publish("nowhere/tool") },
  { name: "no provider chosen", ...publish("octo/x", { provider: "unknown" }) },
  { name: "where github publishes", method: "sourceControl.publishHost", input: { provider: "github" } },
  { name: "app access", method: "sourceControl.appAccess", input: { provider: "github", host: "github.com", repository: "octo/named" } },
  { name: "starred", method: "sourceControl.starred", input: { provider: "github", host: "github.com", repository: "octo/named" } },
  { name: "not starred", method: "sourceControl.starred", input: { provider: "github", host: "github.com", repository: "octo/plain" } },
  { name: "starred, no such repository path", method: "sourceControl.starred", input: { provider: "github", host: "github.com", repository: "octo" } },
  { name: "star", method: "sourceControl.star", input: { provider: "github", host: "github.com", repository: "octo/plain" } },
  { name: "star refused", method: "sourceControl.star", input: { provider: "github", host: "github.com", repository: "octo/forbidden" } },
  { name: "star of a path out", method: "sourceControl.star", input: { provider: "github", host: "github.com", repository: "../x" } },
  { name: "starred on gitlab", method: "sourceControl.starred", input: { provider: "gitlab", host: "gitlab.com", repository: "a/b" } },
  { name: "sign-in without the app", method: "sourceControl.signInStart", input: { provider: "github", host: "github.com" } },
  { name: "waiting for no sign-in", method: "sourceControl.signInWait", input: { provider: "github", host: "github.com" } },
  { name: "cancelling no sign-in", method: "sourceControl.signInCancel", input: { provider: "github", host: "github.com" } },
  { name: "sign-in to gitlab", method: "sourceControl.signInStart", input: { provider: "gitlab", host: "gitlab.com" } },
];

const root = createRoot();
const recorded = [];
let closeGitHub;
try {
  const sandbox = createSandbox(root, "a");
  const dir = join(sandbox.dir, "cases");
  const remotes = join(dir, "remotes");
  mkdirSync(remotes, { recursive: true });
  const fill = (value) => JSON.parse(JSON.stringify(value).replaceAll("{dir}", dir));
  const shown = (text) => text.replaceAll(dir, "{dir}");

  let asked = [];
  // What is made is where a push can go; `ssh-refused*` are reached over an
  // `ssh` that turns everyone away, `gone` is nowhere.
  const made = (owner, name) => {
    const path = join(remotes, `${name}.git`);
    if (name === "gone") return { ssh: join(remotes, "nowhere.git"), url: join(remotes, "nowhere.git") };
    execFileSync("git", ["init", "-q", "--bare", path], { env: sandbox.env });
    return { ssh: name.startsWith("ssh-refused") ? `git@github.com:${owner}/${name}.git` : path, url: path };
  };
  const answer = (method, path, body) => {
    if (method === "GET" && path === "/user") return [200, { login: "octo" }];
    const owner = /^\/(?:user|orgs\/([^/]+))\/repos$/.exec(path);
    if (method === "POST" && owner) {
      const login = owner[1] ?? "octo";
      if (body.name === "taken") {
        const errors = [{ resource: "Repository", code: "custom", field: "name", message: "name already exists on this account" }];
        return [422, { message: "Repository creation failed.", errors }];
      }
      if (login === "nowhere") return [404, { message: "Not Found" }];
      const at = made(login, body.name);
      return [201, { full_name: `${login}/${body.name}`, html_url: at.url, ssh_url: at.ssh }];
    }
    const starred = /^\/user\/starred\/([^/]+)\/([^/]+)$/.exec(path);
    if (starred) {
      if (starred[2] === "forbidden") return [403, { message: "Forbidden" }];
      if (method === "PUT") return [204, null];
      return starred[2] === "named" ? [204, null] : [404, { message: "Not Found" }];
    }
    return [404, { message: "Not Found" }];
  };
  const server = http.createServer((request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      const text = Buffer.concat(chunks).toString();
      const body = text === "" ? null : JSON.parse(text);
      const [status, reply] = answer(request.method, request.url, body);
      // The server also looks for pull requests of its own accord.
      if (!request.url.includes("graphql"))
        asked.push({ method: request.method, path: request.url, body, status, reply });
      response.writeHead(status, { "content-type": "application/json" });
      response.end(reply === null ? "" : JSON.stringify(reply));
    });
  });
  const socket = join(sandbox.dir, "gh.sock");
  await new Promise((done) => server.listen(socket, done));
  closeGitHub = () => {
    server.closeAllConnections();
    server.close();
  };
  const tool = (name, script) => {
    writeFileSync(join(sandbox.bin, name), `#!/bin/sh\n${script}\n`);
    chmodSync(join(sandbox.bin, name), 0o755);
  };
  tool("gh", `case "$1 $2" in\n  "auth token") echo test-token ;;\n  "config get") case "$3" in http_unix_socket) echo '${socket}' ;; user) echo octo ;; *) exit 1 ;; esac ;;\n  *) exit 1 ;;\nesac`);
  tool("ssh", `echo "git@github.com: Permission denied (publickey)." >&2\nexit 255`);

  const git = (cwd, args) => {
    try {
      return execFileSync("git", args, { cwd, env: sandbox.env, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();
    } catch {
      return "";
    }
  };
  await withServer(sandbox, async (client) => {
    for (const [index, test] of CASES.entries()) {
      const cwd = join(dir, `case-${index}`);
      execFileSync("git", ["clone", "-q", "--no-hardlinks", sandbox.project, cwd], { env: sandbox.env });
      execFileSync("git", ["remote", "remove", "origin"], { cwd, env: sandbox.env });
      for (const line of fill(test.setup ?? [])) execFileSync("/bin/sh", ["-c", line], { cwd, env: sandbox.env });
      asked = [];
      const publishes = test.method === "sourceControl.publishRepository" || test.method === "sourceControl.publishHost";
      const input = publishes ? { cwd, ...test.input } : test.input;
      const { exit, clientError } = await client.call(test.method, input, { timeoutMs: 60_000 });
      if (!exit) throw new Error(`${test.name}: ${clientError}`);
      let said;
      if (exit._tag === "Success") said = { ok: exit.value ?? null };
      else {
        const [{ error, defect }] = exit.cause;
        const { cause, ...rest } = error ?? { defect };
        said = { error: rest };
      }
      const after = publishes
        ? {
            remotes: git(cwd, ["remote", "-v"]).split("\n").filter(Boolean),
            tracked: git(cwd, ["config", "--get-regexp", "^branch\\."]).split("\n").filter(Boolean),
          }
        : undefined;
      recorded.push(JSON.parse(shown(JSON.stringify({ ...test, answer: said, requests: asked, ...(after ? { after } : {}) }))));
      console.log(`${test.name}: ${exit._tag}`);
    }
  });
} finally {
  closeGitHub?.();
  removeRoot(root);
}
writeFileSync(join(here, "expected", "publish.json"), `${JSON.stringify(recorded, null, 1)}\n`);
process.exit(0);
