// Writes src/entities.rs from upstream's `character-entities`, which its worker
// adds to the XML parser for EPUB.
// usage: node tests/upstream/entities.mjs <upstream checkout> > src/entities.rs
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const require = createRequire(`${process.argv[2]}/apps/server/package.json`);
const { characterEntities } = await import(pathToFileURL(require.resolve("character-entities")));

const literal = (value) =>
  `"${[...value]
    .map((c) => (/^[ !#-[\]-~]$/.test(c) ? c : `\\u{${c.codePointAt(0).toString(16)}}`))
    .join("")}"`;

const names = Object.keys(characterEntities).sort();
console.log("//! HTML's named characters (`character-entities`, MIT), sorted by name.");
console.log("//! Made by `tests/upstream/entities.mjs`.");
console.log("\n#[rustfmt::skip]\npub(crate) const ENTITIES: &[(&str, &str)] = &[");
for (const name of names) console.log(`    (${literal(name)}, ${literal(characterEntities[name])}),`);
console.log("];");
