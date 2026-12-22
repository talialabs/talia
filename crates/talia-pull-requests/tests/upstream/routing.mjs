// Whose account upstream says it reads with (`routing`, `routingIdentity`),
// and what it lets another server's client have done as that account
// (`withRoutingCredential`). Everything is invented.

import { Effect } from "./harness.mjs";
import { writeExpected } from "./lib.mjs";
import { graphql, project, serve } from "./service.mjs";

const projects = [project("app", "Acme/App"), project("tool", "Acme/Tool")];
const user = { status: 200, body: { id: 42, login: "octo" } };

const answering = (reply) => (request) => (request.path === "/user" ? reply : { status: 404, body: { message: "Not Found" } });
const refused = (request) =>
  request.path === "/user"
    ? { status: 403, body: { message: "Resource not accessible by integration" } }
    : graphql({ viewer: { databaseId: 43, login: "app-bot" } });

const ref = { projectId: "app", repository: "Acme/App", number: 7 };
const asked = (more) => ({ ...ref, host: "github.com", ...more });

const cases = [
  ["the account of a pull request", "routing", ref, answering(user)],
  ["another repository of the host", "routing", { ...ref, host: "github.com", repository: "Other/Repo" }, answering(user)],
  ["a token that may not read the user", "routing", ref, refused],
  ["an account without a number", "routing", ref, answering({ status: 200, body: { login: "octo" } })],
  ["a project nobody has", "routing", { ...ref, projectId: "gone" }, answering(user)],
  ["the account on a host", "routingIdentity", { host: "GitHub.com" }, answering(user)],
  ["the account for a repository", "routingIdentity", { host: "github.com", repository: "Other/Repo" }, answering(user)],
  ["a host no project is on", "routingIdentity", { host: "example.com" }, answering(user)],
  ["no account named", "verify", ref, answering(user)],
  ["the same account", "verify", asked({ expectedAccountId: "42" }), answering(user)],
  ["another account", "verify", asked({ expectedAccountId: "7" }), answering(user)],
  ["no host named", "verify", { ...ref, expectedAccountId: "42" }, answering(user)],
  ["another host", "verify", asked({ expectedAccountId: "42", host: "example.com" }), answering(user)],
];

const recorded = [];
for (const [name, method, input, answer] of cases) {
  const service = serve(answer, projects);
  const answered = await service.call((pullRequests) =>
    method === "verify" ? pullRequests.withRoutingCredential(input, Effect.succeed(null)) : pullRequests[method](input),
  );
  recorded.push({ name, method, input, exchanges: service.exchanges(), answer: answered });
  await service.dispose();
}
writeExpected("routing", JSON.parse(JSON.stringify(recorded, (key, value) => (key === "cause" ? undefined : value))));
