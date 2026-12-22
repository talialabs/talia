// Writes recorded/<scenario>.json: the scenario and what upstream did with it.
// Run it with record.sh.
import { mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { run } from "./oracle.mjs";
import { scenarios } from "./scenarios.mjs";

const out = join(dirname(fileURLToPath(import.meta.url)), "recorded");
const { ClaudeProviderCapabilities } = await import(
  `${process.env.TALIA_UPSTREAM}/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterSupport.ts`
);
const only = process.argv.slice(2);
mkdirSync(out, { recursive: true });
if (only.length === 0) for (const file of readdirSync(out)) rmSync(join(out, file));
// Large and always the same, so the recordings only name them.
const capabilities = JSON.stringify(ClaudeProviderCapabilities);
writeFileSync(join(out, "..", "capabilities.json"), `${JSON.stringify(ClaudeProviderCapabilities, null, 1)}\n`);
const short = (key, value) =>
  key === "capabilities" && JSON.stringify(value) === capabilities ? "$capabilities" : value;
for (const scenario of scenarios(ClaudeProviderCapabilities)) {
  if (only.length > 0 && !only.includes(scenario.name)) continue;
  const { records: _, others: __, ...input } = structuredClone(scenario);
  const { stored, others, upstream } = await run(scenario);
  writeFileSync(
    join(out, `${scenario.name}.json`),
    `${JSON.stringify({ ...input, records: stored, ...(others.length > 0 ? { others } : {}), upstream }, short, 1)}\n`,
  );
}
process.exit(0);
