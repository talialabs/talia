// Writes expected/terminal.json: what the redesigned web app's own code makes of a selection in a
// terminal ("Add to chat": the record and the link in the message), and where its search finds a
// query in a line.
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

const dir = mkdtempSync(join(tmpdir(), "terminal-"));
try {
  const tar = join(dir, "source.tar");
  git("archive", "-o", tar, WEB, "packages/shared/src", "packages/contracts/src");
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
  writeFileSync(out, `${JSON.stringify({ records, found }, short, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
