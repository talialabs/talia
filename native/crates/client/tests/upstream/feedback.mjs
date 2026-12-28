// What upstream reads as `/feedback`: `node feedback.mjs`, after `. scripts/upstream-env.sh`.
// Writes `expected/feedback.json`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("run `. scripts/upstream-env.sh` first");
const source = execFileSync("git", ["-C", upstream, "show",
  "HEAD:packages/client-runtime/src/state/threadFeedback.ts"], { encoding: "utf8" });
const from = source.indexOf("export function parseCodexFeedbackCommand");
const parser = source.slice(from, source.indexOf("\n}\n", from) + 3);

const CASES = [
  "/feedback", "  /feedback  ", "/FeedBack slow", "/feedback\n\nit stopped\nhalfway  ", "/feedback   ",
  "/feedbacks", "/feedback: slow", "say /feedback", "/feed", "", "\u00a0/feedback\u00a0why", "/feedback\u0085x",
  "\ufeff/feedback", "//feedback", "/feedbäck", "/feedbac😀",
];

const dir = mkdtempSync(join(tmpdir(), "feedback-"));
try {
  const file = join(dir, "parse.ts");
  writeFileSync(file, parser);
  const { parseCodexFeedbackCommand } = await import(file);
  const read = CASES.map((text) => ({ text, read: parseCodexFeedbackCommand(text) }));
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/feedback.json", import.meta.url), `${JSON.stringify(read, null, 1)}\n`);
  console.log(`${read.length} messages`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
