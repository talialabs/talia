// Records what upstream's server answers to `sourceControl.lookupRepository`
// (and a `cloneRepository` that looks up) for GitLab, Forgejo, Bitbucket and
// Azure DevOps, and what it asked their programs and Bitbucket's API, with
// scripted tools on its PATH and a server of this script's own in Bitbucket's
// place. Every name, host and token is made up. The tools go into the
// expectation, and the Rust test runs the same ones.
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { createRoot, createSandbox, removeRoot, withServer } from "./sandbox.mjs";

const here = dirname(fileURLToPath(import.meta.url));

const quote = (text) => `'${text.replaceAll("'", "'\\''")}'`;
/** One invocation a tool knows: its arguments as one string, and what it does. */
const on = (args, stdout = "", exit = 0, stderr = "") => ({ args, stdout, stderr, exit });

/**
 * A tool as a shell script of builtins: it notes what it was asked (the
 * arguments, the variables named and standard input when an argument says so)
 * and answers. A pattern with `*` at its end matches the arguments before it.
 */
function script(calls, variables = []) {
  const branches = calls.map((call) => {
    const pattern = call.args.endsWith("*") ? `${quote(call.args.slice(0, -1))}*` : quote(call.args);
    return `  ${pattern}) printf '%s' ${quote(call.stdout)}; printf '%s' ${quote(call.stderr)} >&2; exit ${call.exit} ;;`;
  });
  const noted = variables.map((name) => ` ${name}=$\{${name}-unset}`).join("");
  return [
    "#!/bin/sh",
    'input=""',
    'case "$*" in *@-*|*"--input -"*) while IFS= read -r line || [ -n "$line" ]; do input="$input$line"; done ;; esac',
    `printf '%s\\n' "$*${noted}\${input:+ <<$input}" >> "$0.asked"`,
    'case "$*" in',
    ...branches,
    "  *) exit 1 ;;",
    "esac",
    "",
  ].join("\n");
}

const gitlabProject = (path, host = "gitlab.example.test") =>
  JSON.stringify({
    path_with_namespace: path,
    web_url: `https://${host}/${path}`,
    http_url_to_repo: `https://${host}/${path}.git`,
    ssh_url_to_repo: `git@${host}:${path}.git`,
  });
const glab = (...calls) => ({ calls, variables: ["GITLAB_HOST", "GITLAB_TOKEN"] });

const forge = (host, path) =>
  JSON.stringify({ full_name: path, clone_url: `${host}/${path}.git`, ssh_url: `git@${new URL(host).host}:${path}.git` });
const gtLogins = (...logins) =>
  on("auth status --json host,user,active", JSON.stringify(logins.map(([host, user = "octo", active = true]) => ({ host, user, active }))));
const gtApi = (host, user, path, body, status = 200) =>
  on(
    `api --include --host ${host} --user ${user} --method GET ${host}/api/v1/${path}`,
    body,
    status < 300 ? 0 : 1,
    `HTTP/1.1 ${status} X\ncontent-type: application/json\n`,
  );
const gt = (...calls) => ({ calls: [on("version", "Version: 2.0.0\n"), ...calls] });
const fj = (...calls) => ({ calls: [on("version", "fj 0.6.0\n"), ...calls] });
const keys = (...hosts) => ({
  ".local/share/forgejo-cli/keys.json": JSON.stringify({
    hosts: Object.fromEntries(hosts.map((host) => [host, { type: "Application", token: "made-up-fj-token" }])),
  }),
});

const bitbucketRepository = (full, clones = true) =>
  JSON.stringify({
    full_name: full,
    links: {
      html: { href: `https://bitbucket.org/${full}` },
      ...(clones
        ? {
            clone: [
              { name: "https", href: `https://bitbucket.org/${full}.git` },
              { name: "ssh", href: `git@bitbucket.org:${full}.git` },
            ],
          }
        : {}),
    },
  });

const azureRepository = (project, name) =>
  JSON.stringify({
    name,
    project: { name: project },
    webUrl: `https://dev.azure.com/acme/${project}/_git/${name}`,
    remoteUrl: `https://acme@dev.azure.com/acme/${project}/_git/${name}`,
    sshUrl: `git@ssh.dev.azure.com:v3/acme/${project}/${name}`,
  });
const az = (...calls) => ({ calls });
const azShow = (tail, body = azureRepository("Shop", "site"), exit = 0, stderr = "") =>
  on(`repos show --detect ${tail}`, body, exit, stderr);

const MISSING = undefined;
const AZURE_REMOTE = "https://acme@dev.azure.com/acme/Shop/_git/site";

const CASES = [
  // GitLab
  { name: "gitlab: a project by its path", provider: "gitlab", repository: " group/sub/app ", tools: { glab: glab(on("api projects/group%2Fsub%2Fapp", gitlabProject("group/sub/app"))) } },
  { name: "gitlab: by a page of it, on its own host", provider: "gitlab", repository: "https://GitLab.Example.Test:8443/group/app/-/tree/main", tools: { glab: glab(on("api --hostname gitlab.example.test:8443 projects/group%2Fapp", gitlabProject("group/app"))) } },
  { name: "gitlab: by its clone URL", provider: "gitlab", repository: "https://gitlab.example.test/group/app.git", tools: { glab: glab(on("api --hostname gitlab.example.test projects/group%2Fapp", gitlabProject("group/app"))) } },
  { name: "gitlab: no such project", provider: "gitlab", repository: "group/gone", tools: { glab: glab(on("api projects/group%2Fgone", "", 1, "glab: 404 Project Not Found (HTTP 404)\n")) } },
  { name: "gitlab: signed out", provider: "gitlab", repository: "group/app", tools: { glab: glab(on("api projects/group%2Fapp", "", 1, "glab: 401 Unauthorized (HTTP 401). Run `glab auth login` to authenticate.\n")) } },
  { name: "gitlab: no glab", provider: "gitlab", repository: "group/app", tools: { glab: MISSING } },
  { name: "gitlab: an answer that is no project", provider: "gitlab", repository: "group/app", tools: { glab: glab(on("api projects/group%2Fapp", "{}")) } },
  { name: "gitlab: the token is for gitlab.com", provider: "gitlab", repository: "group/app", env: { GITLAB_TOKEN: "made-up-gitlab-token" }, tools: { glab: glab(on("api projects/group%2Fapp", gitlabProject("group/app", "gitlab.com"))) } },
  { name: "gitlab: the token is not for another host", provider: "gitlab", repository: "https://gitlab.example.test/group/app", env: { GITLAB_TOKEN: "made-up-gitlab-token" }, tools: { glab: glab(on("api --hostname gitlab.example.test projects/group%2Fapp", gitlabProject("group/app"))) } },
  { name: "gitlab: nor for the host of the folder's remote", provider: "gitlab", repository: "group/app", remote: "https://gitlab.example.test/group/other.git", env: { GITLAB_TOKEN: "made-up-gitlab-token" }, tools: { glab: glab(on("api projects/group%2Fapp", gitlabProject("group/app"))) } },

  // The host is read once, from the address as JavaScript trims it.
  { name: "gitlab: a byte order mark before an address keeps the token home", provider: "gitlab", repository: "\uFEFFhttps://gitlab.example.test/group/app", env: { GITLAB_TOKEN: "made-up-gitlab-token" }, tools: { glab: glab(on("api --hostname gitlab.example.test projects/group%2Fapp", gitlabProject("group/app"))) } },
  { name: "gitlab: an address with a user on the token's host", provider: "gitlab", repository: "https://octo@gitlab.com/group/app", env: { GITLAB_TOKEN: "made-up-gitlab-token" }, tools: { glab: glab(on("api --hostname gitlab.com projects/group%2Fapp", gitlabProject("group/app", "gitlab.com"))) } },
  { name: "gitlab: an address with the default port", provider: "gitlab", repository: "https://gitlab.com:443/group/app", env: { GITLAB_TOKEN: "made-up-gitlab-token" }, tools: { glab: glab(on("api --hostname gitlab.com projects/group%2Fapp", gitlabProject("group/app", "gitlab.com"))) } },

  // Forgejo and Gitea
  { name: "forgejo: an ssh:// address with its own port", provider: "forgejo", repository: "ssh://git@two.example.test:2222/acme/app.git", tools: { gt: gt(gtLogins(["https://one.example.test"], ["https://two.example.test"]), gtApi("https://two.example.test", "octo", "repos/acme/app", forge("https://two.example.test", "acme/app"))) } },
  { name: "forgejo: an ssh:// address with a port asks fj's server", provider: "forgejo", repository: "ssh://git@one.example.test:2222/acme/app.git", files: keys("one.example.test"), tools: { fj: fj(on("--host https://one.example.test whoami", "", 1, "unauthorized\n")) } },
  { name: "forgejo: owner/name on gt's one server", provider: "forgejo", repository: "acme/app", tools: { gt: gt(gtLogins(["https://code.example.test"]), gtApi("https://code.example.test", "octo", "repos/acme/app", forge("https://code.example.test", "acme/app"))) } },
  { name: "forgejo: a name of one's own", provider: "forgejo", repository: "app.git", tools: { gt: gt(gtLogins(["https://code.example.test"]), gtApi("https://code.example.test", "octo", "repos/octo/app", forge("https://code.example.test", "octo/app"))) } },
  { name: "forgejo: no such repository", provider: "forgejo", repository: "acme/gone", tools: { gt: gt(gtLogins(["https://code.example.test"]), gtApi("https://code.example.test", "octo", "repos/acme/gone", "{}", 404)) } },
  { name: "forgejo: no program", provider: "forgejo", repository: "acme/app", tools: {} },
  { name: "forgejo: signed in nowhere", provider: "forgejo", repository: "acme/app", tools: { gt: gt(gtLogins()) } },
  { name: "forgejo: a gt of another make", provider: "forgejo", repository: "acme/app", tools: { gt: { calls: [on("version", "", 1)] } } },
  { name: "forgejo: several servers, the default one", provider: "forgejo", repository: "acme/app", tools: { gt: gt(gtLogins(["https://one.example.test"], ["https://two.example.test", "hex"]), on("config get default_host", "https://two.example.test/\n"), gtApi("https://two.example.test", "hex", "repos/acme/app", forge("https://two.example.test", "acme/app"))) } },
  { name: "forgejo: several servers and no default", provider: "forgejo", repository: "acme/app", tools: { gt: gt(gtLogins(["https://one.example.test"], ["https://two.example.test"]), on("config get default_host", "", 1)) } },
  { name: "forgejo: a URL names the server", provider: "forgejo", repository: "https://two.example.test/acme/app.git", tools: { gt: gt(gtLogins(["https://one.example.test"], ["https://two.example.test"]), gtApi("https://two.example.test", "octo", "repos/acme/app", forge("https://two.example.test", "acme/app"))) } },
  { name: "forgejo: an SSH address names the server", provider: "forgejo", repository: "git@two.example.test:acme/app.git", tools: { gt: gt(gtLogins(["https://one.example.test"], ["https://two.example.test"]), gtApi("https://two.example.test", "octo", "repos/acme/app", forge("https://two.example.test", "acme/app"))) } },
  { name: "forgejo: a URL of a server nobody is signed in to", provider: "forgejo", repository: "https://three.example.test/acme/app", tools: { gt: gt(gtLogins(["https://one.example.test"])) } },
  { name: "forgejo: an instance below a path", provider: "forgejo", repository: "git/acme/app", tools: { gt: gt(gtLogins(["https://code.example.test/git"]), gtApi("https://code.example.test/git", "octo", "repos/acme/app", forge("https://code.example.test/git", "acme/app"))) } },
  { name: "forgejo: fj signed in to two servers", provider: "forgejo", repository: "acme/app", files: keys("one.example.test", "two.example.test"), tools: { fj: fj() } },
  { name: "forgejo: fj is refused", provider: "forgejo", repository: "acme/app", files: keys("one.example.test"), tools: { fj: fj(on("--host https://one.example.test whoami", "", 1, "unauthorized\n")) } },
  { name: "forgejo: keys of an fj that is gone leave gt", provider: "forgejo", repository: "acme/app", files: keys("one.example.test"), tools: { gt: gt(gtLogins(["https://code.example.test"]), gtApi("https://code.example.test", "octo", "repos/acme/app", forge("https://code.example.test", "acme/app"))) } },

  // Bitbucket
  { name: "bitbucket: workspace/repository with a token", provider: "bitbucket", repository: "acme/app", env: { T3CODE_BITBUCKET_ACCESS_TOKEN: "made-up-access-token" }, api: [200, bitbucketRepository("acme/app")] },
  { name: "bitbucket: its URL, with the email and token of Settings", provider: "bitbucket", repository: "https://bitbucket.org/acme/app.git", settings: { sourceControlHosts: { bitbucket: { email: "somebody@example.test", apiToken: "made-up-api-token" } } }, env: { T3CODE_BITBUCKET_ACCESS_TOKEN: "made-up-access-token" }, api: [200, bitbucketRepository("acme/app")] },
  { name: "bitbucket: no clone links", provider: "bitbucket", repository: "acme/app", env: { T3CODE_BITBUCKET_EMAIL: "somebody@example.test", T3CODE_BITBUCKET_API_TOKEN: "made-up-api-token" }, api: [200, bitbucketRepository("acme/app", false)] },
  { name: "bitbucket: without a token", provider: "bitbucket", repository: "acme/app", api: [200, bitbucketRepository("acme/app")] },
  { name: "bitbucket: no such repository", provider: "bitbucket", repository: "acme/gone", api: [404, "{}"] },
  { name: "bitbucket: the token is refused", provider: "bitbucket", repository: "acme/app", env: { T3CODE_BITBUCKET_ACCESS_TOKEN: "made-up-access-token" }, api: [401, "{}"] },
  { name: "bitbucket: an error of theirs", provider: "bitbucket", repository: "acme/app", api: [500, "{}"] },
  { name: "bitbucket: a name of its own", provider: "bitbucket", repository: "app" },

  // Azure DevOps
  { name: "azure: project/repository", provider: "azure-devops", repository: "Shop/site", tools: { az: az(azShow("true --repository=site --project=Shop*")) } },
  { name: "azure: in an Azure checkout", provider: "azure-devops", repository: "site", remote: AZURE_REMOTE, tools: { az: az(azShow("false --repository=site*")) } },
  { name: "azure: another project from an Azure checkout", provider: "azure-devops", repository: "Other/lib", remote: AZURE_REMOTE, tools: { az: az(azShow("false --repository=lib --project=Other*", azureRepository("Other", "lib"))) } },
  { name: "azure: by its URL", provider: "azure-devops", repository: "git@ssh.dev.azure.com:v3/acme/Shop/site", tools: { az: az(azShow("true --repository=site --project=Shop --organization https://dev.azure.com/acme*")) } },
  { name: "azure: a name that az would read as a file", provider: "azure-devops", repository: "@secrets", tools: { az: az(azShow("true --repository=@-*")) } },
  { name: "azure: no az", provider: "azure-devops", repository: "Shop/site", tools: { az: MISSING } },
  { name: "azure: not found", provider: "azure-devops", repository: "Shop/gone", tools: { az: az(azShow("true --repository=gone*", "", 1, "TF401019: The Git repository with name or identifier gone does not exist.\n")) } },
  { name: "azure: signed out", provider: "azure-devops", repository: "Shop/site", tools: { az: az(azShow("true --repository=site*", "", 1, "Please run 'az devops login'.\n")) } },

  { name: "azure: a project id that is none", provider: "azure-devops", repository: "@Shop/@site", tools: { az: az(on("devops project show --detect true --project=@-*", JSON.stringify({ id: "@secrets" }))) } },

  // A clone looks up too.
  { name: "a clone of a project that is not there", method: "clone", provider: "gitlab", repository: "group/gone", tools: { glab: glab(on("api projects/group%2Fgone", "", 1, "glab: 404 Project Not Found (HTTP 404)\n")) } },
  { name: "a clone with no glab", method: "clone", provider: "gitlab", repository: "group/app", tools: { glab: MISSING } },
];

/** What of a tool's log is about the lookup: the server's own probes are not. */
const ASKED = { glab: /^api /, gt: /^(?:api |config |auth status --json)/, fj: /^(?:version|--host)/, az: /^(?:repos|devops) / };

const answers = [];
const api = createServer((request, response) => {
  answers.push({ method: request.method, path: request.url, authorization: request.headers.authorization ?? null });
  const [status, body] = api.next ?? [500, "{}"];
  response.writeHead(status, { "content-type": "application/json" });
  response.end(body);
});
await new Promise((resolve) => api.listen(0, "127.0.0.1", resolve));
const apiBase = `http://127.0.0.1:${api.address().port}/2.0`;

const only = process.env.ONLY;
const recorded = [];
const root = createRoot();
try {
  for (const [index, test] of CASES.entries()) {
    if (only && !test.name.includes(only)) continue;
    const sandbox = createSandbox(root, `c${index}`);
    Object.assign(sandbox.env, test.env ?? {}, { T3CODE_BITBUCKET_API_BASE_URL: apiBase });
    const cwd = join(sandbox.dir, "folder");
    mkdirSync(cwd, { recursive: true });
    const git = (...args) => execFileSync("git", args, { cwd, env: sandbox.env });
    git("init", "--quiet");
    if (test.remote) git("remote", "add", "origin", test.remote);
    for (const [file, content] of Object.entries(test.files ?? {})) {
      mkdirSync(dirname(join(sandbox.home, file)), { recursive: true });
      writeFileSync(join(sandbox.home, file), content);
    }
    const tools = {};
    for (const [name, tool] of Object.entries(test.tools ?? {})) {
      if (!tool) continue;
      tools[name] = script(tool.calls, tool.variables);
      writeFileSync(join(sandbox.bin, name), tools[name]);
      chmodSync(join(sandbox.bin, name), 0o755);
    }
    if (test.settings) {
      writeFileSync(
        join(sandbox.base, "userdata", "settings.json"),
        JSON.stringify({ enableProviderUpdateChecks: false, ...test.settings }),
      );
    }
    api.next = test.api;
    const request = { provider: test.provider, repository: test.repository };
    let answer;
    const asked = {};
    await withServer(sandbox, async (client) => {
      // What the server asked about on its own while it started is not the lookup's.
      for (const name of Object.keys(tools)) writeFileSync(join(sandbox.bin, `${name}.asked`), "");
      answers.length = 0;
      const [method, input] =
        test.method === "clone"
          ? ["sourceControl.cloneRepository", { ...request, destinationPath: join(cwd, "made") }]
          : ["sourceControl.lookupRepository", { ...request, cwd }];
      const { exit, clientError } = await client.call(method, input, { timeoutMs: 60_000 });
      if (!exit) throw new Error(`${test.name}: ${clientError}`);
      if (exit._tag === "Success") answer = { ok: exit.value };
      else {
        const [{ error, defect }] = exit.cause;
        const { cause, ...said } = error ?? { defect };
        answer = { error: said };
      }
      for (const name of Object.keys(tools)) {
        const log = join(sandbox.bin, `${name}.asked`);
        const lines = existsSync(log) ? readFileSync(log, "utf8").split("\n") : [];
        const about = lines.filter((line) => ASKED[name].test(line));
        if (about.length) asked[name] = about;
      }
    });
    const made = {
      name: test.name,
      method: test.method ?? "lookup",
      input: request,
      ...(test.remote ? { remote: test.remote } : {}),
      ...(test.env ? { env: test.env } : {}),
      ...(test.files ? { files: test.files } : {}),
      ...(test.settings ? { settings: test.settings } : {}),
      tools,
      ...(test.api ? { api: test.api } : {}),
      answer,
      asked,
      sent: answers.map((each) => ({ ...each, path: each.path.replace(/^\/2\.0/, "") })),
    };
    recorded.push(JSON.parse(JSON.stringify(made).replaceAll(cwd, "{cwd}")));
    console.log(`${test.name}: ${JSON.stringify(answer)} ${JSON.stringify(asked)} ${answers.length || ""}`);
  }
} finally {
  api.close();
  removeRoot(root);
}
if (!only) writeFileSync(join(here, "expected", "lookup.json"), `${JSON.stringify(recorded, null, 1)}\n`);
process.exit(0);
