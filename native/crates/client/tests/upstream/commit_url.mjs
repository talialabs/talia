// Writes expected/commit_url.json: the address of a commit on its host, by upstream's own
// `projectCommitUrl`, for made-up repositories of every forge.
// Needs `. scripts/upstream-env.sh`, then `node commit_url.mjs`.
import { writeFileSync } from "node:fs";

const { projectCommitUrl } = await import(
  `${process.env.TALIA_UPSTREAM}/packages/client-runtime/src/changeRequestLinks.ts`
);

const SHA = "4F1C2A9B77D0E14F1C2A9B77D0E14F1C2A9B77D0";
const LONG = "4f1c2a9b77d0e14f1c2a9b77d0e14f1c2a9b77d04f1c2a9b77d0e14f1c2a9b77";

const one = (provider, canonicalKey, remoteUrl, webUrl, sha = SHA) => ({
  identity: {
    ...(provider === null ? {} : { provider }),
    canonicalKey,
    locator: { remoteUrl },
    ...(webUrl === undefined ? {} : { webUrl }),
  },
  sha,
});

const cases = [
  one("github", "github.com/harbour/lamp", "git@github.com:harbour/lamp.git"),
  one("github", "github.com/harbour/lamp", "https://github.com/harbour/lamp.git", undefined, LONG),
  one("github", "github.com/harbour/lamp", "git@github.com:harbour/lamp.git", undefined, "4f1c2a9"),
  one("github", "github.com/harbour/lamp/more", "git@github.com:harbour/lamp/more.git"),
  one("github", "github.com/harbour/%2e%2e", "git@github.com:harbour/x.git"),
  one("github", "code.example.com/harbour/lamp", "http://code.example.com:8080/harbour/lamp.git"),
  one("github", "github.com/harbour/lamp", "git@github.com:harbour/lamp.git", "https://github.com/harbour/lamp/"),
  one("github", "github.com/harbour/lamp", "git@github.com:harbour/lamp.git", "ftp://github.com/harbour/lamp"),
  one("github", "github.com/harbour/lamp", "git@github.com:harbour/lamp.git", "https://who:pass@github.com/harbour/lamp?tab=1#top"),
  one("github", "github.com/harbour/lamp", "git@github.com:harbour/lamp.git", ""),
  one("gitlab", "gitlab.com/harbour/tides/lamp", "git@gitlab.com:harbour/tides/lamp.git"),
  one("gitlab", "altssh.gitlab.com/harbour/lamp", "ssh://git@altssh.gitlab.com:443/harbour/lamp.git"),
  one("bitbucket", "bitbucket.org/harbour/lamp", "git@bitbucket.org:harbour/lamp.git"),
  one("forgejo", "forge.example.com/harbour/lamp", "https://forge.example.com:3000/harbour/lamp.git"),
  one("forgejo", "forge.example.com/harbour/lamp", "git@forge.example.com:harbour/lamp.git", "https://forge.example.com/git/harbour/lamp"),
  one("gitcafe", "gitcafe.com/harbour/lamp", "git@gitcafe.com:harbour/lamp.git"),
  one("azure-devops", "ssh.dev.azure.com/v3/harbour/tides/lamp", "git@ssh.dev.azure.com:v3/harbour/tides/lamp"),
  one("azure-devops", "harbour.visualstudio.com/tides/_git/lamp", "https://harbour.visualstudio.com/tides/_git/lamp"),
  one("azure-devops", "dev.azure.com/harbour/_git/lamp", "https://dev.azure.com/harbour/_git/lamp"),
  one("tanstack-source", "source.tanstack.com/~harbour/lamp", "https://source.tanstack.com/~harbour/lamp.git"),
  one("tanstack-source", "source.tanstack.com/harbour/lamp", "https://source.tanstack.com/harbour/lamp.git", "https://source.tanstack.com/@harbour/lamp"),
  one("cursor-origin", "cursor.com/harbour/lamp", "https://cursor.com/codebase/harbour/lamp"),
  one("unknown", "git.example.com/harbour/lamp", "git@git.example.com:harbour/lamp.git"),
  one(null, "github.com/harbour/lamp", "git@github.com:harbour/lamp.git"),
  one("github", "", "git@github.com:harbour/lamp.git"),
];

const out = cases.map(({ identity, sha }) => ({
  identity,
  sha,
  url: projectCommitUrl(identity, sha),
}));
writeFileSync(
  new URL("expected/commit_url.json", import.meta.url),
  `${JSON.stringify(out, null, 2)}\n`,
);
