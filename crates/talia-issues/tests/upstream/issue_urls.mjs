// What upstream reads in an issue URL: the definitions of GitHub, GitLab,
// Forgejo, GitCafe and TanStack Source, and Linear's and Jira's parsers. Writes expected/issue_urls.json.
import { mkdirSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const root = process.env.TALIA_UPSTREAM;
const load = (path) => import(pathToFileURL(`${root}/packages/${path}`).href);
const github = await load("source-control-github/src/shared/definition.ts");
const gitlab = await load("source-control-gitlab/src/shared/definition.ts");
const forgejo = await load("source-control-forgejo/src/shared/definition.ts");
const gitcafe = await load("source-control-gitcafe/src/shared/definition.ts");
const tanstack = await load("source-control-tanstack-source/src/shared/definition.ts");
const linear = await load("issue-tracker-linear/src/shared/issueUrl.ts");
const jira = await load("issue-tracker-jira/src/server/JiraIssueTracker.ts");

const paths = [
  "acme/app/issues/7", "Acme/App/issues/007", "acme/app/issues/7/", "acme/app/issues/7#top",
  "acme/app/issues/0", "acme/app/issues/x", "acme/app/pull/7", "acme/issues/7",
  "a/b/c/-/issues/3", "a/b/-/issues/incident/4", "a/b/-/work_items/5", "groups/a/-/issues/6",
  "ws/issue/ENG-7", "ws/issue/ENG-7/some-title", "ws/issue/eng-7", "ws/issue/ENG-07",
  "browse/ENG-7", "browse/ENG", "issue/ENG-7",
  "@Acme/App/issues/7", "%40acme/app/issues/7", "acme/my%20app/issues/7", "acme/a%2Fb/issues/7",
  "acme/a%FF/issues/7", "acme/Gr%C3%BCn/issues/7",
];
const origins = [
  "https://github.com", "http://GitHub.com", "https://git.acme.ghe.com", "https://github.acme.test",
  "https://code.acme.test", "https://code.acme.test:8443", "https://gitlab.com",
  "https://codeberg.org", "http://forgejo.acme.test:3000", "https://gitea.acme.test",
  "https://git.cafe", "https://staging.git.cafe", "https://source.tanstack.com",
  "https://linear.app", "https://acme.atlassian.net", "http://acme.atlassian.net", "ssh://github.com",
];
const rest = (link) => (link === null || link === undefined ? null : link);
const cases = [];
for (const origin of origins) {
  for (const path of paths) {
    const url = `${origin}/${path}`;
    const parsed = new URL(url);
    // In the order upstream's registry asks them.
    const known = rest(gitcafe.definition.parseIssueUrl(parsed, false)) ??
      rest(tanstack.definition.parseIssueUrl(parsed, false)) ??
      rest(gitlab.definition.parseIssueUrl(parsed, false)) ??
      rest(github.definition.parseIssueUrl(parsed, false)) ??
      rest(forgejo.definition.parseIssueUrl(parsed, false));
    cases.push({
      url,
      known,
      vouched: rest(github.definition.parseIssueUrl(parsed, true)),
      forgejo: rest(forgejo.definition.parseIssueUrl(parsed, true)),
      standalone: rest(linear.parseLinearIssueUrl(parsed)) ?? rest(jira.parseJiraIssueUrl(parsed)),
    });
  }
}
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/issue_urls.json", import.meta.url), `${JSON.stringify(cases)}\n`);
console.log(`issue_urls: ${cases.length} cases`);
