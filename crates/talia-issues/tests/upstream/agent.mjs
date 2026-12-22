// What the agents' tools ask of `IssueService` besides the web app's calls:
// which tracker holds a key and which issue a URL names. Everything is
// invented; nothing here asks GitHub.

import { writeExpected } from "./lib.mjs";
import { project, record } from "./service.mjs";

const app = project("app", "Acme/App");
const tools = project("tools", "acme/tools");
const bare = project("bare", null);
const fork = project("fork", "someone/App", { origin: "Acme/App" });
const company = project("company", "team/service", { host: "code.acme.test" });
const github = () => ({ status: 404, body: {} });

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
];

const recorded = [];
for (const each of cases) {
  const steps = each.steps.flat().length === 0 ? [] : each.steps;
  recorded.push(await record(each.name, { projects: each.projects, github, steps }));
}
writeExpected("agent", recorded);
