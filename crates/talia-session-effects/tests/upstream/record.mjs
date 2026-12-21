// Writes recorded/*.json: the scenarios and what upstream did with them. Run it
// with record.sh.
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { v2 } from "./upstream.mjs";

const out = join(dirname(fileURLToPath(import.meta.url)), "recorded");
mkdirSync(out, { recursive: true });
for (const name of ["policy", "effects"]) {
  const { record } = await import(`./${name}.mjs`);
  writeFileSync(join(out, `${name}.json`), `${JSON.stringify(await record(), null, 1)}\n`);
}
const { ClaudeProviderCapabilities } = await v2("Adapters/ClaudeAdapterSupport");
const capabilities = `${JSON.stringify(ClaudeProviderCapabilities, null, 1)}\n`;
writeFileSync(join(out, "capabilities.json"), capabilities);
process.exit(0);
