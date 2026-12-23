// Writes expected/thread_file.json: the file the redesigned web app makes of a thread that is dropped
// from a server no link reaches (`threadContextAttachment`), its name and its text.
// Needs `. scripts/upstream-env.sh`, then `node thread_file.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    maxBuffer: 1 << 28,
  }).toString("utf8");
const whole = (source, start) => {
  const from = source.indexOf(start);
  if (from < 0) throw new Error(`no ${start}`);
  const rest = source.slice(from);
  const end = rest.match(/\n\}\n/);
  return rest.slice(0, end.index + end[0].length);
};
const constant = (source, name) => source.match(new RegExp(`^const ${name} = .*;$`, "m"))[0];

const references = read("packages/shared/src/composerContextReferences.ts");
const module = [
  // The answer's time is already the text `formatIso` gives.
  "const DateTime = { formatIso: (value) => value };",
  constant(references, "CONTEXT_ID_PATTERN"),
  whole(references, "function fnv1a64("),
  whole(references, "export function toComposerContextId("),
  whole(references, "export function toKindScopedComposerContextId("),
  whole(read("packages/shared/src/assistantCitations.ts"), "export function splitsSurrogatePair("),
  whole(read("packages/shared/src/threadTranscript.ts"), "export function threadTranscriptHeader("),
  whole(read("apps/web/src/lib/threadContextAttachment.ts"), "export function threadContextAttachment("),
].join("\n");

const item = (id, text) => ({ id, type: "assistant_message", ordinal: 1, text, ratio: 0.5 });
const cases = [
  ["environment-1", "thread-aside", "Why the lamp is off", [item("a", "It is unplugged.")]],
  ["550e8400-e29b-41d4-a716-446655440000", "t2", "", []],
  ["env.with.dots", "thread:delegated-task:command%3Amcp%3A91:lead", "a/b\\c: \"d\"?*<e>|f", [item("a", "line\nbreak \u2028 \u001f")]],
  ["environment-1", "t3", "Étude e\u0301 — 灯台 🔦 ½ Ⅻ ٣ _.-", [item("a", "éclair"), item("b", "🔦")]],
  ["environment-1", "t4", `${"x".repeat(63)}𝐀 past`, []],
  ["environment-1", "t5", `${"x".repeat(62)}𝐀 past`, []],
  ["environment-1", "t6", `${"🔦".repeat(70)}`, []],
  ["ünï", "t7", "Two   blanks\nand a line", []],
];

const dir = mkdtempSync(join(tmpdir(), "thread-file-"));
try {
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  writeFileSync(join(dir, "web.ts"), module);
  const web = await import(join(dir, "web.ts"));
  const made = [];
  for (const [environment, threadId, title, items] of cases) {
    const transcript = { threadId, title, updatedAt: "2026-03-04T05:06:07.089Z", items };
    const file = web.threadContextAttachment(environment, transcript);
    made.push({
      environment,
      answer: JSON.stringify(transcript),
      name: file.name,
      text: await file.text(),
    });
  }
  writeFileSync(new URL("expected/thread_file.json", import.meta.url), `${JSON.stringify(made, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
