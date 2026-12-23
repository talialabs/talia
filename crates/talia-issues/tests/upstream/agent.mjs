// What the agents' tools ask of `IssueService` besides the web app's calls:
// which tracker holds a key and which issue a URL names. Everything is
// invented; nothing here asks GitHub.

import { writeExpected } from "./lib.mjs";
import { graphql, named, project, record } from "./service.mjs";

const app = project("app", "Acme/App");
const tools = project("tools", "acme/tools");
const bare = project("bare", null);
const fork = project("fork", "someone/App", { origin: "Acme/App" });
const company = project("company", "team/service", { host: "code.acme.test" });
const github = () => ({ status: 404, body: {} });
/** The one read that names an issue for a link. */
const titled = (request) => {
  if (named(request) !== "IssueLinkMetadata") return { status: 404, body: {} };
  const { number } = request.body.variables;
  const issue = number === 9 ? null : { number, title: "A made-up issue", url: `https://github.com/acme/app/issues/${number}` };
  return graphql({ repository: { issue } });
};
const links = (...asked) =>
  asked.map(([projectId, key, scope = "acme/app"]) => ["linkMetadata", [{ projectId, tracker: "github", host: "github.com", scope, key }]]);

const scopes = (...asked) => asked.map(([id, select]) => ["projectScope", [id, select ?? {}]]);
const urls = (...asked) => asked.map(([url, preferred]) => ["resolveUrl", [url, preferred ?? null]]);

const cases = [
  {
    name: "a key's scope",
    projects: [app, tools, bare],
    steps: scopes(
      ["app"],
      ["app", { key: "7" }],
      ["app", { key: "ENG-7" }],
      ["app", { scope: " ACME/app " }],
      ["app", { scope: "acme/other" }],
      ["bare"],
      ["nowhere"],
    ),
  },
  {
    name: "a fork has its own scope and its parent's",
    projects: [fork],
    steps: scopes(["fork"], ["fork", { scope: "acme/app" }], ["fork", { scope: "x/y" }]),
  },
  {
    name: "a URL's project",
    projects: [app, tools],
    steps: urls(
      ["https://github.com/Acme/App/issues/7"],
      ["https://github.com/acme/tools/issues/3", "app"],
      ["https://github.com/other/lib/issues/9"],
      ["https://github.com/other/lib/issues/9", "tools"],
      ["https://github.com/acme/app/pull/7"],
      ["https://gitlab.com/acme/app/-/issues/1"],
      ["https://code.acme.test/team/service/issues/2"],
      ["not a url"],
    ),
  },
  {
    name: "a host its name does not give away",
    projects: [app, company],
    steps: urls(
      ["https://code.acme.test/team/service/issues/2"],
      ["https://code.acme.test/team/other/issues/5", "app"],
      ["https://elsewhere.test/team/service/issues/2"],
    ),
  },
  {
    name: "a forge no project is on",
    projects: [app],
    steps: urls(
      ["https://git.cafe/Acme/App/issues/7"],
      ["https://source.tanstack.com/@acme/app/issues/7"],
      ["https://source.tanstack.com/acme/app/issues/7", "app"],
      ["https://git.cafe/acme/app/pull/7"],
    ),
  },
  {
    name: "what a link keeps",
    projects: [app, bare],
    github: titled,
    steps: links(["app", "7"], ["app", "9"], ["app", "x"], ["bare", "7"]),
  },
];

const recorded = [];
for (const each of cases) {
  const steps = each.steps.flat().length === 0 ? [] : each.steps;
  recorded.push(await record(each.name, { projects: each.projects, github: each.github ?? github, steps }));
}
writeExpected("agent", recorded);
