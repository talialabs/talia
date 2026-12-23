// Writes expected/browser_picked.json: what upstream's own code makes of what a page tells of a
// picked element: the asset tokens cut as its picker does (`PickPreload.ts`,
// `PreviewAssetUrl.ts`), then `normalizeElementContextSelection` of `elementContext.ts`, on
// made-up pages. Needs `. scripts/upstream-env.sh`, then `node browser_picked.mjs`.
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
/** The line that declares the named constant. */
const constant = (source, name) => {
  const found = source.match(new RegExp(`^(export )?const ${name} = .*;$`, "m"));
  if (!found) throw new Error(`no ${name}`);
  return found[0];
};

const dir = mkdtempSync(join(tmpdir(), "browser-picked-"));
try {
  const elements = read("apps/web/src/lib/elementContext.ts");
  const contracts = read("packages/contracts/src/composerContext.ts");
  writeFileSync(join(dir, "asset.ts"), read("apps/desktop/src/preview/PreviewAssetUrl.ts"));
  writeFileSync(
    join(dir, "web.ts"),
    [
      ...["PAGE_URL", "PAGE_TITLE", "SHORT_STRING", "TAG_NAME"].map((name) =>
        constant(contracts, `COMPOSER_CONTEXT_${name}_MAX_CHARS`),
      ),
      constant(elements, "ELEMENT_CONTEXT_HTML_PREVIEW_LIMIT"),
      constant(elements, "ELEMENT_CONTEXT_STYLES_LIMIT"),
      one(read("packages/shared/src/assistantCitations.ts"), "splitsSurrogatePair"),
      ...[
        "truncateString",
        "clampPageUrl",
        "clampPageTitle",
        "clampOptionalShortString",
        "normalizeNonNegativeInt",
        "normalizeText",
        "normalizeElementContextSelection",
      ].map((name) => one(elements, name)),
    ].join("\n"),
  );
  const { withoutPreviewAssetToken } = await import(join(dir, "asset.ts"));
  const web = await import(join(dir, "web.ts"));

  const token = `eyJ-made_up.${"s".repeat(43)}`;
  const origin = "http://localhost:5173";
  const escaped = (text) => text.replace(/[^\w-]/g, "\\$&");
  const page = {
    pageUrl: `${origin}/`,
    pageTitle: "Harbour",
    tagName: "BUTTON",
    selector: "#go",
    htmlPreview: "<button>Go</button>",
    styles: "display: block;",
  };
  const frame = { functionName: " Go ", fileName: "/src/Go.tsx", lineNumber: 7, columnNumber: -1 };
  const inputs = [
    page,
    { ...page, pageUrl: "  ", tagName: "a" },
    { ...page, tagName: "  " },
    { ...page, pageTitle: null, selector: "   ", htmlPreview: "\r\n\r\n<p>\r\nx</p>\n\n", styles: "" },
    // Over-long text whose cut falls inside an emoji.
    {
      ...page,
      pageUrl: `${origin}/${"a".repeat(2_046 - origin.length - 1)}👍👍`,
      pageTitle: `${"t".repeat(2_046)}👍👍`,
      tagName: `${"x".repeat(253)}👍👍`,
      selector: `${"s".repeat(2_046)}👍👍`,
      htmlPreview: `${"h".repeat(3_998)}👍👍`,
      styles: `${"c".repeat(3_998)}👍👍`,
    },
    // A page that is an opened file, its address wherever a page repeats it.
    {
      ...page,
      pageUrl: `${origin}/api/assets/${token}/page.html`,
      selector: `#${escaped(`${origin}/api/assets/${token}/x`)}`,
      htmlPreview: [
        `<img src="/api/assets/${token}/a.png">`,
        `<a href="${origin}/api/assets/${token}">b</a>`,
        `<a href="//localhost:5173/API/Assets/${token}/c">c</a>`,
        `<a href="https://elsewhere.test/api/assets/${token}/d">d</a>`,
        `<a href="/x/api/assets/${token}/e">e</a>`,
        `<a href="/read#${encodeURIComponent(`/api/assets/${token}/f`)}">f</a>`,
        `<a href="/api/assets/logo.png">g</a>`,
      ].join("\n"),
      styles: `background: url(/api/assets/${token}/a.png);`,
      source: { ...frame, fileName: `${origin}/api/assets/${token}/app.js` },
    },
    { ...page, componentName: "  GoButton ", source: frame },
    { ...page, componentName: "", source: { functionName: null, fileName: null, lineNumber: 1.5, columnNumber: 0 } },
  ];
  const cases = inputs.map((input) => {
    const at = new URL(input.pageUrl.trim() || origin).origin;
    const cut = (text) => withoutPreviewAssetToken(text, at);
    const raw = {
      ...input,
      pageUrl: cut(input.pageUrl),
      selector: cut(input.selector),
      htmlPreview: cut(input.htmlPreview),
      styles: cut(input.styles),
      componentName: input.componentName ?? null,
      source: input.source ? { ...input.source, fileName: input.source.fileName && cut(input.source.fileName) } : null,
      stack: [],
    };
    return { input, element: web.normalizeElementContextSelection(raw) };
  });
  mkdirSync(new URL("expected", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/browser_picked.json", import.meta.url), `${JSON.stringify(cases, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
