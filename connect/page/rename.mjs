// Puts our names into the built page.
//
//   node rename.mjs <built page> <the page's address>
//
// Upstream's words are replaced in what was built, not in its sources: a translation is found by a
// hash of the English words in the sources, so changing those there would lose it (translations.mjs
// sees to the few that are found by what was built). In JavaScript only the insides of strings are
// touched, never code. The wire keeps its names: nothing in names.mjs matches an address path, a
// storage key, a header or a claim.
//
// A rule that finds nothing fails: upstream has changed, and the rule needs a look.
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

import { filesOf, kindOf } from "./files.mjs";
import { renamer } from "./names.mjs";

const [dist, pageAddress] = process.argv.slice(2);
const require = createRequire(import.meta.url);
const acorn = require(join(process.env.TALIA_UPSTREAM, "node_modules/.pnpm/node_modules/acorn"));
const names = renamer(pageAddress);

function renameScript(original) {
  // Before the strings: these read their neighbours as upstream wrote them.
  const source = names.replace(original, (where) => where === "code");
  const spans = [];
  const options = {
    ecmaVersion: "latest",
    allowHashBang: true,
    onToken(token) {
      if (token.type.label === "string") spans.push([token.start + 1, token.end - 1]);
      else if (token.type.label === "template") spans.push([token.start, token.end]);
    },
  };
  try {
    acorn.parse(source, { ...options, sourceType: "module" });
  } catch {
    spans.length = 0;
    acorn.parse(source, { ...options, sourceType: "script" });
  }
  let out = "";
  let done = 0;
  for (const [start, end] of spans) {
    out += source.slice(done, start) + names.renameString(source.slice(start, end));
    done = end;
  }
  return out + source.slice(done);
}

for (const file of filesOf(dist)) {
  const kind = kindOf(file);
  // Licence notices are never edited.
  if (kind === "binary" || /(^|\/)(LICENSE[^/]*|third-party-licenses\.json)$/.test(file)) continue;
  const path = join(dist, file);
  const before = readFileSync(path, "utf8");
  let after = before;
  if (kind === "script") after = renameScript(before);
  else if (kind === "page") after = names.replace(before, (where) => where === "words");
  if (after !== before) writeFileSync(path, after);
}

const dead = names.dead();
if (dead.length > 0) {
  console.error("rename.mjs: these rules found nothing; upstream has changed them:");
  for (const from of dead) console.error(`  ${from}`);
  process.exit(1);
}
console.log(`rename.mjs: ${names.hits()} replacements`);
