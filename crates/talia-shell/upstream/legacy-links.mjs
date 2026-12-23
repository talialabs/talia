// The list of links upstream reads out of a thread that still has its one
// `linkedPullRequest`, into tests/fixtures/legacy-links.json.
//
//   . scripts/upstream-env.sh
//   node crates/talia-shell/upstream/legacy-links.mjs
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { load } from "./lib.mjs";

const Links = await load("src/sourceControl/threadPullRequests.ts");

// The stored repository and address. Made up; each forge spells a repository its
// own way, and one of them has its pages on another hostname.
const linked = [
  ["Acme/Widgets", "https://github.com/Acme/Widgets/pull/7"],
  ["Acme/Widgets", "https://GitHub.example.com/Acme/Widgets/pull/7"],
  ["group/Sub/Project", "https://gitlab.com/group/Sub/Project/-/merge_requests/7"],
  ["Acme/Widgets", "https://bitbucket.org/Acme/Widgets/pull-requests/7"],
  ["Org/Project/_git/Repo", "https://dev.azure.com/Org/Project/_git/Repo/pullrequest/7"],
  ["Project/_git/Repo", "https://Org.visualstudio.com/Project/_git/Repo/pullrequest/7"],
  ["Acme/Widgets", "https://origin.cursor.com/Acme/Widgets/pull/7"],
  ["Acme/Widgets", "https://forge.example.com:3000/Acme/Widgets/pulls/7"],
  // Not this pull request's address, and not a forge's shape.
  ["Acme/Widgets", "https://github.com/Acme/Widgets/pull/8"],
  ["Acme/Widgets", "https://Tracker.Example.com/tickets/7"],
].map(([repository, url]) => ({ projectId: "project:one", repository, number: 7, url }));

const recorded = linked.map((linkedPullRequest) => ({
  linkedPullRequest,
  pullRequests: Links.threadPullRequestsOf({ linkedPullRequest }),
}));
const fixtures = NodePath.join(import.meta.dirname, "../tests/fixtures/legacy-links.json");
NodeFS.writeFileSync(fixtures, `${JSON.stringify(recorded, null, 1)}\n`);
for (const { pullRequests } of recorded)
  console.log(pullRequests.map((link) => `${link.host} ${link.repository}`).join(", "));
