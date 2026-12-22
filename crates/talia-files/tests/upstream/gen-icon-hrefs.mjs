// Writes ../../src/favicon/hrefs.json: what upstream's parser reads from pages
// and route files, handwritten ones and many assembled from their pieces.
// Run under upstream's Node with TALIA_UPSTREAM set.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const server = join(process.env.TALIA_UPSTREAM, "apps/server");
const require = createRequire(join(server, "package.json"));
const source = readFileSync(join(server, "src/project/ProjectFaviconResolver.ts"), "utf8");

// The parser is not exported: its part of the module is run on its own.
const from = source.indexOf("// A quote opens a value only");
const to = source.indexOf("export const optionOnNotFound");
const tables = source.slice(
  source.indexOf("const HTML_C1_REPLACEMENTS") - 120,
  source.indexOf("export class ProjectFaviconResolutionError"),
);
let body = source.slice(from, to);
body = body.replace(/export class ProjectFaviconResolutionError[\s\S]*?(?=export function decodeHtmlAttribute)/, "");
if (!body.includes("const HTML_C1_REPLACEMENTS")) body = tables + body;
const imports = ["character-entities", "character-entities-legacy"]
  .map((name, index) => {
    const binding = index ? "characterEntitiesLegacy" : "characterEntities";
    return `import { ${binding} } from ${JSON.stringify(pathToFileURL(require.resolve(name)).href)};`;
  })
  .join("\n");
const scratch = mkdtempSync(join(tmpdir(), "talia-hrefs-"));
const file = join(scratch, "parser.ts");
writeFileSync(file, `${imports}\n${body}\nexport { extractIconHrefs };\n`);
const { extractIconHrefs } = await import(pathToFileURL(file).href);
rmSync(scratch, { recursive: true });

const written = [
  '<link rel="icon" href="/a.png">',
  "<LINK REL=ICON HREF=a.png >",
  '<link href="a.png" rel="shortcut icon"/>',
  '<link rel="apple-touch-icon" href="a.png">',
  '<link rel="icon" rel="x" href="a.png" href="b.png">',
  '<link rel="x" rel="icon" href="a.png">',
  '<linked rel="icon" href="a.png">',
  '<link rel="icon" href="a>b.png?x#y">',
  '<link data-x="<>" rel="icon" href="a.png">',
  '<link title=a<b rel="icon" href="a.png">',
  '<!-- <link rel="icon" href="no.png"> --><link rel="icon" href="yes.png">',
  '<!--><link rel="icon" href="a.png">',
  '<!---><link rel="icon" href="a.png">',
  '<!-- --!><link rel="icon" href="a.png">',
  '<!-- <link rel="icon" href="a.png">',
  '<link rel="icon" href="&amp;&ampx&copy;&copy=&notanentity;&AElig.png">',
  '<link rel="ic&#111;n" href="&#x80;&#0;&#xD800;&#1114112;&#99999999999;&#65;.png">',
  '<link rel="icon" href={logo}>',
  '<link rel="icon" href="{logo}">',
  '<link rel="icon" href="">',
  '<link rel="icon" href="?v=1">',
  '<link rel=icon href=a.png/>',
  'const links = [{ rel: "icon", href: "/a.svg" }];',
  "{ 'rel': 'shortcut icon', 'href': 'a.ico' }",
  '{ href: "/a.svg", type: "image/svg+xml", rel: "icon" }',
  '{ rel: "icon", sizes: "any" }, { href: "no.png" }',
  '{ rel: "icon", href: "a\\"b\\\\c.png?x" }',
  "{ rel: 'icon', href: 'a\\'b\\nc.png' }",
  '{ /* rel: "icon", href: "no.png" */ }',
  '// { rel: "icon", href: "no.png" }\n{ rel: "icon", href: "yes.png" }',
  'const a = "//"; const b = { rel: "icon", href: "a.png" };',
  'const a = /[/]*/; const b = { rel: "icon", href: "a.png" };',
  'const a = x / y; // { rel: "icon", href: "no.png" }',
  'if (x) /\\/*/.test(y); const b = { rel: "icon", href: "a.png" };',
  'const a = `${"`"} //`; const b = { rel: "icon", href: "a.png" };',
  'return <p>it\'s // not a comment <link rel="icon" href="a.png" /></p>;',
  'return <>{/* <link rel="icon" href="no.png" /> */}<link rel="icon" href="yes.png" /></>;',
  'const f = <T,>(x: T) => x; // <link rel="icon" href="no.png">',
  'const f = <T extends object>(x: T) => x; // <link rel="icon" href="no.png">',
  'a.return / 2; // <link rel="icon" href="no.png">',
  '<link rel="icon" href="a b.png">\n<link rel="icon" href="%2e%2e/c.png">',
  'xrel: "icon", href: "a.png"',
  '*/rel:"icon",*/href:"a.png"',
  '{rel\u00a0:\u2003"icon",\ufeffhref\n:"a.png"}',
];

const pieces = [
  "<link", " ", " rel", "=", '"', "'", "icon", "shortcut ", " href", "/a.png", "b.svg", ">", "/>",
  "<", "</", "div", "<>", "</>", "{", "}", "(", ")", "[", "]", "/", "//", "/*", "*/", "`", "${",
  "\\", "\n", "<!--", "-->", "--!>", "!", "-", "?", "#", "&", "amp", ";", "#x41", ":", ",", "rel",
  "href", ": ", "return ", "if ", "a", "T", " extends ", ".", "x",
  '<link rel="icon" href="c.png">', 'rel: "icon", ', 'href: "d.png"', "/* ", " */", "</p>", "<p>",
];
let seed = 7;
const random = (limit) => {
  seed = (seed * 48271) % 2147483647;
  return seed % limit;
};
const assembled = [];
for (let count = 0; assembled.length < 1200 && count < 400_000; count++) {
  const text = Array.from({ length: 3 + random(40) }, () => pieces[random(pieces.length)]).join("");
  const html = random(3) === 0;
  const hrefs = [...extractIconHrefs(text, html)];
  // Mostly the ones that find something, or hold what could hide it.
  if (hrefs.length || (random(40) === 0 && text.includes("c.png"))) assembled.push([text, html, hrefs]);
}

const cases = written.flatMap((text) => [false, true].map((html) => [text, html, [...extractIconHrefs(text, html)]]));
const lines = [...cases, ...assembled].map((entry) => JSON.stringify(entry));
writeFileSync(new URL("../../src/favicon/hrefs.json", import.meta.url), `[\n${lines.join(",\n")}\n]\n`);
console.log(`${cases.length} written, ${assembled.length} assembled, ${assembled.filter((c) => c[2].length).length} with an icon`);
