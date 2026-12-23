// Whose account upstream says it reads with (`routing`, `routingIdentity`),
// and what it lets another server's client have done as that account
// (`withRoutingCredential`). Everything is invented.

import { Effect } from "./harness.mjs";
import { writeExpected } from "./lib.mjs";
import { graphql, project, serve } from "./service.mjs";

// One more project, on a host of a company.
const elsewhere = project("ent", "Acme/Ent");
elsewhere.repositoryIdentity.canonicalKey = "acme.ghe.com/acme/ent";
elsewhere.repositoryIdentity.locator.remoteUrl = "https://acme.ghe.com/Acme/Ent.git";
// And one of another forge.
const lab = project("lab", "Acme/Lab");
lab.repositoryIdentity.canonicalKey = "gitlab.com/acme/lab";
lab.repositoryIdentity.locator.remoteUrl = "https://gitlab.com/Acme/Lab.git";
lab.repositoryIdentity.provider = "gitlab";
const projects = [project("app", "Acme/App"), project("tool", "Acme/Tool"), elsewhere, lab];
// One whose folder names no repository.
const bare = { ...project("bare", "Acme/Bare"), repositoryIdentity: null };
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
  ["a project nobody has, the repository on the host", "routing", asked({ projectId: "gone" }), answering(user)],
  ["a project nobody has, another repository on the host", "routing", asked({ projectId: "gone", repository: "Other/Repo" }), answering(user)],
  ["a project nobody has, a host with no checkout", "routing", asked({ projectId: "gone", host: "other.ghe.com", repository: "Other/Repo" }), answering(user)],
  ["a project on another host than the request", "routing", asked({ host: "acme.ghe.com", repository: "Other/Repo" }), answering(user)],
  ["a project on a host with no checkout", "routing", asked({ host: "other.ghe.com", repository: "Other/Repo" }), answering(user)],
  ["a project of another forge", "routing", asked({ projectId: "lab", repository: "Other/Repo" }), answering(user)],
  ["the account on a host", "routingIdentity", { host: "GitHub.com" }, answering(user)],
  ["the account for a repository", "routingIdentity", { host: "github.com", repository: "Other/Repo" }, answering(user)],
  ["a host no project is on", "routingIdentity", { host: "example.com" }, answering(user)],
  ["no account named", "verify", ref, answering(user)],
  ["the same account", "verify", asked({ expectedAccountId: "42" }), answering(user)],
  ["another account", "verify", asked({ expectedAccountId: "7" }), answering(user)],
  ["no host named", "verify", { ...ref, expectedAccountId: "42" }, answering(user)],
  ["another host", "verify", asked({ expectedAccountId: "42", host: "example.com" }), answering(user)],
];

// With no checkout on github.com at all, it is still read for a project here.
const without = [
  ["github.com with no checkout", "routing", asked({ projectId: "ent", repository: "Other/Repo" }), answering(user)],
  ["github.com with no checkout, a project nobody has", "routing", asked({ projectId: "gone", repository: "Other/Repo" }), answering(user)],
  ["a project with no remote, github.com", "routing", asked({ projectId: "bare", repository: "Other/Repo" }), answering(user)],
  ["a project with no remote, a host with no checkout", "routing", asked({ projectId: "bare", host: "other.ghe.com", repository: "Other/Repo" }), answering(user)],
  ["a project with no remote, no host named", "routing", { ...ref, projectId: "bare", repository: "Other/Repo" }, answering(user)],
];

for (const [file, among, asks] of [
  ["routing", projects, cases],
  ["routing_elsewhere", [elsewhere, bare], without],
]) {
  const recorded = [];
  for (const [name, method, input, answer] of asks) {
    const service = serve(answer, among);
    const answered = await service.call((pullRequests) =>
      method === "verify" ? pullRequests.withRoutingCredential(input, Effect.succeed(null)) : pullRequests[method](input),
    );
    recorded.push({ name, method, input, exchanges: service.exchanges(), answer: answered });
    await service.dispose();
  }
  writeExpected(file, JSON.parse(JSON.stringify(recorded, (key, value) => (key === "cause" ? undefined : value))));
}
