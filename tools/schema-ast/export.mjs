// Writes the schema descriptions `talia-schema` reads.
//
//   . scripts/upstream-env.sh && node tools/schema-ast/export.mjs
import * as fs from "node:fs";
import * as path from "node:path";

import { describe } from "./lib/describe.mjs";
import { loadUpstream } from "./lib/upstream.mjs";

const upstreamDir = process.env.TALIA_UPSTREAM;
if (!upstreamDir) throw new Error("schema-ast: set TALIA_UPSTREAM (. scripts/upstream-env.sh)");
const out = process.argv[2] ?? path.join(import.meta.dirname, "../../crates/talia-schema/data/schemas.json");

const up = await loadUpstream(upstreamDir);
const { nodes, roots, usage } = await describe(up, path.resolve(upstreamDir));

// One node and one root a line, so that a change upstream reads as a diff.
const lines = (entries) => entries.join(",\n");
const text = `{
"effect":${JSON.stringify(up.effectVersion)},
"nodes":[
${lines(nodes.map((node) => JSON.stringify(node)))}
],
"roots":{
${lines(Object.entries(roots).map(([name, root]) => `${JSON.stringify(name)}:${JSON.stringify(root)}`))}
}
}
`;
fs.mkdirSync(path.dirname(out), { recursive: true });
fs.writeFileSync(out, text);

for (const [kind, times] of [...usage].sort()) console.log(`${String(times).padStart(6)}  ${kind}`);
console.log(`${Object.keys(roots).length} schemas, ${nodes.length} nodes, ${text.length} bytes: ${path.relative(process.cwd(), out)}`);
process.exit(0);
