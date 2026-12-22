// Records what upstream's server says of an installation before anything was
// installed. Started by record.sh.
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { withUpstream } from "../../../talia-web/tests/upstream/upstream.mjs";

const expected = join(dirname(fileURLToPath(import.meta.url)), "expected");
mkdirSync(expected, { recursive: true });

// The built-in instances and a second account, which the settings page asks
// about as well.
const instances = ["claudeAgent", "codex", "antigravity", "claude_work"];
const providerInstances = { claude_work: { driver: "claudeAgent", displayName: "Work" } };

await withUpstream(
  async ({ connect, scrub }) => {
    const client = await connect();
    const answers = [];
    for (const instanceId of instances) {
      const payload = { instanceId };
      const found = await client.stream("provider.install.subscribe", payload);
      answers.push({ payload, ...found });
    }
    writeFileSync(join(expected, "idle.json"), `${JSON.stringify(scrub(answers), null, 1)}\n`);
  },
  // No update check: the recorder reaches nothing outside.
  { settings: { enableProviderUpdateChecks: false, providerInstances } },
);
