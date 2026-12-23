// The pull request the link tools take a number to mean: upstream's `resolveTarget`
// over projects with remotes of every forge whose address is written from the parts.
//
// Usage: node pull_request_urls.mjs <upstream-checkout> <fixtures-dir>
//
// Writes <fixtures-dir>/pull_request_urls.json. It only reads the checkout.
import { writeFileSync } from "node:fs";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

const [upstream, fixtures] = process.argv.slice(2);
const load = (file) => import(pathToFileURL(path.resolve(upstream, file)).href);
const server = "apps/server/src";
const { resolveTarget } = await load(`${server}/pullRequest/pullRequestTarget.ts`);
const { sourceControlDefinitions: forges } = await load(
  `${server}/sourceControl/sourceControlDefinitions.ts`,
);
const { canonicalRepositoryPath } = await load("packages/shared/src/git.ts");
const { repositoryPathFromRemoteUrl } = await load(
  "packages/source-control-core/src/server/SourceControlProvider.ts",
);
const Effect = await load("apps/server/node_modules/effect/dist/Effect.js");

// `buildRepositoryIdentity` of `RepositoryIdentityResolver.ts`, which is not exported.
function identity(remoteUrl) {
  const canonicalKey = forges.repositoryKeyFromRemote(remoteUrl);
  const provider = forges.recognizeRemote(remoteUrl);
  const below = canonicalKey.split("/").slice(1).join("/");
  const shown = repositoryPathFromRemoteUrl(remoteUrl);
  const repositoryPath =
    shown === null
      ? below
      : ([shown, `${shown}.git`].find(
          (p) => canonicalRepositoryPath(p) === canonicalRepositoryPath(below),
        ) ?? below);
  const segments = repositoryPath.split("/").filter((segment) => segment.length > 0);
  const [owner] = segments;
  const name = segments.at(-1);
  return {
    canonicalKey,
    locator: { source: "git-remote", remoteName: "origin", remoteUrl },
    rootPath: "/work/project",
    ...(repositoryPath ? { displayName: repositoryPath } : {}),
    ...(provider ? { provider: provider.kind } : {}),
    ...(owner ? { owner } : {}),
    ...(name ? { name } : {}),
  };
}

// Each remote with the names its repository is asked by, and other hosts to ask on.
const remotes = [
  ["https://dev.azure.com/Acme/Web%20Shop/_git/Front%20End", ["Front End", "front end", "Front%20End", "Acme/Web Shop/_git/Front End"], ["acme.visualstudio.com", "dev.azure.com"]],
  ["https://acme@dev.azure.com/Acme/Shop/_git/api", ["API", "other"], ["ssh.dev.azure.com"]],
  ["git@ssh.dev.azure.com:v3/Acme/Shop/api", ["api"], ["dev.azure.com", "acme.visualstudio.com"]],
  ["https://acme.visualstudio.com/Shop/_git/api", ["api"], ["dev.azure.com", "other.visualstudio.com"]],
  ["https://acme.visualstudio.com/DefaultCollection/Shop/_git/api", ["api"], []],
  ["acme@vs-ssh.visualstudio.com:v3/Acme/Shop/api", ["api"], ["acme.visualstudio.com"]],
  ["https://dev.azure.com/acme/_git/Web", ["web"], []],
  ["https://dev.azure.com/acme/shop/_git/api.git", ["api.git", "api"], []],
  ["http://dev.azure.com:8080/acme/shop/_git/api", ["api"], []],
  ["https://source.tanstack.com/@Acme/Web", ["acme/web", "@Acme/Web", "%40acme/web", "web"], ["source.tanstack.com", "other.example"]],
  ["https://source.tanstack.com/@acme/web.git", ["acme/web.private", "@acme/web.PRIVATE"], []],
  ["https://source.tanstack.com/acme/web.private", ["acme/web"], []],
  ["https://git.cafe/Acme/Web.git", ["Acme/Web", "web", "a b/c", "a/b/c"], ["staging.git.cafe"]],
  ["git@git.cafe:acme/web", ["acme/web"], ["git.cafe", "other.example"]],
  ["ssh://git@staging.git.cafe/acme/web.git", ["acme/web"], ["git.cafe"]],
  ["https://git.cafe/caf%C3%A9/web", ["café/web"], []],
  ["https://git.cafe/a%20b/web", ["a b/web"], []],
  ["https://github.com/Acme/Web", ["acme/web", "web"], ["source.tanstack.com", "git.cafe", "staging.git.cafe", "dev.azure.com", "nobody.example"]],
  ["https://nobody.example/acme/web.git", ["acme/web"], ["source.tanstack.com", "git.cafe", "staging.git.cafe", "other.example"]],
];

const cases = [];
for (const [remoteUrl, names, hosts] of remotes) {
  const repositoryIdentity = identity(remoteUrl);
  const inputs = [{ number: 4 }];
  for (const repository of names) inputs.push({ repository, number: 4 });
  for (const host of hosts) {
    inputs.push({ host, number: 4 }, { host, repository: names[0], number: 4 });
  }
  const project = { id: "project-1", repositoryIdentity };
  for (const input of inputs) {
    const answer = await Effect.runPromise(
      Effect.match(resolveTarget(input, project), {
        onFailure: (error) => ({ error: error._tag }),
        onSuccess: ({ host, repository, number, url }) => ({ host, repository, number, url }),
      }),
    );
    cases.push({ repositoryIdentity, input, answer });
  }
}
writeFileSync(
  path.join(fixtures, "pull_request_urls.json"),
  `${JSON.stringify(cases, null, 2)}\n`,
);
