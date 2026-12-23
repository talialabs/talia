// Writes expected/terminal.json: what the redesigned web app's own code makes of a selection in a
// terminal ("Add to chat": the record and the link in the message), where its search finds a
// query in a line, what its package takes for links in a line (the lines of the web app's own tests
// of that) and where a path of them points.
// Needs `. scripts/upstream-env.sh`, then `node terminal.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });

const SELECTIONS = [
  // [the selected words, its rows one per line, the first row, the terminal's name]
  ["cargo test", "cargo test", 0, "Terminal 1"],
  ["\n\nerror: x\r\n  at y\n\n", "\n\nerror: x\n  at y\n\n", 41, "Terminal 2"],
  ["one\n\ntwo", "one\n\ntwo", 7, "vim"],
  ["\n\n\n", "\n\n\n", 3, "Terminal 1"],
  ["", "", 0, "Terminal 1"],
  ["a long line that wrapped", "a long line \nthat wrapped", 9, "node [dev] \\ server"],
  ["  indented", "  indented", 0, "  "],
  ["x", "x", 0, "線性 😀 ".repeat(40)],
  ["y".repeat(64_010), "y".repeat(64_010), 0, "Terminal 1"],
  [`${"y".repeat(63_983)}😀${"z".repeat(100)}`, "y", 0, "Terminal 1"],
];
const ID = "0f9a2b6c-1111-4222-8333-444455556666";

const LINES = [
  "error: Something FAILED here", "  Failed failed FAILED  ", "a  b   c", "Straße ΣΟΦΟΣ İstanbul kelvin",
  "say “hello” and ‘bye’", "aaaa", "no match at all", "   lead", "trail   ", "x\u00a0y",
];
const QUERIES = [
  "failed", "FAIL", "a b", "a  b", " c", "c ", " ", "σοφοσ", "istanbul", '"hello"', "'bye'", "aa",
  "lead", " lead", "x y", "", "é", "(",
];

const MORE = [
  "see https://example.com/a_(b). and http://localhost:3000/x?y=1#z, then src/main.rs:12:5",
  "  --> crates/client/src/terminal.rs:88:13", "cat ./README.md ../other/file ~/notes.txt /etc/hosts",
  "[label](https://example.com) (see docs/guide.md)", "open file:///tmp/a%20b.txt:3 now", "no links in these plain words",
  "線性 https://example.com/線 。 src/線.rs:1", 'File "app/main.py", line 3, in <module>', "**src/a.ts** and *b/c.ts:4*",
];
const MORE_PATHS = ["a:3", "./a/b:3:9", "././x", "~/y:2", "/z:1-4", "w", "//host/share", "dir/", "a:0", "file:///tmp/q%23r#L4C2"];

const dir = mkdtempSync(join(tmpdir(), "terminal-"));
try {
  const tar = join(dir, "source.tar");
  git("archive", "-o", tar, WEB, "packages/shared/src", "packages/contracts/src", "packages/terminal-ghostty/src/links.ts");
  execFileSync("tar", ["-xf", tar, "-C", dir]);
  for (const name of ["shared", "contracts"]) {
    symlinkSync(join(upstream, `packages/${name}/node_modules`), join(dir, `packages/${name}/node_modules`));
    writeFileSync(join(dir, `packages/${name}/package.json`), '{"type":"module"}');
  }
  const localise = (folder) => {
    for (const entry of readdirSync(join(dir, folder), { withFileTypes: true })) {
      const file = join(folder, entry.name);
      if (entry.isDirectory()) localise(file);
      else if (file.endsWith(".ts")) {
        const path = join(dir, file);
        const to = (target) => relative(dirname(path), join(dir, target)).replace(/^(?!\.)/, "./");
        writeFileSync(path, readFileSync(path, "utf8")
          .replace(/"@t3tools\/contracts\/settings"/g, () => `"${to("packages/contracts/src/settings.ts")}"`)
          .replace(/"@t3tools\/contracts"/g, () => `"${to("packages/contracts/src/index.ts")}"`)
          .replace(/"@t3tools\/shared\/([\w./-]+)"/g, (_, name) => `"${to(`packages/shared/src/${name}.ts`)}"`));
      }
    }
  };
  localise("packages/shared/src");
  localise("packages/terminal-ghostty/src");

  // The web app's own functions, cut out of their files: the files import the whole app.
  const cut = (file, name) => {
    const source = git("show", `${WEB}:apps/web/src/${file}`).toString();
    const from = source.search(new RegExp(`^(export )?function ${name}\\b`, "m"));
    if (from < 0) throw new Error(`no ${name} in ${file}`);
    return source.slice(from, source.indexOf("\n}\n", from) + 3).replace(/^export /, "") + `export { ${name} };\n`;
  };
  const marker = /const TRUNCATION_MARKER = [^\n]+;\n/.exec(
    git("show", `${WEB}:apps/web/src/lib/composerContextRecords.ts`).toString())[0];
  const web = join(dir, "packages/shared/src/web.ts");
  writeFileSync(web, [
    'import { formatComposerContextReference, sanitizeComposerContextLabel, toKindScopedComposerContextId } from "./composerContextReferences.ts";',
    'const COMPOSER_CONTEXT_TERMINAL_TEXT_MAX_CHARS = 64_000;',
    marker,
    cut("components/ThreadTerminalDrawer.tsx", "terminalSelectionLineRange"),
    cut("lib/terminalContext.ts", "normalizeTerminalContextText"),
    cut("lib/terminalContext.ts", "formatTerminalContextRange"),
    cut("lib/terminalContext.ts", "formatTerminalContextLabel"),
    cut("lib/terminalContext.ts", "formatTerminalContextReference"),
    cut("lib/composerContextRecords.ts", "clampContextText"),
    cut("lib/composerContextRecords.ts", "terminalContextRecord"),
    'import { joinPath, parseFileUrlHref, resolvePathLinkTarget, splitFilePathPosition } from "./fileLinks.ts";',
    'import { isAbsolutePath, isNetworkPath, isWindowsAbsolutePath, normalizeFileMetadataPath } from "./path.ts";',
    'import { safeDecodeURIComponent } from "./markdownLinks.ts";',
    'const FILESYSTEM_METADATA_PATH_MAX_LENGTH = 4096;',
    // What the server is asked about, without the asking.
    'const projectEnvironment = { fileMetadata: ({ input }) => input.path };',
    cut("hooks/useFileMetadata.ts", "getFileMetadataQueryAtom"),
  ].join("\n"));
  const app = await import(web);
  const search = await import(join(dir, "packages/shared/src/threadSearch.ts"));
  const contracts = await import(join(dir, "packages/contracts/src/composerContext.ts"));
  const { Schema } = await import(join(upstream, "packages/contracts/node_modules/effect/dist/index.js"));
  const decode = Schema.decodeUnknownSync(contracts.TerminalContextRecord);

  const records = SELECTIONS.map(([text, rows, row, name]) => {
    const normalized = app.normalizeTerminalContextText(text);
    let made = null;
    if (normalized.length > 0) {
      const range = app.terminalSelectionLineRange(row, rows);
      const context = { id: ID, terminalId: "term-1", terminalLabel: name.trim() || name, ...range, text: normalized };
      const record = app.terminalContextRecord(context);
      // A record the server would not take is not one.
      if (name.trim()) decode(record);
      made = { link: app.formatTerminalContextReference(context), record };
    }
    return { text, rows, row, name: name.trim() || name, made };
  });

  const found = [];
  for (const line of LINES) {
    for (const query of QUERIES) {
      const lengths = [];
      const offsets = search.findThreadSearchOccurrences(line, query, lengths);
      // In letters, as talia counts.
      const letters = (units) => Array.from(line.slice(0, units)).length;
      found.push({ line, query, found: offsets.map((at, i) => [letters(at), letters(at + lengths[i])]) });
    }
  }
  const links = await import(join(dir, "packages/terminal-ghostty/src/links.ts"));
  // Every string of the web app's tests of links is a line; so are these.
  const tests = git("show", `${WEB}:apps/web/src/terminal-links.test.ts`).toString();
  const literals = tests.match(/\/\/.*$|\/\*[\s\S]*?\*\/|"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|`(?:[^`\\]|\\.)*`/gm)
    .filter((one) => !one.startsWith("/") && !(one.startsWith("`") && one.includes("${")))
    .map((one) => Function(`return ${one}`)());
  const lines = [...new Set([...literals, ...MORE].flatMap((one) => one.split("\n")))]
    .filter((line) => line.length > 0 && line.length <= 1000);
  const folders = literals.filter((one) => /^(\/|[A-Za-z]:\\)[^\n:]* [^\n:]*$/.test(one) && !one.includes("(") && one.length < 80);
  const shaped = (line, link) => {
    const letters = (units) => Array.from(line.slice(0, units)).length;
    return {
      kind: link.kind,
      text: link.text,
      start: letters(link.start),
      end: letters(link.end),
      ...(link.fallback ? { fallback: { text: link.fallback.text, end: letters(link.fallback.end) } } : {}),
      ...(link.inner?.length ? { inner: link.inner.map((one) => shaped(line, one)) } : {}),
    };
  };
  const linked = [];
  const paths = new Set(MORE_PATHS);
  for (const line of lines) {
    // A half of a surrogate pair cannot be written down.
    if (!line.isWellFormed()) continue;
    const inside = folders.filter((folder) => line.includes(folder.replace(/[\\/]+$/, "")) && line !== folder);
    for (const folder of [null, ...inside.slice(0, 1)]) {
      const found = links.extractTerminalLinks(line, folder ?? undefined);
      for (const link of found) if (link.kind === "path") paths.add(link.text);
      linked.push({ line, ...(folder ? { folder } : {}), links: found.map((link) => shaped(line, link)) });
    }
  }
  // Every other one from a folder outside a home, with the home named.
  const targets = [...paths].map((text, at) => {
    const [cwd, home] = at % 2 ? ["/srv/app", "/var/home"] : ["/home/someone/project", undefined];
    const target = links.resolveTerminalLinkTarget(text, cwd, "box", home);
    return { text, cwd, ...(home ? { home } : {}), target, asked: app.getFileMetadataQueryAtom("here", target, cwd) };
  });

  const out = new URL("expected/terminal.json", import.meta.url);
  // Runs of one letter are written as such: two cases are as long as the server takes.
  const short = (_, value) => {
    if (typeof value !== "string" || value.length < 500) return value;
    const runs = [];
    for (const letter of value) {
      if (runs.at(-1)?.[0] === letter) runs.at(-1)[1] += 1;
      else runs.push([letter, 1]);
    }
    return { runs };
  };
  // The many cases of links are one line each.
  const rows = (cases) => `[\n${cases.map((one) => JSON.stringify(one)).join(",\n")}\n]`;
  const rest = JSON.stringify({ records, found }, short, 1).slice(0, -2);
  writeFileSync(out, `${rest},\n "links": ${rows(linked)},\n "targets": ${rows(targets)}\n}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
