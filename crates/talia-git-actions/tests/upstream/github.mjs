// A GitHub of our own for the cases that have one, and the `gh` that leads a
// server to it. The state is $ROOT/github.json, so that a step can change it:
//   {"default": branch,
//    "pulls": [{number, repo, title, head, base, state, fork, sha}],
//    "refuse": {"<request>": {status, body, headers}}}
// where <request> is "METHOD /path" or "graphql <operationName>", and a `fork`
// of null is one that was deleted. Every request
// is noted in $ROOT/github-log. The Rust side of the same is tests/it/github.rs.
import { appendFileSync, chmodSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import http from "node:http";
import { join } from "node:path";

const UPDATED = "2026-01-01T00:00:00Z";

const sorted = (value) =>
  Array.isArray(value)
    ? value.map(sorted)
    : value !== null && typeof value === "object"
      ? Object.fromEntries(Object.keys(value).sort().map((key) => [key, sorted(value[key])]))
      : value;

const url = (pull) => `https://github.com/${pull.repo}/pull/${pull.number}`;

const isMerged = (pull) => pull.state === "MERGED";
const sha = (pull) => pull.sha ?? "0".repeat(40);

/** A pull request of the state as GraphQL has it. */
export const node = (pull) => ({
  number: pull.number,
  title: pull.title,
  url: url(pull),
  baseRefName: pull.base,
  headRefName: pull.head,
  headRefOid: sha(pull),
  state: pull.state ?? "OPEN",
  isDraft: false,
  mergedAt: isMerged(pull) ? UPDATED : null,
  closedAt: (pull.state ?? "OPEN") === "OPEN" ? null : UPDATED,
  updatedAt: UPDATED,
  isCrossRepository: pull.fork !== undefined,
  headRepository: pull.fork === null ? null : { name: headRepo(pull).split("/")[1], nameWithOwner: headRepo(pull) },
  headRepositoryOwner: pull.fork === null ? null : { __typename: "Organization", login: headRepo(pull).split("/")[0] },
});

/** The repository a pull request's head is in: the fork it came from, if any. */
const headRepo = (pull) => pull.fork ?? pull.repo;

const repository = (repo) => ({
  full_name: repo,
  owner: { login: repo.split("/")[0], type: "Organization" },
  name: repo.split("/")[1],
});

const rest = (pull) => ({
  number: pull.number,
  title: pull.title,
  html_url: url(pull),
  state: (pull.state ?? "OPEN") === "OPEN" ? "open" : "closed",
  draft: false,
  merged_at: isMerged(pull) ? UPDATED : null,
  closed_at: (pull.state ?? "OPEN") === "OPEN" ? null : UPDATED,
  updated_at: UPDATED,
  base: { ref: pull.base, repo: repository(pull.repo) },
  head: { ref: pull.head, sha: sha(pull), repo: pull.fork === null ? null : repository(headRepo(pull)) },
});

function answer(root, method, path, body) {
  const file = join(root, "github.json");
  const state = existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) : {};
  const pulls = state.pulls ?? [];
  const graphql = path === "/graphql";
  const asked = graphql ? `graphql ${body.operationName}` : `${method} ${path.split("?")[0]}`;
  const noted = graphql ? sorted(body.variables) : body === null ? null : sorted(body);
  // A lookup of merged ones too, or of a linked pull request, is the server's
  // own, made when it pleases.
  const status =
    (graphql && (body.variables._0_states?.includes("MERGED") || body.operationName.startsWith("PullRequestSummary"))) ||
    path.includes("state=all");
  if (!status) {
    appendFileSync(join(root, "github-log"), `${graphql ? asked : `${method} ${path}`}${noted === null ? "" : ` ${JSON.stringify(noted)}`}\n`);
  }
  const refused = state.refuse?.[asked];
  if (refused) return [refused.status, refused.body, refused.headers ?? {}];
  if (asked === "graphql PullRequestsByHead") {
    const data = { rateLimit: { cost: 1 } };
    for (const key of Object.keys(body.variables)) {
      const alias = /^(_\d+)_head$/.exec(key)?.[1];
      if (alias === undefined) continue;
      const value = (name) => body.variables[`${alias}_${name}`];
      const repo = `${value("owner")}/${value("name")}`;
      const found = pulls.filter(
        (pull) => pull.repo === repo && pull.head === value("head") && value("states").includes(pull.state ?? "OPEN"),
      );
      data[`${alias}_repository`] = { pullRequests: { nodes: found.map(node) } };
    }
    return [200, { data }, {}];
  }
  if (asked === "graphql PullRequestByNumber") {
    const { owner, name, number } = body.variables;
    const found = pulls.find((pull) => pull.repo === `${owner}/${name}` && pull.number === number);
    if (found) return [200, { data: { repository: { pullRequest: node(found) } } }, {}];
    const message = `Could not resolve to a PullRequest with the number of ${number}.`;
    const errors = [{ type: "NOT_FOUND", path: ["repository", "pullRequest"], message }];
    return [200, { data: { repository: { pullRequest: null } }, errors }, {}];
  }
  const [, owner, name, tail] = /^\/repos\/([^/]+)\/([^/?]+)(\/pulls)?(?:\?.*)?$/.exec(path) ?? [];
  if (owner === undefined) return [404, { message: "Not Found" }, {}];
  const repo = `${owner}/${name}`;
  if (tail === undefined) {
    return [200, { id: 1, ...repository(repo), html_url: `https://github.com/${repo}`, ssh_url: `git@github.com:${repo}.git`, default_branch: state.default ?? "main" }, {}];
  }
  if (method === "GET") {
    const head = new URLSearchParams(path.split("?")[1]).get("head")?.split(":")[1];
    return [200, pulls.filter((pull) => pull.repo === repo && pull.head === head).map(rest), {}];
  }
  const [branch, of] = body.head.split(":").reverse();
  const made = {
    number: 10 + pulls.length,
    repo,
    title: body.title,
    head: branch,
    base: body.base,
    ...(of === undefined ? {} : { fork: `${of}/${name}` }),
  };
  writeFileSync(file, JSON.stringify({ ...state, pulls: [...pulls, made] }));
  return [201, rest(made), {}];
}

/**
 * An `ssh` that goes nowhere. The server's background fetch does not take a
 * repository's own `core.sshCommand`, and would reach the real host otherwise.
 */
export function writeNoSsh(bin) {
  const ssh = join(bin, "ssh");
  writeFileSync(ssh, `#!/bin/sh\necho "no ssh in this sandbox" >&2\nexit 255\n`);
  chmodSync(ssh, 0o755);
}

/** `gh` in the sandbox, signed in unless $ROOT/signed-out exists. */
export function writeGh(bin, root, socket) {
  const gh = join(bin, "gh");
  writeFileSync(
    gh,
    `#!/bin/sh
case "$1 $2" in
  "auth token")
    [ -f '${root}/signed-out' ] && { echo "no oauth token found for github.com" >&2; exit 1; }
    echo test-token ;;
  "config get")
    case "$3" in
      http_unix_socket) echo '${socket}' ;;
      user) echo octo ;;
      *) exit 1 ;;
    esac ;;
  *) exit 1 ;;
esac
`,
  );
  chmodSync(gh, 0o755);
}

/** Serves on the socket; returns what closes it. */
export async function serveGitHub(socket, root) {
  const server = http.createServer((request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      const text = Buffer.concat(chunks).toString();
      const [status, body, headers] = answer(root, request.method, request.url, text === "" ? null : JSON.parse(text));
      response.writeHead(status, { "content-type": "application/json", ...headers });
      response.end(typeof body === "string" ? body : JSON.stringify(body));
    });
  });
  await new Promise((done) => server.listen(socket, done));
  return () => {
    server.closeAllConnections();
    server.close();
  };
}
