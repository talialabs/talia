// Writes expected/aside.json: the link and the record that the redesigned web app's own code makes
// of a thread, for "Add to chat" of a side chat, and in expected/aside-machines.json of a machine
// that `@` names.
// Needs `. scripts/upstream-env.sh`, then `node aside.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });
const read = (path) => git("show", `${WEB}:${path}`).toString("utf8");
const source = read("packages/shared/src/composerContextReferences.ts");

// A function of the file, from its first line to the brace that closes it.
const piece = (start) => {
  const from = source.indexOf(start);
  if (from < 0) throw new Error(`no ${start}`);
  const rest = source.slice(from);
  const end = rest.match(/\n\}\n/);
  return rest.slice(0, end.index + end[0].length);
};
const constant = (name) => source.match(new RegExp(`^const ${name} = .*;$`, "m"))[0];

const limit = read("packages/contracts/src/composerContext.ts").match(
  /COMPOSER_CONTEXT_LABEL_MAX_CHARS = (\d+)/,
)[1];
// The cutting of a long label: the whole of upstream's file, without what it imports for the rest.
const helpers = read("packages/shared/src/String.ts").replace(
  /^import .*$/m,
  "const THREAD_SEARCH_QUERY_MAX_LENGTH = 0;",
);

const module = [
  `const COMPOSER_CONTEXT_LABEL_MAX_CHARS = ${limit};`,
  constant("CONTEXT_PROTOCOL"),
  constant("COMPOSER_CONTEXT_HREF_PREFIX"),
  constant("CONTEXT_ID_PATTERN"),
  helpers,
  piece("function fnv1a64("),
  piece("export function toComposerContextId("),
  piece("export function toKindScopedComposerContextId("),
  piece("export function formatComposerContextHref("),
  piece("export function sanitizeComposerContextLabel("),
  piece("export function formatComposerContextReference("),
  piece("export function threadContextRecord("),
  piece("export function environmentContextRecord("),
].join("\n");

const long = "A title that goes on ".repeat(12);
const cases = [
  ["thread-aside", "Side chat"],
  ["550e8400-e29b-41d4-a716-446655440000", "Why the lamp [is] off\\on"],
  ["thread:delegated-task:command%3Amcp%3A91:lead", "Two   blanks\nand a line"],
  ["thread_Imported.thread", "  "],
  ["a".repeat(140), "Étude — 灯台 🔦"],
  ["ünï côde", long],
  ["::::", "x".repeat(260)],
];

const dir = mkdtempSync(join(tmpdir(), "aside-"));
try {
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  writeFileSync(join(dir, "references.ts"), module);
  const web = await import(join(dir, "references.ts"));
  const made = cases.map(([thread, title]) => {
    const record = web.threadContextRecord({ environmentId: "environment-1", threadId: thread }, title);
    return {
      thread,
      title,
      contextId: record.contextId,
      label: record.label,
      link: web.formatComposerContextReference(record),
      record,
    };
  });
  writeFileSync(
    new URL("expected/aside.json", import.meta.url),
    `${JSON.stringify(made, null, 1)}\n`,
  );
  const machines = [
    ["environment-1", "Build box"],
    ["550e8400-e29b-41d4-a716-446655440000", "The [big] one\\here"],
    ["env.with.dots", "Two   blanks\nand a line"],
    ["b".repeat(130), "   "],
    ["ünï", "x".repeat(260)],
  ].map(([environment, name]) => {
    const record = web.environmentContextRecord(environment, name);
    return { environment, name, link: web.formatComposerContextReference(record), record };
  });
  writeFileSync(
    new URL("expected/aside-machines.json", import.meta.url),
    `${JSON.stringify(machines, null, 1)}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}
