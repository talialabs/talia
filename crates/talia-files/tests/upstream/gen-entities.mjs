// Writes src/favicon/entities.tsv, HTML's named character references, from the
// packages upstream decodes them with. Run from upstream's apps/server:
//   node <talia>/crates/talia-files/tests/upstream/gen-entities.mjs
// A name of the legacy kind, which HTML decodes without `;`, has a third field.
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const require = createRequire(join(process.cwd(), "package.json"));
const load = async (name) => import(pathToFileURL(require.resolve(name)));
const { characterEntities } = await load("character-entities");
const { characterEntitiesLegacy } = await load("character-entities-legacy");

const legacy = new Set(characterEntitiesLegacy);
// Sorted by the name's code units, each value as the hex of its code points.
const lines = Object.entries(characterEntities)
  .sort(([a], [b]) => (a < b ? -1 : 1))
  .map(([name, value]) => {
    const points = [...value].map((c) => c.codePointAt(0).toString(16)).join(" ");
    return `${name}\t${points}${legacy.has(name) ? "\tlegacy" : ""}`;
  });
writeFileSync(new URL("../../src/favicon/entities.tsv", import.meta.url), `${lines.join("\n")}\n`);
console.log(`${lines.length} entities, ${legacy.size} legacy`);
