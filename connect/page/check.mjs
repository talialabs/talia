// Searches the built page for upstream's names and pictures, and fails on anything that is not in
// the list below.
//
//   node check.mjs <built page>
//
// Every file is read: the words and comments of a script for any "t3", its code and packed files
// for the names. The list is for names that the wire, the files
// on a machine or the browser's storage know: changing one would break something, and none of them
// is shown as a name.
import { createHash } from "node:crypto";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

import { filesOf, isBlob, isProgram, kindOf } from "./files.mjs";

const dist = process.argv[2];
const upstream = process.env.TALIA_UPSTREAM;
const require = createRequire(import.meta.url);
const acorn = require(join(upstream, "node_modules/.pnpm/node_modules/acorn"));

const FORBIDDEN = [
  /(?<![A-Za-z0-9])t3(?![0-9])/gi,
  /(?<=[a-z])T3(?=[A-Z])/g,
  /pingdotgg|t3tools|t3\.(?:codes|chat|gg)/gi,
];
// In packed files and in code, where "t3" alone is chance or a minified variable.
const NAMES = /T3[ _-](?:Code|Connect|Chat)|t3\.(?:codes|chat)|pingdotgg|t3tools/g;

// [what may stand in the page, why, only in this file]
const ALLOWED = [
  // The wire and the machine.
  [/\/\.well-known\/t3\/|\/api\/t3-connect\/|\/__t3code\/|urn:t3:|t3_relay|t3-relay/g, "addresses and claims on the wire"],
  [/t3chat-link[\w-]*|(?:link|unlink)-t3chat/g, "the service's address for a paid plan, which is also where the machine limit comes from"],
  [/x-t3-[a-z-]+|application\/x-t3(?:code)?-[a-z-]+|data-t3-[a-z-]+|not_a_t3_environment/g, "headers, drag types and attributes"],
  [/t3-thread(?![A-Za-z0-9_])|\[!T3-INSIGHT-/g, "links to threads and a marker, as agents write them"],
  [/= T3;/g, "the name a workflow's script has the server's functions under"],
  [/t3-(?:web|mobile|launcher|connect)(?![A-Za-z0-9_])/g, "kinds of client and installation, and the id of the account page"],
  [/t3[-_]code(?:[-_]direct)?(?![A-Za-z0-9])/g, "the name of the machine's own tool server, and the id of a theme"],
  [/t3(?:code)?_[a-z][a-z_]*/g, "names of the tools that agents are given, and error codes"],
  [/(?<![A-Za-z0-9])T3CODE_[A-Z0-9_]+/g, "environment variables that the machine's server reads"],
  [/(?<![A-Za-z0-9])T3_[A-Z0-9_]+/g, "environment variables that a project's scripts are given"],
  [/t3\.json/g, "the project file, which talia reads"],
  [/^t3(?:code)?(?:-dev)?:?$/g, "a whole value that the server knows: a branch prefix, an owner, the desktop's scheme"],
  [/\(\?:t3\|t3code\)\/|\|t3-\(\?=|\^\(\?:t3\[-\/\]|\|t3code\(\?:\[-\/\]|\(\^\| \)t3-\(\?=/g, "patterns of the branch names that the server makes"],
  [/unknown-t3(?![A-Za-z0-9_])/g, "a kind of process that the server reports"],
  // The browser.
  [/t3code[.:][\w.:-]*|t3code-(?:dev|web|pierre-file-icon-sprite)/g, "keys in the browser's storage and names in traces"],
  [/t3\.(?:pullRequests|issues|backgroundActivity|trace)\.[\w.]*|(?<![A-Za-z0-9])t3:[a-z][\w:.-]*/g, "keys in the browser's storage"],
  [/t3-(?:chat(?:-dark)?|grove|ocean|ember|iris|light|theme|color-scheme|syntax-)(?![A-Za-z0-9])/g, "ids of colour themes, which settings store"],
  [/t3-(?:file-icon|file-find|tree|mobile-composer|mobile-draft-headline|thread-find|thread-context-drop|thread-popout|read-aloud|assistant-citation|citation|context|cut-line-note|epub|math|markdown-inline|raw-br|contain-scroll|fullscreen|draft-hero-transition|ghostty|host|mcp-app-document|pcm-capture|acp-registry-icons|connect-host-requests)[\w-]*/g, "names of styles, icons and elements"],
  // Inside the program.
  [/@t3tools\/[\w-]+/g, "names of upstream's packages, in names of parts of the program"],
  [/t3\/(?:contracts|file-preview|notifications)\//g, "ids of services and messages inside the program"],
  [/(?<![A-Za-z0-9])(?:__)?t3[A-Z]\w*|[a-z][A-Za-z]*T3[A-Z][A-Za-z]*/g, "names of properties and functions"],
  // Other people's words, and law.
  [/\|t3\|tema\|/g, "an indicator's name in the grammar of a syntax highlighter"],
  [/-t3\.\d+/g, "the version of upstream's copy of a library, in the licence list"],
  [/Copyright \(c\) 2026 T3 Tools Inc\./g, "upstream's licence asks for its notice", /^LICENSE-upstream\.txt$/],
];
// May be there or not: letters that fell together.
const CHANCE = [
  [/-[\w-]{8}\.(?:m?js|css|png|wasm|zst)/g, "the hash in the name of a built file"],
  [/[A-Za-z0-9+/]{60,}/g, "packed data"],
];

const RULES = [...ALLOWED, ...CHANCE];
const used = RULES.map(() => 0);
const found = [];

function search(file, text, patterns = FORBIDDEN) {
  const hits = patterns.flatMap((pattern) => [...text.matchAll(pattern)]);
  if (hits.length === 0) return;
  const spans = RULES.flatMap(([pattern, , only], entry) =>
    only && !only.test(file)
      ? []
      : [...text.matchAll(pattern)].map((match) => [match.index, match.index + match[0].length, entry]),
  );
  for (const hit of hits) {
    const [start, end] = [hit.index, hit.index + hit[0].length];
    const span = spans.find(([from, to]) => from <= start && end <= to);
    if (span) used[span[2]] += 1;
    else found.push({ file, around: text.slice(Math.max(0, start - 30), end + 30) });
  }
}

// A script in three parts: its strings, without packed data, its comments, and the code around them.
function searchScript(file, source) {
  const strings = [];
  const comments = [];
  const options = {
    ecmaVersion: "latest",
    allowHashBang: true,
    onToken(token) {
      if (token.type.label === "string") strings.push([token.start + 1, token.end - 1]);
      else if (token.type.label === "template") strings.push([token.start, token.end]);
    },
    onComment: (_, __, start, end) => comments.push([start, end]),
  };
  try {
    acorn.parse(source, { ...options, sourceType: "module" });
  } catch {
    strings.length = 0;
    comments.length = 0;
    acorn.parse(source, { ...options, sourceType: "script" });
  }
  let code = "";
  let done = 0;
  for (const [start, end] of [...strings, ...comments].sort((a, b) => a[0] - b[0])) {
    code += source.slice(done, start) + " ";
    done = end;
  }
  search(file, code + source.slice(done), [NAMES]);
  for (const [start, end] of strings) {
    const text = source.slice(start, end);
    if (!isBlob(text)) search(file, text, isProgram(text) ? [NAMES] : FORBIDDEN);
  }
  for (const [start, end] of comments) search(file, source.slice(start, end));
}

// Upstream's pictures, by content, and the drawings of its logo.
const pictures = new Map();
const drawings = [];
for (const folder of ["assets", "apps/web/public", "apps/web/src/components"]) {
  for (const entry of readdirSync(join(upstream, folder), { recursive: true })) {
    const path = join(upstream, folder, entry);
    if (!statSync(path).isFile()) continue;
    if (folder !== "apps/web/src/components" && /\.(png|ico|jpe?g|webp|svg|icns|gif)$/.test(path)) {
      pictures.set(createHash("sha256").update(readFileSync(path)).digest("hex"), `${folder}/${entry}`);
    }
    if (/T3Wordmark\.tsx$|logo[^/]*\.svg$/i.test(path)) {
      for (const [, d] of readFileSync(path, "utf8").matchAll(/\sd="([^"]{40,})"/g)) {
        drawings.push(d.slice(0, 40));
      }
    }
  }
}
if (drawings.length === 0) throw new Error("check.mjs: upstream's logo is not where it was");

for (const file of filesOf(dist)) {
  search(file, file);
  const bytes = readFileSync(join(dist, file));
  const picture = pictures.get(createHash("sha256").update(bytes).digest("hex"));
  if (picture) found.push({ file, around: `upstream's picture ${picture}` });
  if (kindOf(file) === "binary") {
    for (const [name] of bytes.toString("latin1").matchAll(NAMES)) {
      found.push({ file, around: name });
    }
    continue;
  }
  const text = bytes.toString("utf8");
  if (drawings.some((d) => text.includes(d))) found.push({ file, around: "upstream's logo" });
  if (kindOf(file) === "script") searchScript(file, text);
  else search(file, text);
}

const stale = ALLOWED.filter((_, entry) => used[entry] === 0);
if (found.length > 0 || stale.length > 0) {
  // Each surrounding text once, with the first file that has it.
  const shown = new Map(found.map(({ file, around }) => [around, file]).reverse());
  for (const [around, file] of [...shown].reverse()) {
    console.error(`${file}: ${JSON.stringify(around)}`);
  }
  if (found.length > 0) console.error(`check.mjs: ${found.length} names that are not allowed`);
  for (const [pattern] of stale) console.error(`check.mjs: allows ${pattern}, which is not there`);
  process.exit(1);
}
console.log(`check.mjs: no name or picture of upstream; ${used.reduce((a, b) => a + b, 0)} allowed technical strings`);
