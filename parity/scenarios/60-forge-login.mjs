// A repository on a host that no forge's name claims: the project takes the
// forge that the tool on the server's PATH is signed in to.
import { execFileSync } from "node:child_process";
import { chmodSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { createProject, SHELL, synchronized } from "./shared/flows.mjs";
import { slowLookup } from "./shared/slow-lookup.mjs";

const HOST = "code.example.test";

/** A `glab` that is signed in to the host and knows nothing else. */
const GLAB = `#!/bin/sh
case "$*" in
  "auth status --hostname ${HOST}") printf '${HOST}\\n  ✓ Logged in to ${HOST} as octo (config.yml)\\n' >&2 ;;
  *) exit 1 ;;
esac
`;

export default {
  title: "the forge of a self-hosted repository",
  priority: 3,
  async run(t) {
    const git = ["remote", "add", "origin", `https://${HOST}/group/app.git`];
    execFileSync("git", git, { cwd: t.project, env: { PATH: process.env.PATH, HOME: t.home } });
    const glab = join(t.home, "..", "bin", "glab");
    writeFileSync(glab, GLAB);
    chmodSync(glab, 0o755);
    slowLookup(t);

    await t.connect();
    const shell = await t.subscribe("shell", "orchestration.subscribeShell", SHELL);
    await shell.waitFor(synchronized, "synchronized");
    await createProject(t);
    await shell.waitFor((item) => JSON.stringify(item).includes('"provider":"gitlab"'), "the repository's forge");
    await t.settle();
    await shell.close();
  },
};
