// Files the translations of the texts that patches/ add (texts.mjs), and keeps those of the messages
// whose English carries a name. Run on the copy of upstream, before it is built.
//
//   node translations.mjs <copy of upstream> <the page's address>
//
// A translation is filed under a hash of the English words. Most hashes are written into the page
// when it is built, from upstream's words, and renaming what was built leaves them as they are. A
// message written as `msg("…")` is hashed while the page runs, from the words as they are then: ours.
// So every translation of a message with a name is filed a second time, under the hash of our words.
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

import { renamer } from "./names.mjs";
import { TEXTS } from "./texts.mjs";

const [work, pageAddress] = process.argv.slice(2);
const { renameString } = renamer(pageAddress);

// Upstream's translation library, to hash as the page does.
const web = createRequire(join(work, "apps/web/package.json"));
const i18n = createRequire(createRequire(web.resolve("gt-react")).resolve("gt-i18n"));
const { hashSource } = await import(i18n.resolve("generaltranslation/id"));

// A message is text, or a list of text and places for values and elements, or one of those per case
// of a plural. `t`, `i` and `v` say what an element is; they are not words.
function renameTree(node) {
  if (typeof node === "string") return renameString(node);
  if (Array.isArray(node)) return node.map(renameTree);
  if (node === null || typeof node !== "object") return node;
  return Object.fromEntries(
    Object.entries(node).map(([key, value]) => [key, /^[tiv]$/.test(key) ? value : renameTree(value)]),
  );
}

const folder = join(work, "apps/web/src/i18n/translations");
const read = (file) => JSON.parse(readFileSync(join(folder, file), "utf8"));

const languages = readdirSync(folder).filter((file) => file.endsWith(".json") && file !== "en.json");
const patchFolder = fileURLToPath(new URL("patches/", import.meta.url));
const patches = readdirSync(patchFolder).map((file) => readFileSync(join(patchFolder, file), "utf8"));
const english = read("en.json");
const ours = Object.entries(TEXTS).map(([source, translations]) => {
  const missing = languages.filter((file) => !translations[file.replace(/\.json$/, "")]);
  if (missing.length > 0 || !patches.some((patch) => patch.includes(`gt\`${source}\``))) {
    console.error(`translations.mjs: ${JSON.stringify(source)}: ${missing.join(", ") || "no patch has it"}`);
    process.exit(1);
  }
  const key = hashSource({ source, dataFormat: "MESSAGE_TREE" }); // what gt`…` asks for
  english[key] = source;
  return [key, translations];
});

const moved = [];
for (const [key, source] of Object.entries(english)) {
  const renamed = renameTree(source);
  if (JSON.stringify(renamed) === JSON.stringify(source)) continue;
  const format = ["MESSAGE_TREE", "JSX"].find(
    (dataFormat) => hashSource({ source, dataFormat }) === key,
  );
  if (!format) {
    // A message with a context: its hash needs the context, which the table of English lacks.
    console.error(`translations.mjs: cannot hash ${key} again: ${JSON.stringify(source)}`);
    process.exit(1);
  }
  moved.push([key, hashSource({ source: renamed, dataFormat: format })]);
}
if (moved.length === 0) {
  console.error("translations.mjs: no message carries a name; upstream has changed its tables");
  process.exit(1);
}

let filed = 0;
for (const file of languages) {
  const table = read(file);
  for (const [key, translations] of ours) table[key] = translations[file.replace(/\.json$/, "")];
  for (const [from, to] of moved) {
    if (from in table && !(to in table)) {
      table[to] = table[from];
      filed += 1;
    }
  }
  writeFileSync(join(folder, file), JSON.stringify(table));
}
console.log(`translations.mjs: ${moved.length} messages carry a name, ${filed} translations filed again`);
