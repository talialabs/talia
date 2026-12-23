// Writes expected/fence-titles.json: the file name the redesigned web app reads from the info line
// of a code fence, from its own code. Needs `. scripts/upstream-env.sh`, then `node code_blocks.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const CASES = [
  "",
  "title=a.ts",
  'title="a b.ts"',
  "title='a b.ts'",
  'title=""',
  'title="   "',
  'title="" src/x.ts',
  "file=Makefile",
  "filename=src/main.rs",
  "FILENAME=x.py",
  "files=x.py",
  "nottitle=x.py",
  "{1,3} title=x.go",
  "src/lib.rs",
  "./a.ts",
  "../../a/b.tsx",
  "/etc/hosts.conf",
  "@scope/pkg.json",
  "_x.y",
  "a.b",
  "a.",
  ".env",
  "./.gitignore",
  "/.npmrc",
  ".NET app.cs",
  ".NET",
  "1.0",
  "v1.2.3",
  "{1,3}",
  "showLineNumbers",
  "héllo.md",
  "über.rs x.ts",
  "a-b.c-d",
  "a-b.c_d",
  "x.ts:12",
  "title=",
  "title= x.ts",
  'title="unclosed x.ts',
  "lines=1-3 file='q r.md'",
];

const scratch = mkdtempSync(join(tmpdir(), "talia-fence-"));
const source = join(scratch, "logic.ts");
// Only the function and what it needs: the rest of the file imports React.
const whole = read("apps/web/src/components/chat/MarkdownCodeBlock.logic.ts");
const from = whole.indexOf("const FENCE_TITLE_ATTR_REGEX");
const to = whole.indexOf("export function extractPreCodeMeta");
writeFileSync(source, whole.slice(from, to));
const { extractFenceTitle } = await import(source);

const out = CASES.map((meta) => [meta, extractFenceTitle(meta)]);
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/fence-titles.json", import.meta.url), `${JSON.stringify(out)}\n`);
rmSync(scratch, { recursive: true });
