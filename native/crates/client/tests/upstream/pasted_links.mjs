// Writes expected/pasted_links.json: what the web app's own code makes of a clipboard with
// formatted text: the text it writes into the composer (`restorePastedMarkdownLinks`, with the bare
// link measured by remark-gfm, as the app registers it) and what it does with a picture beside it.
// Needs `. scripts/upstream-env.sh`, then `node pasted_links.mjs`.
import { mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

// The web app's sources import each other without the ending. Its picture compression needs a
// browser and says only whether a file is HEIC, which the pictures here are not.
const heic = "data:text/javascript,export const isHeicImageFile = () => false;";
registerHooks({
  resolve(specifier, context, next) {
    if (specifier.endsWith("/imageCompression")) return { url: heic, shortCircuit: true };
    if (!specifier.startsWith(".")) return next(specifier, context);
    for (const ending of ["", ".ts", ".tsx", "/index.ts"]) {
      try {
        return next(specifier + ending, context);
      } catch {}
    }
    return next(specifier, context);
  },
});
const upstream = process.env.TALIA_UPSTREAM;
const store = join(upstream, "node_modules/.pnpm");
const from = async (name, entry) => {
  const folder = readdirSync(store).find((one) => one.startsWith(`${name}@`));
  return import(pathToFileURL(join(store, folder, "node_modules", name, entry)).href);
};
const { JSDOM } = (await from("jsdom", "lib/api.js")).default;
const { window } = new JSDOM("");
for (const name of ["document", "Node", "Text", "Element", "HTMLElement", "SVGElement", "NodeFilter", "DOMParser"]) {
  globalThis[name] = window[name];
}
const { unified } = await from("unified", "index.js");
const parse = (await from("remark-parse", "lib/index.js")).default;
const gfm = (await from("remark-gfm", "lib/index.js")).default;
const source = (path) => import(pathToFileURL(join(upstream, path)).href);
const clipboard = await source("packages/shared/src/markdownClipboard.ts");
const attached = await source("apps/web/src/components/chat/composerAttachmentFiles.ts");

const markdown = unified().use(parse).use(gfm);
clipboard.setBareLinkMeasure((text) => {
  const first = markdown.parse(text).children[0]?.children?.[0];
  return first?.type === "link" ? first.position.end.offset : undefined;
});

const link = (href, words) => `<a href="${href}">${words}</a>`;
const manual = link("https://example.com/manual", "the manual");
const docs = link("https://example.com/docs", "Docs");
const site = link("https://example.com/site", "Site");

// [plain text, HTML]
const LINKS = [
  // The finding.
  ["see the manual now", `see ${manual} now`],
  ["see the manual now", `<meta charset='utf-8'><html><body><!--StartFragment--><p>see ${manual} now</p><!--EndFragment--></body></html>`],
  ["see the manual now", `<p>see <A HREF='HTTPS://Example.COM/manual'>the manual</A> now</p>`],
  // The web app's own cases.
  ["Guide: Guide, Guide.", `<p>Guide: ${link("https://example.com/start", "Guide")}, ${link("https://example.com/end", "Guide")}.</p>`],
  ["First line\n\nRead [the guide] & notes", `<p>First line</p><p>Read ${link("https://example.com/guide(part)?a=1&amp;b=2", "[the guide]")} &amp; notes</p>`],
  ["const value = Foo.bar;", `<pre><code>const value = ${link("https://example.com/Foo", "Foo")}.bar;</code></pre>`],
  ["call Foo now", `<p>call <code>${link("https://example.com/Foo", "Foo")}</code> now</p>`],
  ["Email Jane today", `<p>${link("mailto:Jane Doe <jane@example.com>", "Email Jane")} today</p>`],
  ["See https://example.com/api/?view=full", `<p>See ${link("https://example.com/api/", "https://example.com/api/")}?view=full</p>`],
  ["See https://example.com/api.", `<p>See ${link("https://example.com/api", "https://example.com/api")}.</p>`],
  ["(https://example.com/api)", `<p>(${link("https://example.com/api", "https://example.com/api")})</p>`],
  ["https://example.com/api/x", `<p>${link("https://example.com/api", "https://example.com/api")}/x</p>`],
  ["https://example.com/a&amp; b", `<p>${link("https://example.com/a", "https://example.com/a")}&amp;amp; b</p>`],
  ["https://example.com/ and https://example.com", `<p>${link("https://example.com", "https://example.com/")} and ${link("https://example.com/", "https://example.com")}</p>`],
  ["1. Docs\n2. Site", `<ol><li>${docs}</li><li>${site}</li></ol>`],
  ["• Docs\n• Site", `<ul><li>${docs}</li><li>${site}</li></ul>`],
  ["10) Docs\n- and Site", `<ol><li>${docs}<li>and ${site}</ol>`],
  ["- Docs - Site", `<ul><li>${docs} - ${site}</li></ul>`],
  // What is no link.
  ["run this now", `<p>${link("javascript:alert(1)", "run this")} now</p>`],
  ["run this now", `<p>${link(" JavaScript:alert(1)", "run this")} now</p>`],
  ["run this now", `<p>${link("java&#x09;script:alert(1)", "run this")} now</p>`],
  ["run this now", `<p>${link("data:text/html,hi", "run this")} now</p>`],
  ["open the file", `<p>open ${link("file:///etc/hosts", "the file")}</p>`],
  ["open the page", `<p>open ${link("/docs/page", "the page")}</p>`],
  ["open the part", `<p>open ${link("#part", "the part")}</p>`],
  ["open the page", `<p>open ${link("http://", "the page")}</p>`],
  ["open the page", `<p>open ${link("  http://example.com/x y  ", "the page")}</p>`],
  // Code editors, a terminal, and talia's own copies: no link, so the plain text.
  ["fn main() {}", `<div style="font-family: monospace"><div><span style="color:#569cd6">fn</span> main() {}</div></div>`],
  ["$ cargo build\n   Compiling", `<pre>$ cargo build\n   Compiling</pre>`],
  ["see [the manual](https://example.com/manual) now", `<p>see ${manual} now</p>`],
  ["**bold** words", `<p><b>bold</b> words</p>`],
  // Hidden parts.
  ["see the manual now", `<p>see <span hidden>not</span><span style="display: none !important">this</span> ${manual}<style>p { color: red }</style><script>hidden()</script> now</p>`],
  ["see the manual now", `<p style="visibility:hidden">gone <span style="visibility: visible">see ${manual}</span></p><p>now</p>`],
  ["see the manual now", `<p>see <span style="visibility:collapse">x</span>${manual} now</p>`],
  ["see the manual now", `<p>see <b style="display:none">x</b><i style="color: red; display: block">${manual}</i> now</p>`],
  ["see the manual now", `<p>see <template>${manual}</template>${manual} now</p>`],
  // The two must say the same words.
  ["see the manual", `<p>see ${manual} now</p>`],
  ["see the manual now and more", `<p>see ${manual} now</p>`],
  ["see the handbook now", `<p>see ${manual} now</p>`],
  // What a `!` or a `\` before a link would do.
  ["wow!the manual", `<p>wow!${manual}</p>`],
  ["a\\the manual", `<p>a\\${manual}</p>`],
  ["a\\\\!the manual", `<p>a\\\\!${manual}</p>`],
  ["a\\\\the manual", `<p>a\\\\${manual}</p>`],
  // Words that would read as Markdown.
  ["**bold** _it_ a_b `x` <tag> &amp; $5 end]", link("https://example.com/m", "**bold** _it_ a_b `x` &lt;tag> &amp;amp; $5 end]")],
  ["the $x$ formula", link("https://example.com/m", "the $x$ formula")],
  ["C:\\Users\\me\\[a]", link("https://example.com/c", "C:\\Users\\me\\[a]")],
  ["two\nlines of a link", `<p>${link("https://example.com/two", "two<br>lines of a link")}</p>`],
  ["  padded  \n\n  words  ", link("https://example.com/pad", "  padded<br><br>words  ")],
  // Characters.
  ["caf\u00e9 \u2014 the\u00a0manual \u{1F600}", `<p>caf&eacute; &mdash; ${link("https://example.com/m", "the&nbsp;manual")} &#x1F600;</p>`],
  ["it\u2019s \u201chere\u201d\u2026", `<p>it&rsquo;s ${link("https://example.com/h", "&#8220;here&#148;")}&hellip;</p>`],
  ["a & b < c the manual", `<p>a &amp b &lt c ${manual}</p>`],
  ["see \u4f8b\u3048 now", `<p>see ${link("https://\u4f8b\u3048.example/\u8def", "\u4f8b\u3048")} now</p>`],
  // Links with nothing to show, and markup that is not closed.
  ["see now", `<p>see ${link("https://example.com/x", '<img src="https://example.com/p.png">')}now</p>`],
  ["see the manual now", `<div><p>see ${manual}<p>now`],
  ["see the manual now", `<p>see <a href=https://example.com/manual>the <a href="https://example.com/b">manual</a> now</p>`],
  ["see the manual now", `<table><tr><td>see <a href="https://example.com/manual">the manual<td>now</td></tr></table>`],
  ["see the manual now", `<p>see <a title="a > b" href="https://example.com/manual" href="https://example.com/no">the manual</a><!-- ${manual} --> now</p>`],
];

const image = () => new File([new Uint8Array([1])], "image.png", { type: "image/png" });
const img = '<img src="https://example.com/p.png">';
// [plain text, HTML]: the clipboard also holds a picture.
const PICTURES = [
  ["", ""],
  ["", `<p>${img}</p>`],
  ["\n\n", ""],
  ["https://example.com/p.png", img],
  ["https://example.com/p.png", `<meta charset="utf-8"><html><body><!--StartFragment-->${img}<!--EndFragment--></body></html>`],
  ["look at this", `<p>look at this ${img}</p>`],
  ["look at this", `<p>look at this</p>`],
  ["look at this", ""],
  ["look at this", `<div><title>x</title><style>a{}</style>${img}</div>`],
  ["x", `<html><head><title>x</title></head><body>${img}</body></html>`],
];

const links = LINKS.map(([plain, html]) => ({
  plain,
  html,
  text: clipboard.restorePastedMarkdownLinks(plain, html),
}));
const pictures = PICTURES.map(([plain, html]) => {
  const content = attached.clipboardHtmlImageContent(html);
  const files = [image()];
  const instead = attached.shouldHandleComposerAttachmentPaste({ files, plainText: plain, htmlIsOnlyImage: content === "only-image" });
  const beside = attached.imagesToAttachBesidePastedText({ files, plainText: plain, htmlHasImageAndText: content === "image-and-text" });
  return { plain, html, role: instead ? "instead" : beside.length > 0 ? "beside" : "left" };
});

mkdirSync(join(import.meta.dirname, "expected"), { recursive: true });
writeFileSync(join(import.meta.dirname, "expected/pasted_links.json"), `${JSON.stringify({ links, pictures }, null, 1)}\n`);
console.log(`${links.length} link cases (${links.filter((one) => one.text !== one.plain).length} rewritten), ${pictures.length} picture cases`);
