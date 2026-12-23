// Writes expected/context.json: what the redesigned web app's own code makes of what a message takes
// along (`composerContextReferences.ts`, `composerContextRecords.ts`, `terminalContext.ts`,
// `ThreadTerminalDrawer.tsx`), for made-up input. Needs `. scripts/upstream-env.sh`, then
// `node context.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

/** The named top-level function of a source file. */
const one = (source, name) => {
  const found = source.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"));
  if (!found) throw new Error(`no ${name}`);
  return found[0].replace(/^(export )?/, "export ");
};

const dir = mkdtempSync(join(tmpdir(), "context-"));
try {
  const references = read("packages/shared/src/composerContextReferences.ts");
  const records = read("apps/web/src/lib/composerContextRecords.ts");
  const terminal = read("apps/web/src/lib/terminalContext.ts");
  const drawer = read("apps/web/src/components/ThreadTerminalDrawer.tsx");
  const format = read("packages/shared/src/reviewCommentFormat.ts");
  writeFileSync(
    join(dir, "web.ts"),
    [
      "const COMPOSER_CONTEXT_LABEL_MAX_CHARS = 200;",
      "const COMPOSER_CONTEXT_TERMINAL_TEXT_MAX_CHARS = 64_000;",
      "const CONTEXT_ID_PATTERN = /^[a-z0-9_-]{1,128}$/i;",
      'const COMPOSER_CONTEXT_HREF_PREFIX = "t3-context://v1/";',
      'const TRUNCATION_MARKER = "\\n… truncated …";',
      // Only segments graphemes where a label is over the limit, which none here is.
      one(format, "sliceSurrogateSafe"),
      one(references, "fnv1a64"),
      one(references, "toComposerContextId"),
      one(references, "toKindScopedComposerContextId"),
      one(references, "sanitizeComposerContextLabel"),
      one(references, "formatComposerContextHref"),
      one(references, "formatComposerContextReference"),
      one(records, "clampContextText"),
      one(terminal, "normalizeTerminalContextText"),
      one(terminal, "formatTerminalContextRange"),
      one(terminal, "formatTerminalContextLabel"),
      one(records, "terminalContextRecord"),
      one(drawer, "terminalSelectionLineRange"),
    ].join("\n"),
  );
  const web = await import(join(dir, "web.ts"));

  const ids = [
    ["terminal", "0b2c9f6e-1c1a-4a5e-9f8b-2a5f1d3c4b5a"],
    ["thread", "thread-1"],
    ["thread", "thread:with:colons"],
    ["environment", "a b/c.d"],
    ["review-comment", "x".repeat(130)],
    ["thread", "über:😀"],
    ["thread", "::::"],
  ].map(([kind, producer]) => ({ kind, producer, id: web.toKindScopedComposerContextId(kind, producer) }));

  const selection = (over) => ({
    id: "0b2c9f6e-1c1a-4a5e-9f8b-2a5f1d3c4b5a",
    terminalId: "term-1",
    terminalLabel: "Terminal 1",
    lineStart: 3,
    lineEnd: 5,
    text: "\n$ cargo test\r\n  running 2 tests\n\n",
    ...over,
  });
  const terminals = [
    selection({}),
    selection({ lineStart: 12, lineEnd: 12, text: "one line" }),
    selection({ terminalLabel: "pnpm [dev] \\ watch" }),
  ].map((input) => {
    const record = web.terminalContextRecord(input);
    return {
      input,
      record,
      link: web.formatComposerContextReference({ kind: "terminal", contextId: record.contextId, label: record.label }),
    };
  });

  // A text at the limit and past it, kept short here: how long what is made of it is, and its end.
  const long = [64_000, 64_001, 70_000].map((units) => {
    const { text } = web.terminalContextRecord(selection({ text: "a".repeat(units) }));
    return { units, length: text.length, end: text.slice(-20) };
  });

  const ranges = [
    [0, "one"],
    [41, "\n\nfirst\n\nlast\n\n"],
    [7, "a\r\nb"],
    [7, "\n\n"],
  ].map(([start, rows]) => ({ start, rows, range: web.terminalSelectionLineRange(start, rows) }));

  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(
    new URL("expected/context.json", import.meta.url),
    `${JSON.stringify({ ids, terminals, long, ranges }, null, 1)}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}
