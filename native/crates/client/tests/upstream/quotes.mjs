// Writes expected/quotes.json: what the redesigned web app's own code makes of a selected part of an
// answer: where it stands, the link that goes into the message, and the words of its chip.
// Needs `. scripts/upstream-env.sh`, then `node quotes.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });
const read = (path) => git("show", `${WEB}:${path}`).toString("utf8");

const TEXTS = [
  "The signal waits for two readings below the limit.",
  "One.\n\nTwo  three\tfour.\n",
  "  padded  ",
  "nur\u00a0ein\u3000Leer\ufeffzeichen und ein \u0085 keines",
  `${"a".repeat(31)}😀bc😀${"d".repeat(31)}`,
  `${"😀".repeat(40)} x ${"😀".repeat(40)}`,
  "線性代數的考試 (part 2) & [more] + 100% ~ done! 'quoted' *bold* a=b?c#d/e\\f",
];
// Parts of each, in UTF-16 units; -1 is the end.
const PARTS = [[0, -1], [0, 3], [4, 10], [3, 8], [5, 9], [31, 33], [33, 35], [80, 83], [2, 8]];
const IDS = [
  ["env-1", "thread:mcp:a/b", "msg_01"],
  ["env (2)", "t!'*~.-_", "claude:msg:%3A é"],
];
const COMMENTS = ["", "  ", "Why two?\nAnd not one & one?", "c".repeat(70)];

const dir = mkdtempSync(join(tmpdir(), "quotes-"));
try {
  const files = [
    "packages/shared/src/assistantCitations.ts",
    "packages/contracts/src/assistantCitations.ts",
    "packages/contracts/src/baseSchemas.ts",
  ];
  for (const path of files) {
    mkdirSync(join(dir, path, ".."), { recursive: true });
    const source = read(path).replaceAll('"@t3tools/contracts"', '"../../contracts/src/assistantCitations.ts"');
    writeFileSync(join(dir, path), source);
  }
  for (const name of ["shared", "contracts"]) {
    symlinkSync(join(upstream, `packages/${name}/node_modules`), join(dir, `packages/${name}/node_modules`));
    writeFileSync(join(dir, `packages/${name}/package.json`), '{"type":"module"}');
  }
  const shared = await import(join(dir, "packages/shared/src/assistantCitations.ts"));

  const boundary = (text, at) => (shared.splitsSurrogatePair(text, at) ? at + 1 : at);
  const bytes = (text, units) => Buffer.byteLength(text.slice(0, units), "utf8");
  const selectors = [];
  for (const text of TEXTS) {
    for (const [a, b] of PARTS) {
      const from = boundary(text, Math.min(a, text.length));
      const to = boundary(text, b < 0 ? text.length : Math.min(b, text.length));
      if (to <= from) continue;
      selectors.push({
        text,
        from: bytes(text, from),
        to: bytes(text, to),
        selector: shared.createAssistantTextSelector(text, from, to),
      });
    }
  }
  const links = [];
  for (const [environment, thread, message] of IDS) {
    for (const text of TEXTS) {
      const selector = shared.createAssistantTextSelector(text, 0, text.length);
      for (const comment of COMMENTS) {
        const citation = shared.withAssistantCitationComment(
          { version: 1, environmentId: environment, threadId: thread, messageId: message, ...selector },
          comment,
        );
        links.push({
          environment,
          thread,
          message,
          text,
          comment: citation.comment ?? null,
          link: shared.serializeAssistantCitation(citation),
          label: shared.assistantCitationLabel(citation),
        });
      }
    }
  }
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/quotes.json", import.meta.url), `${JSON.stringify({ selectors, links }, null, 1)}\n`);
  console.log(`${selectors.length} selectors, ${links.length} links`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
