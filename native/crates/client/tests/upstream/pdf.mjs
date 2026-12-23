// Writes expected/pdf.json: what the redesigned web app's own code makes of a PDF's pages
// (`pdfLayout.ts`: where they are at a zoom, and what a search finds in their text runs), for
// made-up pages and runs. Needs `. scripts/upstream-env.sh`, then `node pdf.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:apps/web/src/components/files/pdfLayout.ts`],
  { encoding: "utf8" },
);
const folder = mkdtempSync(join(tmpdir(), "pdf-"));
const file = join(folder, "pdfLayout.ts");
writeFileSync(file, source);
const web = await import(pathToFileURL(file));
rmSync(folder, { recursive: true });

const RATIOS = [
  [1.294],
  [1.294, 1.294, 0.75, 1.414, 1.294],
  Array.from({ length: 40 }, (_, i) => (i % 3 === 0 ? 0.5 : 1.5)),
];

const layout = [];
for (const ratios of RATIOS)
  for (const [viewport, natural] of [
    [640, 612],
    [20, 612],
    [1000, 300],
  ])
    for (const zoom of [null, 0.25, 1, 2.5]) {
      const { scale, width } = web.pdfPageWidth(viewport, natural, zoom);
      const offsets = web.pdfPageOffsets(ratios, width);
      const tops = [0, 1, width, offsets[1] - 17, offsets[1] - 16, offsets.at(-1) / 2, offsets.at(-1)];
      layout.push({
        ratios,
        viewport,
        natural,
        zoom,
        scale,
        width,
        offsets,
        at: tops.map((top) => ({
          top,
          current: web.currentPdfPage(offsets, ratios.length, top),
          shown: web.visiblePdfPages(ratios, offsets, top, 700).map((page) => page.index),
          resized: web.pdfResizedScrollTop(ratios, { top, width }, width * 1.5),
        })),
        scrollTops: ratios.map((_, index) => web.pdfPageScrollTop(offsets, index)),
      });
    }

const zooms = [0.25, 0.3, 0.5, 0.987, 1, 1.01, 2.9, 3].map((scale) => ({
  scale,
  out: web.stepPdfZoom(scale, -1),
  in: web.stepPdfZoom(scale, 1),
}));

// Text runs of a page, as pdf.js gives them: a run ends a line with "\n".
const PAGES = [
  ["The lamp is lit.\n", "A LAMP stays on.\n"],
  ["Lam", "p oil and la", "mp wick"],
  ["The stan-\n", "dard lamp-\n", "shade - here-\n", "after\n"],
  ["A dash -\n", "then more --\n", "and 1-\n", "2 done"],
  ["\u201cQuoted\u201d and \u2018single\u2019 \u2010 words\u2011here\n"],
  ["\u00bc cup, \u00bd cup, \u00be cup; 10\u00b2 is not 102\n"],
  ["\ufb01re\ufb02y \uff21\uff42\uff43\uff11\uff12\n"],
  ["Cafe", "\u0301 au lait\n", "na", "i\u0308ve"],
  ["\u0130stanbul and \u0399\u0308\u03a3\u039f\u03a3\n"],
  ["\u039f\u0394\u039f\u03a3 \u03bf\u03b4\u03bf\u03c2 \u03c3"],
  ["\u706f\u706b\n", "\u660e\u308b\u3044\n", "\u3005\n\u30f3 end"],
  ["\u706f \n", "\u706b"],
  ["a", "", "\u0301", "\u0323", "b"],
  ["I", "\u0307", "s it"],
  ["one\ttwo\u00a0three   four\n\nfive"],
  ["\ud835\udc00 math \ud83d\ude00 face"],
  [],
  [""],
];
const QUERIES = [
  "lamp", "LAMP", "lamp oil", "lit. a lamp", "standard", "stan-dard", "lampshade", "lamp-shade",
  "hereafter", "here-after", "- then", "--and", "1-2", "\"quoted\"", "'single' - words-here", "1/4", "3/4 cup",
  "102", "10\u00b2", "firefly", "abc12", "caf\u00e9", "cafe", "na\u00efve", "naive", "istanbul",
  "\u03b9\u0308\u03c3\u03bf\u03c3", "\u03bf\u03b4\u03bf\u03c3", "\u03bf\u03b4\u03bf\u03c2", "\u706f\u706b\u660e\u308b\u3044",
  "\u3044\u3005\u30f3", "\u706f \u706b", "a\u0301\u0323b", "\u1ea1\u0301b", "is it", "two three four five",
  "\ud835\udc00", "math \ud83d\ude00", "", "   ", "no such thing",
];

const find = [];
for (const runs of PAGES) {
  const items = runs.map((str) =>
    str.endsWith("\n") ? { str: str.slice(0, -1), hasEOL: true } : { str, hasEOL: false },
  );
  const text = web.pdfPageText([{ type: "beginMarkedContent" }, ...items]);
  find.push({
    runs,
    text,
    queries: QUERIES.map((query) => ({
      query,
      includes: web.pdfFindIncludes(text, query),
      runs: web.pdfFindMatchRuns(runs, query).flatMap((hit, index) => (hit ? [index] : [])),
    })).filter((one) => one.includes || one.runs.length > 0),
  });
}

mkdirSync(new URL("expected", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/pdf.json", import.meta.url),
  `${JSON.stringify({ zooms, layout, queries: QUERIES, find })}\n`,
);
console.log(`${layout.length} layouts, ${find.length} pages of text, ${QUERIES.length} searches`);
