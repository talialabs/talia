// Writes the schema descriptions `talia-schema` reads.
//
//   . scripts/upstream-env.sh && node tools/schema-ast/export.mjs
import * as path from "node:path";

import { addNewerKeys } from "./lib/additions.mjs";
import { describe } from "./lib/describe.mjs";
import { loadUpstream } from "./lib/upstream.mjs";
import { write } from "./lib/write.mjs";

const upstreamDir = process.env.TALIA_UPSTREAM;
if (!upstreamDir) throw new Error("schema-ast: set TALIA_UPSTREAM (. scripts/upstream-env.sh)");
const out = process.argv[2] ?? path.join(import.meta.dirname, "../../crates/talia-schema/data/schemas.json");

const up = await loadUpstream(upstreamDir);
const { nodes, roots, usage } = await describe(up, path.resolve(upstreamDir));

addNewerKeys(nodes);
const text = write(out, up.effectVersion, nodes, roots);

for (const [kind, times] of [...usage].sort()) console.log(`${String(times).padStart(6)}  ${kind}`);
console.log(`${Object.keys(roots).length} schemas, ${nodes.length} nodes, ${text.length} bytes: ${path.relative(process.cwd(), out)}`);
process.exit(0);
