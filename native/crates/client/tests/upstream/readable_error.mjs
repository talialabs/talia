// Writes expected/readable_error.json: what the web app's own code makes of the words of an error.
// Needs `. scripts/upstream-env.sh`, then `node readable_error.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });
const source = git("show", `${WEB}:packages/client-runtime/src/work-log/presentation.ts`).toString("utf8");

const OVERLOADED = '{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"},"request_id":"req_1"}';
const word = (length) => "x".repeat(length);
const ERRORS = [
  "", "  \n ", "stream disconnected before completion", "  padded words  ", "two\nlines",
  // Only JSON.
  OVERLOADED, ` ${OVERLOADED}\n`, '{"message":"Plain message"}', '{"message":"  spaced  "}',
  '{"error":{"message":" "},"message":"Outer"}', '{"error":{"type":" rate_limit "}}', '{"error":{"code":"E42"}}',
  '{"error":{"code":42,"message":7}}', '{"type":"error"}', '{"type":"invalid_request"}', '{"type":"ERROR","error":"no"}',
  '{"error":"just words"}', '{"error":null,"message":"m"}', '{"error":[1]}', "{}", "{not json}", "{ (last error: x) }",
  '{"error":{"message":"Zeile 1\\nZeile 2"}}', '{"message":""}', '{"error":{"message":"","type":"t"}}',
  // JSON among words.
  `API Error: 529 ${OVERLOADED}`, `API Error 529: ${OVERLOADED}`, `529 ${OVERLOADED}`, `HTTP 503 ${OVERLOADED}`,
  `error:404 ${OVERLOADED}`, `Error 5290 ${OVERLOADED}`, `Request failed: ${OVERLOADED}`, `API ERROR: 500 ${OVERLOADED}`,
  `API Error: 529 ${OVERLOADED}. Try again in a minute.`, `API Error: 529 ${OVERLOADED} (attempt 3 of 10)`,
  `API Error: 529 ${OVERLOADED} (${word(46)})`, `API Error: 529 ${OVERLOADED} (${word(47)})`,
  `API Error: 529 ${OVERLOADED} .;: `, "Failed: {} done", 'Failed: {"a":1} done', "Failed: {x} (model=a) Then",
  'Failed: {"error":{"type":"bad"}}', 'a {"message":" m "} b {"message":"n"}', 'x [{"message":"m"}]',
  `Größe überschritten ${OVERLOADED} Bitte neu.`,
  // Diagnostics in parentheses.
  "All providers failed (providers=a,b; last error: 500 (upstream error)). Retry in a minute.",
  "All providers failed (provider=a last upstream error: x (y)", "Upstream gone away (model=a. This model is busy. Try b.",
  "Upstream gone away (MODEL=a", "Too bad (model=a)", "Too bad! (model=a)", "Could not (yet) reach it (request_id=1) (503)",
  "Could not reach it (request_id=1): (503)", "Something else (nothing to see) here", "Could not reach it (id [REDACTED]) now",
  "Could not reach it (mymodel=a) now", "Could not reach it (cf-ray: 8) .", "Could not reach it (cf-raymond) now",
  "Could not reach it (upstream   error)", "Could not reach it (trace_id=1)\nCheck the log.", "Could not reach it (error_description)",
  "Could not reach it (error_descriptions)", "Could not reach it (model=a. Restart it. You can", "Übergröße (model=a) x",
  "Ü (model=a) and later on (model=b) x", `Could not reach it (model=a) (${word(46)})`, `Could not reach it (model=a) (${word(47)})`,
  // Long ones.
  word(260), word(261), `${word(20)}. ${"word ".repeat(60)}`, `${word(24)}. ${"word ".repeat(60)}`,
  `${word(22)}. b. ${"word ".repeat(60)}`, `${word(39)} ${word(300)}`, `${word(40)} ${word(300)}`, `${"word ".repeat(70)}`,
  "one\ntwo\nthree\nfour", "one\ntwo\nthree\nfour\nfive", "one\r\n\r\n\r\n\r\nfive", `  \n${"one\n".repeat(5)}`,
  `Panic at start-up?\n${"  at frame\n".repeat(40)}`, `${"ä".repeat(178)}😀 ${word(100)}`, `${"😀 ".repeat(100)}`,
  `${"a".repeat(179)}. ${"word ".repeat(30)}`, `${"a".repeat(178)}. ${"word ".repeat(30)}`,
];

const dir = mkdtempSync(join(tmpdir(), "readable-error-"));
try {
  const from = source.indexOf("export interface ReadableErrorParts");
  const start = source.indexOf("export function parseReadableError");
  const end = source.indexOf("\n}\n", start) + 3;
  writeFileSync(join(dir, "error.ts"), source.slice(from, end));
  const { parseReadableError } = await import(join(dir, "error.ts"));
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/readable_error.json", import.meta.url),
    `${JSON.stringify(ERRORS.map((error) => [error, parseReadableError(error)]), null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
