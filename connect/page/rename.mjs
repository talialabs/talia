// Puts our names into the built page.
//
//   node rename.mjs <built page> <the page's address>
//
// Upstream's words are replaced in what was built, not in its sources: a translation is found by a
// hash of the English words in the sources, so changing those there would lose it. In JavaScript
// only the insides of strings are touched, never code. The wire keeps its names: nothing here
// matches an address path, a storage key, a header or a claim.
//
// A rule that finds nothing fails: upstream has changed, and the rule needs a look.
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

import { filesOf, isBlob, isProgram, kindOf } from "./files.mjs";

const [dist, pageAddress] = process.argv.slice(2);
const require = createRequire(import.meta.url);
const acorn = require(join(process.env.TALIA_UPSTREAM, "node_modules/.pnpm/node_modules/acorn"));

const SITE = "https://talialabs.dev";
const PAGE = new URL(pageAddress).origin;

// `where`: "words" is every string and every page file; "command" is a string that reads as a
// sentence or a command; "code" is the JavaScript itself, for the few names that stand alone.
const RULES = [
  // Addresses. Longer before shorter.
  ["words", /https:\/\/app\.t3\.codes/g, PAGE],
  ["words", /https:\/\/t3\.codes\/schema\//g, `${SITE}/schema/`],
  ["words", /https:\/\/t3\.codes(\/download)?/g, SITE],
  ["words", /https:\/\/t3\.chat/g, SITE],
  ["words", /(?<![\w/.-])t3\.(?:chat|codes)(?![\w.-]*\w)/g, "talialabs.dev"],
  ["words", /(?:pingdotgg|t3tools(?:\/platform)?)\/t3code/g, "talialabs/talia"],

  // The colour theme that carries the name of their other product. Its id stays: it is stored.
  ["code", /(id:([`"'])t3-chat\2,label:([`"']))T3 Chat(?=\3)/g, "$1Rose"],

  // Names.
  ["words", /T3%20Code/g, "Talia"],
  ["words", /T3([ \u00a0-])Connect/g, "Talia$1Connect"],
  // Only read where the machine limit is looked up fails: a plan has no other name here.
  ["words", /T3([ \u00a0-])Chat/g, "Talia$1Plan"],
  ["words", /T3[ \u00a0-]Code/g, "Talia"],
  // Not where it is a name in code, as in a workflow's `= T3;`, or a marker that agents write.
  ["words", /(?<![A-Za-z0-9_])(?<!= )T3(?![A-Za-z0-9_;([]|\.[A-Za-z_]|-INSIGHT)/g, "Talia"],

  // The command. `npx t3` and `t3@<version>` are how their npm package is named; talia is not one.
  ["words", /npx t3 /g, "talia "],
  ["words", /(?<![A-Za-z0-9_])t3@/g, "Talia "],
  ["command", /(?<![\w.\-/:@$+|])t3(?![\w/+:|([]|\.[A-Za-z]|-[a-z0-9(])(?!\s*\d)/g, "talia"],

  // Names in examples that a person reads or copies.
  ["words", /t3\/(add-search|mobile-workflows)/g, "talia/$1"],
  ["command", /(?<![\w.\-/])t3\/(?![\w.])/g, "talia/"],
  ["words", /(\.git )t3code-pr-/g, "$1talia-pr-"],
  ["words", /(?<![\w.\-/:@$+|])t3-(?=Befehl|kommando)/g, "talia-"],
  ["words", /(?<=mcp_servers[^\n]{0,80})(?<![\w.-])t3code(?![\w-])/g, "talia"],
  ["words", /(?<![\w./:-])t3code(?![\w.:-])(?=[^\n]{0,80}mcp_servers)/g, "talia"],
  // What the app writes to the browser's console, and the address of a page about connecting.
  ["words", /\[t3-([a-z-]+)\]/g, "[talia-$1]"],
  ["words", /t3-connect-(troubleshooting|address)/g, "talia-connect-$1"],
  ["words", /but-t3-code-/g, "but-talia-"],
  ["words", /codex-t3/g, "codex-talia"],
  ["words", /\.t3\/sparse-checkout/g, ".talia/sparse-checkout"],
  // The name under which another app is told to add this one.
  ["words", /(mcp (?:add|login)(?: --[\w-]+(?: \S+)?)* )t3-?code\b/g, "$1talia"],

  // A word that stands alone in a piece of code, inside a sentence and in its translations.
  ["code", /(\(([`"'])code\2,\{className:([`"'])font-mono\3,children:([`"']))t3(?=\4)/g, "$1talia"],
  ["code", /(t:([`"'])code\2,i:\d+,c:([`"']))t3(?=\3)/g, "$1talia"],
];

const hits = RULES.map(() => 0);

function replace(text, wanted) {
  RULES.forEach(([where, from, to], rule) => {
    if (!wanted(where)) return;
    text = text.replace(from, (...found) => {
      hits[rule] += 1;
      // Expand $1 by hand, so that the hit is counted.
      return to.replace(/\$(\d)/g, (_, group) => found[Number(group)] ?? "");
    });
  });
  return text;
}

// The path of an icon reads as letters and numbers, "T3" among them.
const isDrawing = (text) => /^[MmZzLlHhVvCcSsQqTtAaEe0-9.,+\-\s]{12,}$/.test(text);
const readsAsWords = (text) => /\s|[^\x00-\x7f]|`/.test(text) && text !== "t3";

function renameString(text) {
  if (isBlob(text) || isDrawing(text) || isProgram(text)) return text;
  return replace(text, (where) => where === "words" || (where === "command" && readsAsWords(text)));
}

function renameScript(original) {
  // Before the strings: these read their neighbours as upstream wrote them.
  const source = replace(original, (where) => where === "code");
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
    out += source.slice(done, start) + renameString(source.slice(start, end));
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
  else if (kind === "page") after = replace(before, (where) => where === "words");
  if (after !== before) writeFileSync(path, after);
}

const dead = RULES.filter((_, rule) => hits[rule] === 0);
if (dead.length > 0) {
  console.error("rename.mjs: these rules found nothing; upstream has changed them:");
  for (const [, from] of dead) console.error(`  ${from}`);
  process.exit(1);
}
console.log(`rename.mjs: ${hits.reduce((a, b) => a + b, 0)} replacements`);
