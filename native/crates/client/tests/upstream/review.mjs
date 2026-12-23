// Writes expected/review.json: what the redesigned web app's own code makes of a comment on lines
// of a diff (`reviewCommentContext.ts`, `diffExcerpt.ts`, `composerContextRecords.ts`), for made-up
// patches. Needs `. scripts/upstream-env.sh`, then `node review.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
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

const pierre = realpathSync(join(process.env.TALIA_UPSTREAM, "apps/web/node_modules/@pierre/diffs"));
const { parsePatchFiles } = await import(join(pierre, "dist/index.js"));

const dir = mkdtempSync(join(tmpdir(), "review-"));
try {
  const put = (name, text) => writeFileSync(join(dir, name), text);
  put("excerpt.ts", read("packages/shared/src/diffExcerpt.ts"));
  const format = read("packages/shared/src/reviewCommentFormat.ts");
  const references = read("packages/shared/src/composerContextReferences.ts");
  const context = read("apps/web/src/reviewCommentContext.ts");
  const records = read("apps/web/src/lib/composerContextRecords.ts");
  put(
    "web.ts",
    [
      'import { diffChangeMarker, findDiffExcerpt, formatDiffExcerpt } from "./excerpt.ts";',
      "const COMPOSER_CONTEXT_LABEL_MAX_CHARS = 200;",
      "const COMPOSER_CONTEXT_REVIEW_TEXT_MAX_CHARS = 16_000;",
      "const COMPOSER_CONTEXT_REVIEW_DIFF_MAX_CHARS = 32_000;",
      "const COMPOSER_CONTEXT_SHORT_STRING_MAX_CHARS = 2_048;",
      "const REVIEW_COMMENT_SECTION_ID_MAX_CHARS = 255;",
      "const REVIEW_COMMENT_FENCE_LANGUAGE_MAX_CHARS = 64;",
      'const REVIEW_COMMENT_TRUNCATION_MARKER = "\\n… truncated …";',
      'const COMPOSER_CONTEXT_HREF_PREFIX = "t3-context://v1/";',
      "const pullRequestContextNumber = () => null;",
      "const isPullRequestSummaryContext = () => false;",
      // Only segments graphemes where a label is over the limit, which none here is.
      one(format, "sliceSurrogateSafe"),
      one(format, "clampReviewCommentText"),
      one(format, "clampReviewCommentSectionId"),
      one(format, "clampReviewCommentShortString"),
      one(format, "clampReviewCommentFenceLanguage"),
      one(references, "sanitizeComposerContextLabel"),
      one(references, "formatComposerContextHref"),
      one(references, "formatComposerContextReference"),
      one(context, "stripTrailingNewline"),
      one(context, "buildDiffReviewLines"),
      one(context, "getDiffReviewSelectionPoint"),
      one(context, "findDiffReviewLineIndex"),
      one(context, "formatDiffReviewRangeLabel"),
      one(context, "buildDiffReviewComment"),
      one(records, "basename"),
      one(records, "diffRangeLabel"),
      one(records, "reviewCommentContextLabel"),
      one(records, "reviewCommentContextRecord").replace(
        "reviewCommentContextId(comment.id)",
        "`review-comment_${comment.id}`",
      ),
    ].join("\n"),
  );
  const pattern = (name) => {
    const found = references.match(new RegExp(`^const ${name}\\b[\\s\\S]*?;\\n`, "m"));
    if (!found) throw new Error(`no ${name}`);
    return found[0];
  };
  put(
    "links.ts",
    [
      'const CONTEXT_PROTOCOL = "t3-context:";',
      pattern("COMPOSER_CONTEXT_HREF_PREFIX"),
      pattern("CONTEXT_KIND_PATTERN"),
      pattern("CONTEXT_ID_PATTERN"),
      pattern("MAX_LINK_LABEL_LENGTH"),
      pattern("CONTEXT_LINK"),
      "const COMPOSER_CONTEXT_LABEL_MAX_CHARS = 200;",
      one(references, "parseComposerContextHref"),
      one(references, "sanitizeComposerContextLabel"),
      // No words here have a code fence, so `codeRanges` is never asked.
      one(references, "collectComposerContextReferences"),
    ].join("\n"),
  );
  const found = await import(join(dir, "links.ts"));
  const web = await import(join(dir, "web.ts"));
  const excerpts = await import(join(dir, "excerpt.ts"));

  const patch = (body) => `diff --git a/src/lamp.rs b/src/lamp.rs\n--- a/src/lamp.rs\n+++ b/src/lamp.rs\n${body}`;
  const PATCHES = {
    mixed: patch(
      "@@ -1,5 +1,6 @@\n fn light() {\n-    off();\n-    wait();\n+    on();\n+    wait_long();\n+    horn();\n }\n \n@@ -20,4 +21,4 @@ impl Lamp {\n a\n-b\n+c\n d\n e\n",
    ),
    added: patch("@@ -0,0 +1,3 @@\n+one\n+two\n+three\n"),
    removed: patch("@@ -1,3 +0,0 @@\n-one\n-two\n-three\n"),
    inserted: patch("@@ -4,0 +5,2 @@\n+x\n+y\n"),
  };
  /** The same as `mixed` after three lines went in above. */
  const MOVED = patch(
    "@@ -1,0 +1,3 @@\n+// one\n+// two\n+// three\n@@ -1,5 +4,6 @@\n fn light() {\n-    off();\n-    wait();\n+    on();\n+    wait_long();\n+    horn();\n }\n \n",
  );

  const file = (text) => parsePatchFiles(text)[0].files[0];
  const hunks = (parsed) =>
    parsed.hunks.map((hunk) => {
      const lines = [];
      for (const part of hunk.hunkContent) {
        const take = (change, from, start, count) => {
          for (let at = 0; at < count; at += 1) lines.push([change, from[start + at].replace(/\r?\n$/, "")]);
        };
        if (part.type === "context") take(" ", parsed.additionLines, part.additionLineIndex, part.lines);
        else {
          take("-", parsed.deletionLines, part.deletionLineIndex, part.deletions);
          take("+", parsed.additionLines, part.additionLineIndex, part.additions);
        }
      }
      return [hunk.deletionStart, hunk.deletionCount, hunk.additionStart, hunk.additionCount, lines];
    });
  const side = (spot) => (spot[0] === "-" ? "deletions" : "additions");
  const comment = (parsed, from, to, text = "Why?") =>
    web.buildDiffReviewComment({
      id: "c1",
      sectionId: "unstaged",
      sectionTitle: "Working tree",
      filePath: "src/lamp.rs",
      fileDiff: parsed,
      range: { start: from[1], side: side(from), end: to[1], endSide: side(to) },
      text,
    });

  const cases = [];
  for (const [name, text] of Object.entries(PATCHES)) {
    const parsed = file(text);
    const spots = [];
    for (const [, , , , lines] of hunks(parsed)) spots.push(...lines.map(() => null));
    // Every line by the number the web would select it by.
    const rows = [];
    for (const [oldStart, oldCount, newStart, newCount, lines] of hunks(parsed)) {
      let old = oldStart + (oldCount === 0 ? 1 : 0);
      let now = newStart + (newCount === 0 ? 1 : 0);
      for (const [change] of lines) {
        rows.push(change === "-" ? ["-", old] : ["+", now]);
        if (change !== "+") old += 1;
        if (change !== "-") now += 1;
      }
    }
    for (let start = 0; start < rows.length; start += 1) {
      for (let end = 0; end < rows.length; end += 1) {
        if (end !== start && (start * 7 + end) % 3 !== 0 && end !== rows.length - 1) continue;
        const built = comment(parsed, rows[start], rows[end]);
        const record = web.reviewCommentContextRecord(built);
        cases.push({
          patch: name,
          from: rows[start],
          to: rows[end],
          record,
          link: web.formatComposerContextReference({ ...record, contextId: record.contextId }),
        });
      }
    }
  }

  const moved = [];
  const before = file(PATCHES.mixed);
  const after = file(MOVED);
  for (const [from, to] of [
    [["+", 2], ["+", 4]],
    [["-", 2], ["+", 2]],
    [["+", 1], ["+", 1]],
    [["-", 21], ["+", 22]],
  ]) {
    const built = comment(before, from, to);
    const rows = [];
    for (const [, , , , lines] of hunks(after)) rows.push(...lines.map(([change, content]) => ({ change: change === "+" ? "add" : change === "-" ? "delete" : "context", content })));
    const found = excerpts.findDiffExcerpt(rows, built.diff, built.startIndex);
    moved.push({ diff: built.diff, near: built.startIndex, found: found && [found.startIndex, found.endIndex] });
  }

  const href = "t3-context://v1/review-comment/review-comment_c1";
  const words = [
    `Look at [lamp.rs L2 to L4](${href}) please`,
    `[a](${href}) [b](t3-context://v1/terminal/t-1)`,
    `![shot.png](t3-context://v1/image/i_1) and ünï [ö](${href})`,
    `[[inner](${href}) [](${href}) [  two   words  ](${href})`,
    `[bad](t3-context://v1/Review/x) [bad](t3-context://v1/review-comment/a.b)`,
    `[bad](t3-context://v1/review-comment) [bad](t3-context://v1/a/b/c) [bad](${href} x)`,
    `[broken](${href}`,
    `[over\ntwo](${href}) words](${href})`,
    "no link at all",
  ];
  const links = words.map((text) => ({
    words: text,
    links: found.collectComposerContextReferences(text).map((one) => [one.source, one.label]),
  }));

  const inputs = Object.fromEntries(
    Object.entries({ ...PATCHES, moved: MOVED }).map(([name, text]) => [name, hunks(file(text))]),
  );
  const rows = (list) => list.map((row) => JSON.stringify(row)).join(",\n");
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(
    new URL("expected/review.json", import.meta.url),
    `{"patches":${JSON.stringify(inputs)},\n"cases":[\n${rows(cases)}\n],\n"moved":[\n${rows(moved)}\n],\n"links":[\n${rows(links)}\n]}\n`,
  );
  console.log(`${cases.length} cases, ${moved.length} moved, ${links.length} links`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
