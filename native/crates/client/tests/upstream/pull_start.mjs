// Writes expected/pull_start.json: what the web app's own code takes for a pull request reference,
// the link it makes for one, and the words of its dialog. Needs `. scripts/upstream-env.sh`, then
// `node pull_start.mjs`. The files it runs are the same in the checkout as in the web commit.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const changed = execFileSync("git", ["-C", upstream, "diff", "--name-only", "HEAD", WEB, "--",
  "packages/client-runtime/src/pullRequestLinkInput.ts", "packages/client-runtime/src/threadPullRequestCompatibility.ts",
  "packages/source-control-*/src/shared", "packages/source-control-definitions/src"]).toString().trim();
if (changed) throw new Error(`differs from the web commit: ${changed}`);
const load = (path) => import(join(upstream, path));
const { parsePullRequestReference } = await load("packages/client-runtime/src/pullRequestLinkInput.ts");
const { planThreadPullRequestMutation } = await load("packages/client-runtime/src/threadPullRequestCompatibility.ts");
const { sourceControlClients } = await load("packages/client-runtime/src/sourceControlClients.ts");

const url = [
  "https://github.com/Acme/Lamp/pull/42", "http://github.com/acme/lamp/pull/7/files", "https://ghe.acme.test/a/b/pull/3?x=1#y",
  "https://github.com/acme/lamp/pull/0", "https://github.com/acme/lamp/pulls", "https://github.com/acme/lamp/issues/4",
  "https://github.com/acme/pull/4", "https://github.com:8443/acme/lamp/pull/4",
  "https://gitlab.com/group/sub/proj/-/merge_requests/9", "https://git.acme.test/g/p/-/merge_requests/9/diffs",
  "https://gitlab.com/groups/g/-/merge_requests/9", "https://gitlab.com/proj/-/merge_requests/9",
  "https://codeberg.org/o/r/pulls/5", "https://forge.acme.test:3000/sub/o/r/pulls/5",
  "https://bitbucket.org/o/r/pull-requests/6", "https://example.test/o/r/pull-requests/6",
  "https://dev.azure.com/org/project/_git/repo/pullrequest/11", "https://org.visualstudio.com/project/_git/repo/pullrequest/11",
  "https://git.cafe/o/r/pulls/8", "https://git.cafe/o/r/pull/8", "https://source.tanstack.com/@Acme/router/pull/12",
  "https://cursor.com/codebase/o/r/pull/13", "https://github.com/a%20b/r/pull/2",
];
const typed = [
  "", "  ", "42", " #42 ", "#0", "0", "-1", "4.2", "#", "abc", "owner/repo#4", "99999999999999999999",
  "gh pr checkout 42", "gh pr co 42", "gh co 42", "GH PR CHECKOUT  #42", "gh pr checkout", "gh pr view 42",
  "origin pr checkout 3", "glab mr checkout 5", "cafe pr checkout #42", "cafe pr checkout https://git.cafe/acme/api/pulls/7",
  "src pr checkout 6", "fj pr checkout 42", "gt pr co 1", "tea pr checkout 2", "tea pulls co 2", "tea pull checkout 2",
  "az repos pr checkout --id 42", "az repos pr checkout -i 42", "az repos pr checkout --id=42", "az repos pr checkout 42",
  "git checkout 42", "gh pr checkout https://github.com/acme/lamp/pull/42", "gh pr checkout 42 --force",
  "  https://github.com/Acme/Lamp/pull/42  ", "github.com/acme/lamp/pull/42", "ftp://github.com/a/b/pull/1",
  ...url,
];
const references = typed.map((value) => ({ typed: value, reference: parsePullRequestReference(value) }));

const links = url.map((value) => {
  const parsed = sourceControlClients.parseChangeRequestUrl(value)?.link;
  const planned = parsed === undefined ? null : planThreadPullRequestMutation({
    capabilities: { threadPullRequestLinking: true, threadMultiplePullRequests: true },
    threadId: "t", reference: { ...parsed, url: value }, linked: true,
  });
  if (planned === null) return { url: value, input: null };
  const { threadId, host, repository, number, url: address, source } = planned.input;
  return { url: value, input: { threadId, host, repository, number, url: address, source } };
});

// `PullRequestThreadDialog`: the forge of a pasted public address, else the folder's.
const words = [];
for (const kind of [null, "github", "gitlab", "forgejo", "azure-devops", "bitbucket", "unknown"]) {
  for (const value of ["", "42", "https://github.com/a/b/pull/1", "https://gitlab.com/g/p/-/merge_requests/1",
    "https://ghe.acme.test/a/b/pull/1", "https://codeberg.org/o/r/pulls/5", "https://bitbucket.org/o/r/pull-requests/6"]) {
    for (const name of kind === null ? [""] : ["", "Our Forge"]) {
      const reference = sourceControlClients.parseChangeRequestUrl(parsePullRequestReference(value) ?? "");
      const status = kind === null ? undefined : { kind, name };
      const own = reference !== null && reference.definition.publicHost === reference.link.host
        && reference.definition.kind !== status?.kind;
      const definition = own ? sourceControlClients.get(reference.definition.kind) : sourceControlClients.get(status?.kind);
      words.push({
        kind, name, typed: value,
        provider: own ? definition.label : status?.name || definition.label,
        term: definition.changeRequest.singular,
      });
    }
  }
}

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/pull_start.json", import.meta.url), `${JSON.stringify({ references, links, words }, null, 1)}\n`);
