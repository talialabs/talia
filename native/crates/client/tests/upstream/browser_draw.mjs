// Writes expected/browser_draw.json: what the web app's own code makes of an annotation of a page
// (`composerContextRecords.ts`), for made-up ones. Needs `. scripts/upstream-env.sh`, then
// `node browser_draw.mjs`.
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

const dir = mkdtempSync(join(tmpdir(), "browser-draw-"));
try {
  const references = read("packages/shared/src/composerContextReferences.ts");
  const records = read("apps/web/src/lib/composerContextRecords.ts");
  const elements = read("apps/web/src/lib/elementContext.ts");
  const string = read("packages/shared/src/String.ts").replace(/^import .*$/gm, "");
  writeFileSync(join(dir, "string.ts"), string);
  writeFileSync(
    join(dir, "web.ts"),
    [
      'import { graphemeCutIndex, trimCutPrefix } from "./string.ts";',
      "const COMPOSER_CONTEXT_LABEL_MAX_CHARS = 200;",
      "const COMPOSER_CONTEXT_PREVIEW_COMMENT_MAX_CHARS = 8_000;",
      "const COMPOSER_CONTEXT_PAGE_URL_MAX_CHARS = 2_048;",
      "const COMPOSER_CONTEXT_PAGE_TITLE_MAX_CHARS = 2_048;",
      "const COMPOSER_CONTEXT_PREVIEW_ELEMENTS_MAX = 50;",
      "const COMPOSER_CONTEXT_PREVIEW_STYLE_CHANGES_MAX = 200;",
      "const COMPOSER_CONTEXT_SHORT_STRING_MAX_CHARS = 2_048;",
      "const COMPOSER_CONTEXT_ELEMENT_STYLES_MAX_CHARS = 8_000;",
      "const PREVIEW_LABEL_MAX_CHARS = 48;",
      'const TRUNCATION_MARKER = "\\n… truncated …";',
      'const COMPOSER_CONTEXT_HREF_PREFIX = "t3-context://v1/";',
      "const msg = (text) => text;",
      "const mSource = (text) => text;",
      "const toKindScopedComposerContextId = (kind, id) => `${kind}_${id}`;",
      "const normalizeElementContextSelection = (element) => element;",
      "const clampOptionalShortString = (value) => value;",
      one(read("packages/shared/src/assistantCitations.ts"), "splitsSurrogatePair"),
      one(elements, "truncateString"),
      one(references, "sanitizeComposerContextLabel"),
      one(references, "formatComposerContextHref"),
      one(references, "formatComposerContextReference"),
      one(records, "clampContextText"),
      one(elements, "clampPageUrl"),
      one(elements, "clampPageTitle"),
      one(records, "previewAnnotationContextLabel"),
      one(records, "previewAnnotationContextId"),
      one(records, "previewAnnotationTargetSummary"),
      one(records, "previewAnnotationContextRecord"),
    ].join("\n"),
  );
  const web = await import(join(dir, "web.ts"));
  const comments = [
    "",
    "   ",
    "Make this blue",
    "  two\nlines [with] a \\ link ",
    "The heading above the list should sit closer to it, please, and be bold",
    "Zwölf Boxkämpfer jagen Viktor quer über den großen Sylter Deich und zurück",
    "a".repeat(47),
    "a".repeat(48),
    "a".repeat(49),
    `${"a".repeat(45)} 👍🏽 and then some more words`,
    "é".repeat(60),
    "x".repeat(9_000),
  ];
  const cases = [];
  for (const comment of comments) {
    for (const [title, regions, strokes] of [["Beacon", 1, 0], [null, 0, 2], ["  ", 2, 1]]) {
      const annotation = {
        id: "annotation-1",
        pageUrl: "http://localhost:5173/a?b=1",
        pageTitle: title,
        comment,
        elements: [],
        regions: Array.from({ length: regions }, () => ({})),
        strokes: Array.from({ length: strokes }, () => ({})),
        styleChanges: [],
      };
      const record = web.previewAnnotationContextRecord(annotation);
      cases.push({
        comment,
        title,
        regions,
        strokes,
        record,
        link: web.formatComposerContextReference(record),
      });
    }
  }
  // Addresses and titles past their limits.
  const long = {
    id: "annotation-2",
    pageUrl: `http://localhost/${"a".repeat(3_000)}`,
    pageTitle: `${"t".repeat(2_046)}👍👍👍`,
    comment: "",
    elements: [],
    regions: [{}],
    strokes: [],
    styleChanges: [],
  };
  const record = web.previewAnnotationContextRecord(long);
  cases.push({
    comment: "",
    url: long.pageUrl,
    title: long.pageTitle,
    regions: 1,
    strokes: 0,
    record,
    link: web.formatComposerContextReference(record),
  });
  // Selected elements and changes of their looks, as the picker's submission carries them.
  const element = (tag) => ({
    pageUrl: "http://localhost:5173/",
    pageTitle: "Harbour",
    tagName: tag,
    selector: `#${tag}`,
    htmlPreview: `<${tag}></${tag}>`,
    componentName: null,
    source: null,
    styles: "display: block;",
  });
  const changes = [
    { targetId: "element_a_1", selector: "#button", property: "color", previousValue: "rgb(0, 0, 0)", value: "#2563eb" },
    { targetId: "element_a_2", selector: null, property: "gap", previousValue: "", value: "4px" },
    { targetId: "element_a_2", selector: "#a", property: "padding", previousValue: "0px", value: "p".repeat(9_000) },
  ];
  const picked = {
    id: "annotation-3",
    pageUrl: "http://localhost:5173/",
    pageTitle: "Harbour",
    comment: "Bluer",
    elements: [
      { id: "element_a_1", element: element("button") },
      { id: "element_a_2", element: element("a") },
    ],
    regions: [],
    strokes: [],
    styleChanges: changes,
  };
  const rect = { x: 1, y: 2, width: 3, height: 4 };
  mkdirSync(new URL("expected", import.meta.url), { recursive: true });
  writeFileSync(
    new URL("expected/browser_mark.json", import.meta.url),
    `${JSON.stringify(
      {
        sent: {
          view: [800, 600],
          elements: picked.elements.map((one) => ({ ...one, rect })),
          styleChanges: changes,
        },
        record: web.previewAnnotationContextRecord(picked),
      },
      null,
      1,
    )}\n`,
  );
  writeFileSync(new URL("expected/browser_draw.json", import.meta.url), `${JSON.stringify(cases, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
