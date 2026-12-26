// Searches the built page for upstream's names and pictures, and fails on anything that
// allowed.mjs does not list, and on a secret key.
//
//   node check.mjs <built page>
//   node check.mjs --settings <built page>   the six settings are in its scripts; before rename.mjs,
//                                            which writes the page's address into them itself
//   node check.mjs --self-test               plants names, a key and a gap, and expects each found
//
// Every file is read. The strings of a script are read as the page will see them: escapes
// resolved, colour codes of a terminal taken out. The code around them, packed data and binary
// files are searched for the longer names only, since "t3" alone is chance or a short variable there.
import { createHash } from "node:crypto";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

import { BRANCH_SENTENCE, CHANCE, PHRASES, WHOLE, WORDS } from "./allowed.mjs";
import { filesOf, isBlob, isProgram, kindOf } from "./files.mjs";

const upstream = process.env.TALIA_UPSTREAM;
const require = createRequire(import.meta.url);
const acorn = require(join(upstream, "node_modules/.pnpm/node_modules/acorn"));

// In anything a person could read.
const FORBIDDEN = [
  /(?<![A-Za-z0-9])t3(?![0-9])/gi,
  /t3[\s_.+-]*(?:code|connect|chat)/gi,
  /(?<=[a-z])T3(?=[A-Z])/g,
  /pingdotgg|t3tools|t3\.(?:codes|chat|gg)|ping\.gg/gi,
  /(?<![A-Za-z])Theo(?![A-Za-z])/g,
  /julius/gi,
];
// In code, packed data and binary files.
const NAMES = /T3[ _-](?:Code|Connect|Chat)|t3code:\/\/|t3\.(?:codes|chat)|pingdotgg|t3tools|ping\.gg/g;

// Keys that nobody but a server may hold, and a page is read by anybody.
const SECRET = /(?:sk_live|sk_test|whsec)_(?=[A-Za-z0-9+/])/;
// What the build is given and has to have put into the page.
const SETTINGS = [
  "TALIA_CONNECT_PAGE_URL",
  "TALIA_CONNECT_RELAY_URL",
  "TALIA_CONNECT_CLERK_PUBLISHABLE_KEY",
  "TALIA_CONNECT_CLERK_JWT_TEMPLATE",
  "TALIA_CONNECT_CLERK_CLI_OAUTH_CLIENT_ID",
  "TALIA_CONNECT_CLERK_APP_OAUTH_CLIENT_ID",
];

const WORD = /[A-Za-z0-9_.:@/-]/;
const used = new Set();
let found = [];

function entryFor(list, value) {
  for (const [why, entries] of Object.entries(list)) {
    const entry = entries.find((one) => (one instanceof RegExp ? one.test(value) : one === value));
    if (entry !== undefined) return `${why}: ${entry}`;
  }
  return undefined;
}

/** `whole` says that `text` is one string of the program, not a file or a comment. */
function search(file, text, { patterns = FORBIDDEN, whole = false } = {}) {
  const hits = patterns.flatMap((pattern) => [...text.matchAll(pattern)]);
  if (hits.length === 0) return;
  if (whole && entryFor(WHOLE, text)) {
    used.add(entryFor(WHOLE, text));
    return;
  }
  const spans = [];
  for (const [phrase, , only] of PHRASES) {
    if (only && !only.test(file)) continue;
    for (let at = text.indexOf(phrase); at >= 0; at = text.indexOf(phrase, at + 1)) {
      spans.push([at, at + phrase.length, `phrase: ${phrase}`]);
    }
  }
  for (const pattern of CHANCE) {
    for (const match of text.matchAll(pattern)) spans.push([match.index, match.index + match[0].length]);
  }
  for (const hit of hits) {
    let [start, end] = [hit.index, hit.index + hit[0].length];
    const span = spans.find(([from, to]) => from <= start && end <= to);
    if (span) {
      if (span[2]) used.add(span[2]);
      continue;
    }
    while (start > 0 && WORD.test(text[start - 1])) start -= 1;
    while (end < text.length && WORD.test(text[end])) end += 1;
    const word = text.slice(start, end);
    // A full stop that ends a sentence is not part of the word, unless the word is listed with it.
    const bare = word.replace(/\.+$/, "");
    const entry = entryFor(WORDS, word) ?? entryFor(WORDS, bare);
    if (entry) used.add(entry);
    else if (!(text.includes(BRANCH_SENTENCE.marks) && BRANCH_SENTENCE.words.includes(bare))) {
      found.push({ file, around: text.slice(Math.max(0, start - 30), end + 30) });
    }
  }
}

const code = (all, hex) => {
  const point = Number.parseInt(hex, 16);
  return point <= 0x10ffff ? String.fromCodePoint(point) : all;
};

/** Text as a person would see it: escapes and references resolved, colour codes taken out. */
const plain = (text) =>
  text
    .replace(/\\u\{([0-9a-f]+)\}/gi, code)
    .replace(/\\u([0-9a-f]{4})/gi, code)
    .replace(/\\x([0-9a-f]{2})/gi, code)
    .replace(/&#x([0-9a-f]+);/gi, code)
    .replace(/&#(\d+);/g, (all, number) => code(all, Number(number).toString(16)))
    .replace(/%([0-9a-f]{2})/gi, code)
    .replace(/\\[nrt]/g, "\n")
    .replace(/\x1b\[[0-9;]*[A-Za-z]/g, " ");

function searchScript(file, source) {
  const strings = [];
  const comments = [];
  const spans = [];
  const options = {
    ecmaVersion: "latest",
    allowHashBang: true,
    onToken(token) {
      const template = token.type.label === "template";
      if (!template && token.type.label !== "string") return;
      // A tagged template may hold an escape that has no meaning: then it is read as written.
      strings.push(token.value ?? source.slice(token.start, token.end));
      spans.push(template ? [token.start, token.end] : [token.start + 1, token.end - 1]);
    },
    onComment: (_, text, start, end) => {
      comments.push(text);
      spans.push([start, end]);
    },
  };
  try {
    acorn.parse(source, { ...options, sourceType: "module" });
  } catch {
    strings.length = comments.length = spans.length = 0;
    acorn.parse(source, { ...options, sourceType: "script" });
  }
  let rest = "";
  let done = 0;
  for (const [start, end] of spans.sort((a, b) => a[0] - b[0])) {
    rest += source.slice(done, start) + " ";
    done = end;
  }
  // A regular expression writes its dots and slashes with a backslash.
  search(file, (rest + source.slice(done)).replaceAll("\\", ""), { patterns: [NAMES] });
  for (const string of strings) {
    if (isBlob(string) || isProgram(string)) search(file, plain(string), { patterns: [NAMES] });
    else search(file, plain(string), { whole: true });
  }
  for (const comment of comments) search(file, comment);
}

function searchText(file, kind, text) {
  if (kind === "script") searchScript(file, text);
  else search(file, plain(text));
}

/** Only the key's beginning is told: what this prints ends up in logs. */
function searchSecret(file, text) {
  const key = SECRET.exec(text);
  if (key) found.push({ file, around: `a secret key: ${key[0]}…` });
}

/** The settings that stand as a string in none of the scripts. */
const missingSettings = (scripts, values) =>
  SETTINGS.filter(
    (name) =>
      !values[name] ||
      !['"', "'", "`"].some((mark) =>
        scripts.some((script) => script.includes(mark + values[name] + mark)),
      ),
  );

function selfTest() {
  const planted = [
    ["script", 'const a = "Open t3code: now";'],
    ["script", 'const a = "t3code://pair?x=1";'],
    ["script", 'const a = "the mt3code tool";'],
    ["script", 'const a = "First\\nT3 threads";'],
    ["script", 'const a = "\\u0054\\u0033 Code";'],
    ["script", 'const a = "T3_Code";'],
    ["script", 'const a = "see ping.gg";'],
    ["script", 'const a = "made by Theo";'],
    ["script", 'const a = "Use julius/ and the ID";'],
    ["script", 'const a = "\\x1b[1;36mt3code\\x1b[0m";'],
    ["script", "const a = `Use ${b} with T3 Code`;"],
    ["script", 'const a = "Talia · T3 Chat";'],
    ["script", 'const a = "T3 Code · Laptop";'],
    ["script", "const a = /t3\\.codes/;"],
    ["script", "// Ask in T3 Code."],
    ["script", `const a = "t3code://${"x".repeat(300)}";`],
    ["page", "<title>&#84;3 Code</title>"],
    ["page", '<a href="?name=T3%20Code">'],
  ];
  const fine = [
    ["script", 'const a = "t3code:theme", b = "t3", c = "t3code:";'],
    ["script", 'const a = "Run it on T3_WORKTREE_BRANCH.";'],
    ["script", 'const a = "Revoke \\"T3 Code · …\\" there";'],
    ["script", 'const a = "For example, t3 or t3/ produces t3/add-search.";'],
    ["script", 'const a = "/.well-known/t3/environment", b = "^[!T3-INSIGHT-";'],
  ];
  const wrong = [];
  for (const [kind, source] of planted) {
    found = [];
    searchText("planted", kind, source);
    if (found.length === 0) wrong.push(`not found: ${source.slice(0, 80)}`);
  }
  for (const [kind, source] of fine) {
    found = [];
    searchText("planted", kind, source);
    if (found.length > 0) wrong.push(`refused: ${source}`);
  }
  // A key of each sort, and the words that a library says about such keys.
  for (const sort of ["sk_live", "sk_test", "whsec"]) {
    found = [];
    searchSecret("planted", `const a = "${sort}_Ab1234";`);
    if (found.length === 0) wrong.push(`not found: a key that begins with ${sort}_`);
    found = [];
    searchSecret("planted", `a.startsWith("${sort}_"), "${sort}_..."`);
    if (found.length > 0) wrong.push(`refused: the word ${sort}_`);
  }
  // Each setting in turn is left out of an otherwise whole page.
  const values = Object.fromEntries(SETTINGS.map((name) => [name, `value of ${name}`]));
  for (const left of [undefined, ...SETTINGS]) {
    const scripts = SETTINGS.filter((name) => name !== left).map((name) => `a(\`${values[name]}\`)`);
    const missing = missingSettings(scripts, values);
    if (String(missing) !== String(left ?? "")) wrong.push(`settings without ${left}: ${missing}`);
  }
  for (const line of wrong) console.error(line);
  if (wrong.length > 0) process.exit(1);
  console.log(
    `check.mjs: the self-test found all ${planted.length} planted names, a key of each sort and every left-out setting`,
  );
}

// Upstream's pictures, by content, and the drawings of its logo.
function upstreamPictures() {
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
  return { pictures, drawings };
}

function check(dist) {
  const { pictures, drawings } = upstreamPictures();
  for (const file of filesOf(dist)) {
    search(file, file);
    const bytes = readFileSync(join(dist, file));
    const picture = pictures.get(createHash("sha256").update(bytes).digest("hex"));
    if (picture) found.push({ file, around: `upstream's picture ${picture}` });
    searchSecret(file, bytes.toString("latin1"));
    const kind = kindOf(file);
    if (kind === "binary") {
      for (const [name] of bytes.toString("latin1").matchAll(NAMES)) found.push({ file, around: name });
      continue;
    }
    const text = bytes.toString("utf8");
    if (drawings.some((d) => text.includes(d))) found.push({ file, around: "upstream's logo" });
    searchText(file, kind, text);
  }

  const stale = [
    ...PHRASES.map(([phrase]) => `phrase: ${phrase}`),
    ...[WHOLE, WORDS].flatMap((list) =>
      Object.entries(list).flatMap(([why, entries]) => entries.map((entry) => `${why}: ${entry}`)),
    ),
  ].filter((entry) => !used.has(entry));
  if (found.length > 0 || stale.length > 0) {
    // Each surrounding text once, with the first file that has it.
    const shown = new Map(found.map(({ file, around }) => [around, file]).reverse());
    for (const [around, file] of [...shown].reverse()) {
      console.error(`${file}: ${JSON.stringify(around)}`);
    }
    if (found.length > 0) console.error(`check.mjs: ${found.length} findings that are not allowed`);
    for (const entry of stale) console.error(`check.mjs: allows what is not there: ${entry}`);
    process.exit(1);
  }
  console.log(`check.mjs: no name or picture of upstream beyond the ${used.size} allowed`);
}

function checkSettings(dist) {
  const scripts = filesOf(dist)
    .filter((file) => kindOf(file) === "script")
    .map((file) => readFileSync(join(dist, file), "utf8"));
  const missing = missingSettings(scripts, process.env);
  for (const name of missing) console.error(`check.mjs: ${name} is not in the built page`);
  if (missing.length > 0) process.exit(1);
  console.log(`check.mjs: all ${SETTINGS.length} settings are in the built page`);
}

if (process.argv[2] === "--self-test") selfTest();
else if (process.argv[2] === "--settings") checkSettings(process.argv[3]);
else check(process.argv[2]);
