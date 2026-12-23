// Writes expected/links.json: what the web app's own code reads in made-up addresses: which thread a
// link names, and where a change request's or an issue's link opens. Needs
// `. scripts/upstream-env.sh`, then `node links.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const runtime = "packages/client-runtime/src";
// The modules are run where they lie, so the checkout has to have the web app's text of them.
execFileSync("git", ["-C", upstream, "diff", "--quiet", "HEAD", WEB, "--",
  `${runtime}/changeRequestLinks.ts`, `${runtime}/issueLinks.ts`, `${runtime}/sourceControlClients.ts`,
  "packages/shared/src/threadLinks.ts", "packages/shared/src/git.ts",
  "packages/source-control-definitions", "packages/source-control-*/src/shared"]);
const load = (path) => import(pathToFileURL(join(upstream, path)));
const requests = await load(`${runtime}/changeRequestLinks.ts`);
const issues = await load(`${runtime}/issueLinks.ts`);
const threads = await load("packages/shared/src/threadLinks.ts");
const { sourceControlClients } = await load(`${runtime}/sourceControlClients.ts`);

let seed = 11;
const random = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
const one = (values) => values[Math.floor(random() * values.length)];

// Projects as the server says them, one of each kind of host and some odd ones.
const identity = (provider, key, more = {}) => ({
  canonicalKey: key,
  locator: { source: "git-remote", remoteName: "origin", remoteUrl: `https://${key}.git` },
  provider,
  displayName: key.split("/").slice(1).join("/"),
  ...more,
});
const ssh = (value) => ({ ...value, locator: { ...value.locator, remoteUrl: `git@${value.canonicalKey.replace("/", ":")}.git` } });
const identities = [
  identity("github", "github.com/harbour/lighthouse", { owner: "harbour", name: "lighthouse" }),
  ssh(identity("github", "github.com/harbour/map")),
  identity("github", "github.example.com/harbour/buoy"),
  identity("github", "github.com/fork/lighthouse", {
    origin: { canonicalKey: "github.com/harbour/lighthouse", remoteUrl: "https://github.com/harbour/lighthouse.git" },
  }),
  identity("gitlab", "gitlab.com/harbour/tides/charts"),
  identity("gitlab", "altssh.gitlab.com/harbour/chart"),
  identity("forgejo", "codeberg.org/harbour/lamp", { webUrl: "https://codeberg.org/harbour/lamp" }),
  identity("forgejo", "git.example.com:3000/sub/harbour/horn", { webUrl: "https://git.example.com:3000/sub/harbour/horn" }),
  identity("bitbucket", "bitbucket.org/harbour/pier"),
  identity("azure-devops", "dev.azure.com/acme/sea/_git/web"),
  identity("azure-devops", "acme.visualstudio.com/defaultcollection/sea/_git/web"),
  identity("gitcafe", "git.cafe/harbour/kettle"),
  identity("unknown", "example.org/harbour/other"),
  null,
];

const owners = ["harbour", "Harbour", "fork", "acme", "other"];
const repos = ["lighthouse", "Map", "buoy", "tides/charts", "chart", "lamp", "horn", "pier", "kettle", "web"];
const hosts = ["github.com", "github.example.com", "gitlab.com", "codeberg.org", "git.example.com:3000",
  "bitbucket.org", "dev.azure.com", "acme.visualstudio.com", "git.cafe", "example.org", "GitHub.com"];
const routes = ["pull", "pulls", "-/merge_requests", "pull-requests", "pullrequest", "issues", "-/issues",
  "-/work_items", "_workitems/edit", "commit", "tree/main", "-/issues/incident"];
const tails = ["", "", "/", "/files", "#issuecomment-1", "?tab=x"];
const address = () => {
  const host = one(hosts);
  const scheme = one(["https://", "https://", "https://", "http://"]);
  const number = one(["1", "42", "0", "007", "x"]);
  const route = one(routes);
  let path = `${one(owners)}/${one(repos)}`;
  if (host.startsWith("git.example") && random() < 0.6) path = `sub/${path}`;
  if (host.includes("azure") || host.includes("visualstudio")) {
    const project = one(["sea", "Sea%20North"]);
    path = one([`acme/${project}/_git/web`, `acme/${project}`, `${project}/_git/web`, `defaultcollection/${project}`, project]);
  }
  return `${scheme}${host}/${path}/${route}/${number}${one(tails)}`;
};
// The addresses that match something, on top of the made-up ones.
const real = identities.flatMap((id) => {
  if (!id) return [];
  const [host, ...path] = id.canonicalKey.split("/");
  const repo = path.join("/");
  return ["pull/7", "pulls/7", "-/merge_requests/7", "pull-requests/7", "pullrequest/7", "issues/7",
    "-/issues/7", "_workitems/edit/7"].map((tail) => `https://${host}/${repo}/${tail}`);
});

const cases = [];
const addresses = [...real, ...Array.from({ length: 500 }, address), "mailto:a@b.c", "not a url", "#anchor"];
for (const url of addresses) {
  const chosen = identities.map((value, at) => ({ value, at })).filter(() => random() < 0.5);
  const first = chosen.length ? chosen : [{ value: identities[0], at: 0 }];
  // The address's own project is mostly among them.
  const listed = random() < 0.7 ? identities.map((value, at) => ({ value, at })) : first;
  if (random() < 0.5) listed.reverse();
  const current = one([...listed.map((p) => `p${p.at}`), "p99"]);
  const projects = listed.map((p) => ({ id: `p${p.at}`, environmentId: "e", repositoryIdentity: p.value }));
  const lend = random() < 0.8;
  const open = requests.resolveChangeRequestLinkTarget({
    url, projects, configLoaded: () => true, environmentId: "e", projectId: current, lendHostProject: lend });
  const card = requests.resolvePullRequestPreviewTarget({
    environmentId: "e", projects, pullRequestsEnabled: true, url, projectId: current });
  const issue = issues.resolveIssueLinkTarget({ url, projects, preferredProjectId: current });
  cases.push({
    url, projects: listed.map((p) => p.at), current, lend,
    open: open && { project: open.project.id, host: open.host, repository: open.repository, number: open.number },
    card: card && { project: card.input.projectId, host: card.input.host, repository: card.input.repository, number: card.input.number },
    issue: issue && { project: issue.ref.projectId, tracker: issue.ref.tracker, host: issue.ref.host,
      scope: issue.ref.scope, key: issue.ref.key },
  });
}

const origins = ["http://localhost:3773", "https://box.example.com"];
const hrefs = [
  "t3-thread://v1/thread-1", "t3-thread://v1/", "t3-thread://v1/a%20b", "t3-thread://v2/env/thread-1",
  "t3-thread://v2/env/a/b", "t3-thread://v2//x", "t3-thread://v2/env", "t3-thread://v3/x",
  "t3-thread://v1/  ", "t3-thread://v1/thread%3A1", "https://app.t3.codes/threads/env/thread-1",
  "https://app.t3.codes/threads/env%3A1/th%2Ex", "https://app.t3.codes/threads/env/th.x",
  "https://app.t3.codes/threads/env/th.", "https://app.t3.codes/threads/env", "https://app.t3.codes/threads/env/a/b",
  "https://app.t3.codes/threads/env/%zz", "http://localhost:3773/env/thread-1", "http://localhost:3773/threads/env/thread-1",
  "http://localhost:3773/settings/general", "http://localhost:3773/env/thread-1?x=1", "http://localhost:3773/env/thread-1#a",
  "http://localhost:3773/env/thread-1?", "http://localhost:3774/env/thread-1", "https://box.example.com/env/t",
  "https://BOX.example.com:443/env/t", "https://box.example.com/env/", "https://box.example.com/env",
  "https://github.com/harbour/lighthouse", "file:///tmp/a", "src/main.rs",
];
const links = hrefs.map((href) => {
  const link = threads.parseThreadLinkHref(href, origins);
  return {
    href,
    link: link && { environment: link.environmentId, thread: link.threadId, hosted: link.hosted === true },
    candidates: link && threads.threadLinkCandidates(link, "own").map((r) => [r.environmentId, r.threadId]),
  };
});

// Whose mark stands before a link to a page of this host.
const signs = ["github.com", "GitHub.com", "gist.github.com", "notgithub.com", "origin.cursor.com",
  "cursor.com", "gitlab.com", "altssh.gitlab.com", "gitlab.example.com", "git.cafe", "a.git.cafe",
  "source.tanstack.com", "tanstack.com", "codeberg.org", "docs.codeberg.org", "bitbucket.org",
  "dev.azure.com", "acme.visualstudio.com", "example.com", "github.com.evil.example"]
  .map((host) => ({ host, kind: sourceControlClients.findByPublicDomain(host)?.kind ?? null }));

const expected = join(import.meta.dirname, "expected");
mkdirSync(expected, { recursive: true });
writeFileSync(join(expected, "links.json"),
  `${JSON.stringify({ identities, origins, cases, links, signs })}\n`);
console.log(cases.length, cases.filter((c) => c.open).length, cases.filter((c) => c.issue).length, cases.filter((c) => c.card).length);
