// Writes expected/pull_checkout.json: the checkout command each forge's client makes for made-up
// pull requests. The directory of a Bitbucket clone is written as talia names it.
// Needs `. scripts/upstream-env.sh`, then `node pull_checkout.mjs`.
import { writeFileSync } from "node:fs";

const hosts = {
  github: "https://github.com/acme/app/pull/7",
  gitlab: "https://gitlab.com/acme/tools/app/-/merge_requests/7",
  "azure-devops": "https://dev.azure.com/acme/shop/_git/app/pullrequest/7",
  bitbucket: "https://bitbucket.org/acme/app/pull-requests/7",
  forgejo: "https://codeberg.org/acme/app/pulls/7",
  "cursor-origin": "https://origin.cursor.com/acme/app/pull/7",
  gitcafe: "https://git.cafe/acme/app/pulls/7",
  "tanstack-source": "https://tanstack.com/acme/app/pull/7",
};
const branches = ["work/7", "a b", "x;y", "feat_1.2@z+=,"];
const repositories = [null, "fork/app", "fork/sub/app", "fo rk/app"];

const cases = [];
for (const [provider, url] of Object.entries(hosts)) {
  const source = `${process.env.TALIA_UPSTREAM}/packages/source-control-${provider}`;
  const { definition } = await import(`${source}/src/shared/definition.ts`);
  const repositoryUrl = definition.parseChangeRequestUrl?.(new URL(url))?.repositoryUrl ?? null;
  const other = provider === "forgejo" ? ["https://git.example/o'neil/app/pulls/7"] : [];
  for (const headBranch of branches) {
    for (const headRepository of repositories) {
      for (const address of [url, ...other]) {
        const command = definition.checkoutCommand({
          number: 7,
          headBranch,
          headRepositoryNameWithOwner: headRepository,
          repositoryUrl:
            address === url
              ? repositoryUrl
              : definition.parseChangeRequestUrl(new URL(address)).repositoryUrl,
        });
        cases.push({
          provider,
          url: new URL(address).href,
          number: 7,
          headBranch,
          headRepository,
          command: command?.replace("t3code-pr-", "talia-pr-") ?? null,
        });
      }
    }
  }
}
writeFileSync(
  new URL("expected/pull_checkout.json", import.meta.url),
  `${JSON.stringify(cases, null, 1)}\n`,
);
