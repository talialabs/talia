// Records upstream's answer to `tools.agentMcpServers` for the config files of
// `inputs.json`, which `tests/it` lays out again. Started by record.sh.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { withUpstream } from "../../../talia-web/tests/upstream/upstream.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const inputs = JSON.parse(readFileSync(join(here, "inputs.json"), "utf8"));

await withUpstream(
  async ({ connect, scrub, sandbox }) => {
    const { home } = sandbox.dirs;
    for (const [name, text] of Object.entries(inputs.files)) {
      mkdirSync(dirname(join(home, name)), { recursive: true });
      writeFileSync(join(home, name), text.replaceAll("<HOME>", home));
    }
    const client = await connect();
    const exit = await client.call("tools.agentMcpServers", {});
    mkdirSync(join(here, "expected"), { recursive: true });
    // As text, so that the order of the keys is kept and compared.
    const answer = JSON.stringify(scrub(exit.value), null, 1);
    writeFileSync(join(here, "expected", "agent-mcp-servers.json"), `${answer}\n`);
  },
  { settings: inputs.settings },
);
