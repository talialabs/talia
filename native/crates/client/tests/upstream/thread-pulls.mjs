// Writes expected/thread-pulls.json: how the web app's own code stacks and orders made-up linked
// pull requests, what it reads in what is typed to link one, and what it then sends. Needs
// `. scripts/upstream-env.sh`, then `node thread-pulls.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const runtime = "packages/client-runtime/src";
// The modules are run where they lie, so the checkout has to have the web app's text of them.
execFileSync("git", ["-C", upstream, "diff", "--quiet", "HEAD", WEB, "--",
  `${runtime}/threadPullRequests.ts`, `${runtime}/pullRequestLinkInput.ts`,
  `${runtime}/threadPullRequestCompatibility.ts`, `${runtime}/sourceControlClients.ts`,
  "packages/shared/src/threadPullRequests.ts", "packages/shared/src/git.ts",
  "packages/source-control-definitions", "packages/source-control-*/src/shared"]);
const load = (path) => import(pathToFileURL(join(upstream, path)));
const list = await load(`${runtime}/threadPullRequests.ts`);
const typed = await load(`${runtime}/pullRequestLinkInput.ts`);
const commands = await load(`${runtime}/threadPullRequestCompatibility.ts`);
const { sourceControlClients } = await load(`${runtime}/sourceControlClients.ts`);

let seed = 7;
const random = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
const one = (values) => values[Math.floor(random() * values.length)];
const day = () => `2026-12-${String(1 + Math.floor(random() * 6)).padStart(2, "0")}T10:00:00.000Z`;

const links = () => {
  const branches = ["main", "horn", "lamp", "tides", "buoys"];
  return Array.from({ length: 1 + Math.floor(random() * 7) }, (_, at) => {
    const host = one(["github.com", "github.com", "github.com", "gitlab.com"]);
    const repository = one(["harbour/lighthouse", "harbour/lighthouse", "Harbour/Map"]);
    const number = at + 1 + Math.floor(random() * 3) * 10;
    const state = one(["open", "open", "open", "merged", "closed"]);
    const stacked = random() < 0.2;
    const unread = random() < 0.1;
    return {
      host, repository, number,
      url: `https://${host}/${repository}/pull/${number}`,
      source: one(["manual", "created", "agent", "stack", "stack-dismissed", "created"]),
      linkedAt: day(),
      snapshot: unread ? null : {
        state, title: `Change ${number}`, headBranch: one(branches), baseBranch: one(branches),
        isDraft: random() < 0.2, updatedAt: random() < 0.15 ? null : day(), syncedAt: day(),
        ...(state === "open" ? {} : { [state === "merged" ? "mergedAt" : "closedAt"]: day() }),
        checksState: one(["passing", "failing", "pending", null]),
        reviewDecision: one(["approved", "changes-requested", "review-required", null]),
        mergeability: one(["mergeable", "conflicting", "unknown"]),
      },
      stack: stacked ? {
        kind: "native", id: one(["s1", "s2"]), number: 1, url: "https://github.com/s", base: "main",
        layers: Array.from({ length: 1 + Math.floor(random() * 4) }, () => ({
          number: 1 + Math.floor(random() * 27), headBranch: "x", state: "open",
        })),
      } : null,
    };
  });
};

const key = (link) => `${link.host}/${link.repository}#${link.number}`;
const lines = (found) => found.map((line) => [key(line.link), line.depth,
  line.stack === null ? null : [line.stack.kind === "native", line.stack.size]]);

const stacked = Array.from({ length: 150 }, () => {
  const given = links();
  const chains = list.resolveThreadPullRequestChains(given);
  const ordered = list.pullRequestListLines(chains);
  return {
    links: given,
    chains: chains.map((chain) => [chain.kind === "native", chain.layers.map(key), chain.depths]),
    lines: Object.fromEntries(["updated", ...list.LINKED_PULL_REQUEST_SORTS].map((sort) =>
      [sort, lines(list.sortPullRequestListLines(ordered, sort))])),
  };
});

const identity = (provider, canonicalKey, remoteUrl, more = {}) => ({
  canonicalKey, provider, locator: { source: "git-remote", remoteName: "origin", remoteUrl },
  displayName: canonicalKey.split("/").slice(1).join("/"), ...more,
});
const identities = [
  null,
  identity("github", "github.com/harbour/lighthouse", "git@github.com:harbour/lighthouse.git"),
  identity("github", "git.harbour.test/harbour/lighthouse", "http://git.harbour.test:8080/harbour/lighthouse.git"),
  identity("github", "github.com/a/b/c", "git@github.com:a/b/c.git"),
  identity("gitlab", "gitlab.com/harbour/charts/map", "git@gitlab.com:harbour/charts/map.git"),
  identity("gitlab", "altssh.gitlab.com/harbour/map", "ssh://git@altssh.gitlab.com:443/harbour/map.git"),
  identity("bitbucket", "bitbucket.org/harbour/map", "git@bitbucket.org:harbour/map.git"),
  identity("azure-devops", "dev.azure.com/harbour/charts/_git/map", "https://dev.azure.com/harbour/charts/_git/map"),
  identity("azure-devops", "ssh.dev.azure.com/v3/harbour/charts/map", "git@ssh.dev.azure.com:v3/harbour/charts/map"),
  identity("forgejo", "forgejo.harbour.test/harbour/map", "http://forgejo.harbour.test:3000/harbour/map.git"),
  identity("forgejo", "codeberg.org/harbour/map", "git@codeberg.org:harbour/map.git"),
  identity("forgejo", "harbour.test/harbour/map", "git@harbour.test:harbour/map.git",
    { webUrl: "https://harbour.test:8443/forge/harbour/map/" }),
  identity("gitcafe", "git.cafe/harbour/map", "git@git.cafe:harbour/map.git"),
  identity("cursor-origin", "origin.cursor.com/harbour/map", "https://origin.cursor.com/harbour/map"),
  identity("tanstack-source", "source.tanstack.com/harbour/map", "https://source.tanstack.com/harbour/map.git"),
  identity("unknown", "git.harbour.test/harbour/map", "git@git.harbour.test:harbour/map.git"),
  { canonicalKey: "github.com/harbour/map", locator: { source: "git-remote", remoteName: "origin", remoteUrl: "x" } },
  identity("github", "github.com/harbour/lighthouse", "git@github.com:harbour/lighthouse.git",
    { displayName: undefined, owner: "Harbour", name: "Lighthouse" }),
];

const addresses = [
  "https://github.com/Harbour/Lighthouse/pull/12", "http://github.com/a/b/pull/3/files?x=1#y",
  "https://github.com/a/b/pull/0", "https://github.com/a/b/pull/12x", "https://github.com/a/b/issues/4",
  "https://ghe.harbour.test/a/b/pull/4", "https://GITLAB.com/g/sub/p/-/merge_requests/7",
  "https://gitlab.com/groups/g/p/-/merge_requests/7", "https://git.harbour.test/g/p/-/merge_requests/7/diffs",
  "https://bitbucket.org/a/b/pull-requests/8", "https://harbour.test/a/b/pull-requests/8",
  "https://codeberg.org/a/b/pulls/9", "https://harbour.test:3000/forge/a/b/pulls/9",
  "https://git.cafe/a/b/pull/10", "https://git.cafe/a/b/pulls/10", "https://staging.git.cafe/A/b/pulls/10",
  "https://cursor.com/codebase/A/B/pull/11", "https://www.cursor.com/codebase/a/b/pull/11/x",
  "https://dev.azure.com/org/project/_git/repo/pullrequest/13",
  "https://org.visualstudio.com/DefaultCollection/project/_git/repo/pullrequest/13",
  "https://dev.azure.com/org/_git/repo/pullrequest/14",
  "https://azure.harbour.test:8080/tfs/Coll/My%20Project/_git/repo/pullrequest/15",
  "https://source.tanstack.com/@A/b/pull/16", "https://source.tanstack.com/%40a/b.private/pull/16",
  "https://github.com/a%2Fb/c/pull/17", "https://github.com/%C3%84/b/pull/18", "ftp://github.com/a/b/pull/1",
  "github.com/a/b/pull/1", "https://github.com/a/b/pull/99999999999999999999",
];
const inputs = [
  "", "  ", "42", "#42", " #0042 ", "0", "#0", "-4", "4.5", "#x", "9007199254740993", "42 43",
  ...addresses,
  "gh pr checkout 42", "gh pr co #42", "gh co 42", "GH  PR  CHECKOUT  42", "gh pr checkout",
  "gh pr checkout https://github.com/a/b/pull/5", "glab mr checkout 6", "tea pulls co 7", "fj pr checkout 8",
  "gt pr co 9", "origin pr checkout 10", "cafe pr checkout 11", "src pr checkout 12",
  "az repos pr checkout --id 13", "az repos pr checkout -i 14", "az repos pr checkout --id=15",
  "az repos pr checkout 16", "az repos pr checkout --open 17", "az repos pr checkout --id",
  "gh pr checkout 42 --force", "see https://github.com/a/b/pull/5",
];

// A message of the web app: its words, else its pieces with the values they name.
const english = (message) => typeof message === "string" ? message : message.tree
  .map((piece) => (Array.isArray(piece) ? message.values[piece[0]] : piece)).join("");

const resolved = [];
for (const reference of inputs) {
  // A number is the only thing the project decides.
  const bare = /^\s*#?\d+\s*$/.test(reference);
  for (const [at, repositoryIdentity] of identities.entries()) {
    if (!bare && at > 1) break;
    const project = typed.pullRequestLinkProject(repositoryIdentity);
    const found = typed.resolveLinkPullRequestInput({ reference, project, hasProject: () => true }, english);
    let command = null;
    if (found !== null && "link" in found) {
      const parsed = sourceControlClients.parseChangeRequestUrl(found.link.url)?.link;
      if (parsed !== undefined) {
        const mutation = commands.planThreadPullRequestMutation({
          capabilities: {}, threadId: "t1", reference: { ...parsed, url: found.link.url }, linked: true,
        });
        const { host, repository, number, url, source } = mutation.input;
        command = { host, repository, number, url, source };
      }
    }
    resolved.push({ reference, identity: repositoryIdentity, found, command });
  }
}

const expected = join(import.meta.dirname, "expected");
mkdirSync(expected, { recursive: true });
const rows = (values) => values.map((value) => JSON.stringify(value)).join(",\n");
writeFileSync(join(expected, "thread-pulls.json"),
  `{"stacked":[\n${rows(stacked)}\n],\n"resolved":[\n${rows(resolved)}\n]}\n`);
console.log(stacked.length, "lists,", resolved.length, "typed,",
  resolved.filter((one) => one.command !== null).length, "of them linked");
