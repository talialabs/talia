// What upstream leaves of the lines git echoes before a person reads them
// (`redactUrlCredentials`, not exported).
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { upstream, writeExpected } from "./lib.mjs";

const service = "apps/server/src/sourceControl/SourceControlRepositoryService.ts";
const source = NodeFS.readFileSync(NodePath.join(upstream, service), "utf8");
const start = source.indexOf("const URL_WITH_USERINFO");
const end = source.indexOf("\n}\n", source.indexOf("function redactUrlCredentials", start)) + 3;
if (start < 0 || end < 3) throw new Error("redactUrlCredentials has moved");
const text = source.slice(start, end).replace("(text: string): string", "(text)");
const redact = new Function(`${text}\nreturn redactUrlCredentials;`)();

// Made-up addresses and tokens.
const lines = [
  "fatal: unable to access 'https://host.test/a/b.git?token=abc'def': The requested URL returned error: 403",
  `fatal: repository 'https://host.test/a/b?token=ab"cd' not found`,
  `fatal: could not read "https://host.test/a?x=1": failed`,
  "fatal: repository 'https://host.test/a?token=one two' not found",
  "see https://host.test/a?token=abc'def now",
  `see https://host.test/a?token=abc"def now`,
  "'https://a.test/x?t=1' and 'https://b.test/y?t=2': refused",
  "'https://a.test/x?t=1' then 'kept' words",
  "'https://a.test/x?t=it's' then",
  "'https://a.test/x?t=1'",
  "'https://a.test/x?t=1'.",
  `"https://a.test/x?t=1' mixed`,
  "fatal: unable to access 'https://user:p@ss@host.test/a?sig=x': denied",
  "HTTPS://Host.test/a?Q=1 and git+ssh://me@host.test/a",
  "https://host.test/a? https://host.test/b",
  "no address here? 'just a question'",
  "fatal: Authentication failed for 'https://token@host.test/a/'",
];

writeExpected("redact", lines.map((line) => [line, redact(line)]));
