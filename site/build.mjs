// Makes site/public from site/src. Needs only Node: `node site/build.mjs`.
// The font gets a hash of its content in the name, so it can be cached for ever. The style and the script stand in the pages:
// one answer from the server is enough for the first picture. _headers allows exactly these by their hash.
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { extname, basename, join } from "node:path";

const here = import.meta.dirname;
const src = join(here, "src");
const out = join(here, "public");
const logo = join(here, "../docs/design/logo");
const read = (file) => readFileSync(join(src, file), "utf8");

for (const made of ["a", "app"]) rmSync(join(out, made), { recursive: true, force: true });
mkdirSync(join(out, "a"), { recursive: true });

const names = {};
const SMALL = { wide: 1600, narrow: 1200 }; // as in close-ups
// How the picture rises into the cut: 1-(1-s)² with s = 3n²-2n³, as points between which the browser goes straight
names.rise = Array.from({ length: 33 }, (_, i) => { const n = i / 32, s = n * n * (3 - 2 * n); return +(1 - (1 - s) ** 2).toFixed(4); }).join(", ");
// {{picture name: what it shows}}: name-light.webp and -dark, and on narrow screens name-narrow-…, with their sizes
const picture = (name, alt) => {
  if (/["<]/.test(alt)) throw new Error(`the words for ${name} have a mark that ends them`);
  const size = (file) => {
    const data = readFileSync(join(src, "app", `${file}.webp`));
    if (data.toString("latin1", 12, 16) !== "VP8 ") throw new Error(`${file}.webp: its size is written another way`);
    return `width="${data.readUInt16LE(26) & 0x3fff}" height="${data.readUInt16LE(28) & 0x3fff}"`;
  };
  // Each also in a smaller size: a picture takes 4 bytes for each of its pixels once it is unpacked, which slow phones feel.
  const from = (file) => `srcset="/app/${file}-small.webp ${SMALL[file.includes("narrow") ? "narrow" : "wide"]}w, /app/${file}.webp ${size(file).match(/\d+/)[0]}w" sizes="93.2vw" ${size(file)}`;
  return `<picture><source media="(max-width: 899px) and (prefers-color-scheme: dark)" ${from(`${name}-narrow-dark`)}><source media="(max-width: 899px)" ${from(`${name}-narrow-light`)}><source media="(prefers-color-scheme: dark)" ${from(`${name}-dark`)}><img src="/app/${name}-light.webp" ${from(`${name}-light`)} loading="lazy" decoding="async" alt="${alt}"></picture>`;
};
const fill = (text) => {
  const filled = text.replace(/\{\{picture ([\w-]+): (.*?)\}\}/g, (_, name, alt) => picture(name, alt)).replace(/\{\{([\w.-]+)\}\}/g, (_, key) => {
    if (!(key in names)) throw new Error(`nothing to put in for {{${key}}}`);
    return names[key];
  });
  if (filled.includes("{{")) throw new Error(`not put in: ${filled.slice(filled.indexOf("{{")).slice(0, 60)}`);
  return filled;
};
const add = (file, content = readFileSync(join(src, file))) => {
  const end = extname(file);
  const hash = createHash("sha256").update(content).digest("hex").slice(0, 10);
  names[file] = `/a/${basename(file, end)}.${hash}${end}`;
  writeFileSync(join(out, names[file]), content);
};

add("archivo.woff2");
// Under one name each: the worker puts the newest version's light and dark in their place. The others are close-ups.
mkdirSync(join(out, "app"), { recursive: true });
for (const file of readdirSync(join(src, "app"))) copyFileSync(join(src, "app", file), join(out, "app", file));
// Without the comments and the space at the start of lines. It does not know strings: no /* in one in the style, no line of one
// that begins with // in the script.
const inside = (tag, text, attributes = "") => {
  if (text.includes(`</${tag}`)) throw new Error(`${tag}: ends too early`);
  return { html: `<${tag}${attributes}>${text}</${tag}>`, hash: `'sha256-${createHash("sha256").update(text).digest("base64")}'` };
};
const style = inside("style", fill(read("style.css")).replace(/\/\*[\s\S]*?\*\//g, "").replace(/\n\s*/g, "\n").trim());
const script = inside("script", read("page.js").replace(/^\s*\/\/.*\n/gm, "").replace(/\n\s*/g, "\n").trim());
// The browser may fetch a page of this site when somebody points at its link, before the click. Not the downloads.
const ahead = inside("script", JSON.stringify({ prefetch: [{ where: { and: [{ href_matches: "/*" }, { not: { href_matches: "/download/*" } }] }, eagerness: "moderate" }] }), ' type="speculationrules"');
Object.assign(names, { style: style.html, script: script.html, ahead: ahead.html, styles: style.hash, scripts: `${script.hash} ${ahead.hash}` });
copyFileSync(join(src, "archivo-LICENSE.txt"), join(out, "a/archivo-LICENSE.txt"));

// The shapes, taken from the drawings of the logo
const paths = (file) => [...readFileSync(join(logo, file), "utf8").matchAll(/ d="([^"]+)"/g)].map((m) => m[1]);
const [closed] = paths("mark.svg");
const [, band, iris] = paths("mark-open.svg");
const [letters, dot, japanese] = paths("name-ja.svg");
const lower = closed.lastIndexOf("M");
names.shapes = `<svg class="shapes" aria-hidden="true"><defs>
<path id="u" d="${closed.slice(0, lower)}"/>
<path id="l" d="${closed.slice(lower)}"/>
<g id="b"><path fill="var(--paper)" d="M-5.2 -4.65H7.2V4.65H-5.2Z"/><path d="${band}"/></g>
<path id="i" fill="var(--eye)" fill-rule="evenodd" d="${iris}"/>
<g id="name"><path fill-rule="evenodd" d="${letters}"/><path fill="var(--pink)" d="${dot}"/></g>
<path id="ja" fill="var(--pink)" d="${japanese}"/>
<clipPath id="open"><path d="M-9 -4.65H9V4.65H-9Z"/></clipPath>
</defs></svg>`;

// How many calls of T3 Code's web app talia answers
const { areas, counted } = JSON.parse(readFileSync(join(here, "numbers.json"), "utf8"));
const sum = (at) => areas.reduce((n, area) => n + area[at], 0);
names.answered = String(sum(1));
names.all = String(sum(2));
names.counted = counted;

names.races = read("races.html").trimEnd();

// The pages to read: src/pages/<address>.html, three lines about it and then its text, inside of page.html
const pages = ["docs", "claude-code", "codex", "antigravity", "opencode", "kiro", "t3-code", "open-source", "about", "privacy", "terms"].map((slug) => {
  const [title, description, name, ...text] = read(`pages/${slug}.html`).split("\n");
  const after = (line, key) => { if (!line.startsWith(`${key}: `)) throw new Error(`${slug}: no ${key}`); return line.slice(key.length + 2); };
  return { slug, title: after(title, "title"), description: after(description, "description"), name: after(name, "name"), text: text.join("\n").trim() };
});
for (const page of pages) {
  const current = (slug) => (slug === page.slug ? ' aria-current="page"' : "");
  names.docs = `<a href="/docs"${current("docs")}>Docs</a>`;
  names.pages = pages.map(({ slug, name }) => `<li><a href="/${slug}"${current(slug)}>${name}</a></li>`).join("\n    ");
  Object.assign(names, page, { text: fill(page.text) });
  writeFileSync(join(out, `${page.slug}.html`), fill(read("page.html")));
}
names.pages = pages.map(({ slug, name }) => `<li><a href="/${slug}">${name}</a></li>`).join("\n    ");
names.addresses = ["", ...pages.map(({ slug }) => slug)].map((slug) => `  <url><loc>https://talialabs.dev/${slug}</loc></url>`).join("\n");
writeFileSync(join(out, "sitemap.xml"), fill(read("sitemap.xml")));
for (const page of ["index.html", "404.html"]) writeFileSync(join(out, page), fill(read(page)));
copyFileSync(join(logo, "icon-small.svg"), join(out, "favicon.svg"));
copyFileSync(join(logo, "icon-open-small.svg"), join(out, "favicon-open.svg"));
writeFileSync(join(out, "_headers"), fill(read("_headers")));
copyFileSync(join(src, "robots.txt"), join(out, "robots.txt"));
console.log(`site/public: ${names.answered} of ${names.all}`);
