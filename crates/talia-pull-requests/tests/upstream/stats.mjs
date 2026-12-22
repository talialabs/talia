// How the line counts of listed rows are asked for and answered
// (`PullRequestService.listStats`). Everything is invented.

import { writeExpected } from "./lib.mjs";
import { graphql, project, serve } from "./service.mjs";

const projects = [project("app", "Acme/App"), project("lib", "Acme/Lib"), project("copy", "Acme/App")];

// Counts from the number, so every row is told apart.
const github =
  ({ missing = [], failing = false } = {}) =>
  (request) => {
    const data = {};
    const errors = [];
    const variables = request.body.variables;
    for (const key of Object.keys(variables)) {
      const at = /^(_\d+_)number$/.exec(key)?.[1];
      if (at === undefined) continue;
      const number = variables[key];
      const alias = `${at}repository`;
      if (missing.includes(number)) {
        data[alias] = { pullRequest: null };
        errors.push({
          type: "NOT_FOUND",
          path: [alias, "pullRequest"],
          message: "Could not resolve to a PullRequest.",
        });
      } else {
        data[alias] = { pullRequest: { additions: number * 10, deletions: number } };
      }
    }
    if (failing) return { status: 200, body: { data: null, errors: [{ message: "Something went wrong" }] } };
    return errors.length > 0 ? { status: 200, body: { data, errors } } : graphql(data);
  };

const ref = (projectId, repository, number, host) => ({
  projectId,
  repository,
  number,
  ...(host === undefined ? {} : { host }),
});

const cases = [
  ["nothing asked", [], github()],
  ["rows of two repositories", [ref("app", "Acme/App", 7), ref("lib", "Acme/Lib", 3, "github.com")], github()],
  ["one pull request in two projects", [ref("app", "Acme/App", 7), ref("copy", "acme/app", 7)], github()],
  ["a repository that is no project's", [ref("app", "Other/Thing", 1), ref("app", "Acme/App", 2)], github()],
  ["one that is gone", [ref("app", "Acme/App", 7), ref("app", "Acme/App", 8)], github({ missing: [8] })],
  ["a host that fails", [ref("app", "Acme/App", 7)], github({ failing: true })],
  ["more than one request takes", Array.from({ length: 30 }, (_, at) => ref("app", "Acme/App", at + 1)), github()],
];

const recorded = [];
for (const [name, refs, answer] of cases) {
  const input = { refs };
  const service = serve(answer, projects);
  const answered = await service.call((pullRequests) => pullRequests.listStats(input));
  recorded.push({ name, input, exchanges: service.exchanges(), answer: answered });
  await service.dispose();
}

writeExpected("stats", JSON.parse(JSON.stringify(recorded, (key, value) => (key === "cause" ? undefined : value))));
