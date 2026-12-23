// Writes expected/thread-links.json: what the web app reads as a link to a thread, and which
// threads such a link can name, run from its own code. Needs `. scripts/upstream-env.sh`, then
// `node thread-links.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:packages/shared/src/threadLinks.ts`],
  { encoding: "utf8" },
);
const from = (start, end) => {
  const a = source.indexOf(start);
  const b = source.indexOf(end, a);
  if (a < 0 || b < 0) throw new Error(`upstream has no ${start}`);
  return source.slice(a, b);
};

const program = `
const Option = { getOrNull: (value: any) => value };
// TrimmedNonEmptyString.
const decode = (value: string) => value.trim() || null;
const decodeThreadId = decode;
const decodeEnvironmentId = decode;
const parseUrl = (href: string) => { try { return new URL(href); } catch { return null; } };
const DEFAULT_HOSTED_APP_URL = "https://app.t3.codes";
${from("export const THREAD_LINK_PROTOCOL", "const HOSTED_PREFIX")}
${from("const HOSTED_PREFIX", "const THREAD_HREF")}
${from("const HOSTED_PATH", "/** The threads a link can name")}
${from("export function threadLinkCandidates", "/** A v1 link its message")}
`;
const scratch = mkdtempSync(join(tmpdir(), "thread-links-"));
const file = join(scratch, "links.ts");
writeFileSync(file, program);
const { parseThreadLinkHref, threadLinkCandidates } = await import(file);

const ORIGINS = ["http://127.0.0.1:3773", "https://tower.example.test"];
const CASES = [
  "http://127.0.0.1:3773/threads/env-1/thread-1",
  "http://127.0.0.1:3773/env-1/thread-1",
  "HTTP://127.0.0.1:3773/threads/env-1/thread-1",
  "http://127.0.0.1:3774/threads/env-1/thread-1",
  "http://127.0.0.1:3773/settings/general",
  "http://127.0.0.1:3773/api/x",
  "http://127.0.0.1:3773/threads/env-1/thread-1?x=1",
  "http://127.0.0.1:3773/threads/env-1/thread-1#x",
  "http://127.0.0.1:3773/threads/env-1/thread-1/",
  "http://127.0.0.1:3773/threads/env-1",
  "http://127.0.0.1:3773/threads/env%2D1/thread%3Aone%2E",
  "http://127.0.0.1:3773/threads/env-1/thread.",
  "http://127.0.0.1:3773/threads/env-1/a%zz",
  "http://127.0.0.1:3773/threads/env-1/a%ff",
  "http://127.0.0.1:3773/threads/%20/thread-1",
  "http://127.0.0.1:3773/env-1/../threads/thread-1",
  "https://tower.example.test/threads/env-2/thread-2",
  "https://tower.example.test:443/env-2/thread-2",
  "http://tower.example.test/threads/env-2/thread-2",
  "https://app.t3.codes/threads/env-3/thread-3",
  "https://app.t3.codes/env-3/thread-3",
  "https://evil.example.test/threads/env-1/thread-1",
  "t3-thread://v1/thread-1",
  "t3-thread://v1/thread%3A1",
  "t3-thread://v1/",
  "t3-thread://v2/env-1/thread-1",
  "t3-thread://v2/env-1/thread%2F1",
  "t3-thread://v2/env-1",
  "t3-thread://v2//thread-1",
  "t3-thread://v3/env-1/thread-1",
  "file:///etc/passwd",
  "javascript://alert(1)",
  "t3code://app/settings",
];

const cases = CASES.map((href) => {
  const link = parseThreadLinkHref(href, ORIGINS);
  if (link === null) return [href, null];
  const refs = threadLinkCandidates(link, "mine");
  return [href, { environment: link.environmentId, threads: refs.map((ref) => ref.threadId) }];
});
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/thread-links.json", import.meta.url),
  `${JSON.stringify({ origins: ORIGINS, cases })}\n`,
);
rmSync(scratch, { recursive: true });
