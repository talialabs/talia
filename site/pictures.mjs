// Draws the pictures that browsers and chat apps ask for: card.png, apple-touch-icon.png, favicon.png and favicon.ico.
// Run it after build.mjs, and only when the mark or the card changes. PLAYWRIGHT and CHROME as in check.mjs.
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const { chromium } = createRequire(import.meta.url)(process.env.PLAYWRIGHT ?? "playwright-core");
const src = join(import.meta.dirname, "src");
const out = join(import.meta.dirname, "public");
const browser = await chromium.launch({ executablePath: process.env.CHROME });

const shapes = readFileSync(join(out, "index.html"), "utf8").match(/<svg class="shapes"[^]*?<\/defs><\/svg>/)[0].replace("<svg ", '<svg width="0" height="0" style="position:absolute" ');
const temporary = join(src, "card.tmp.html");
writeFileSync(temporary, readFileSync(join(src, "card.html"), "utf8").replace("{{shapes}}", () => shapes));
const page = await browser.newPage({ viewport: { width: 1200, height: 630 } });
await page.goto(pathToFileURL(temporary).href);
await page.evaluate(() => document.fonts.ready);
await page.screenshot({ path: join(out, "card.png") });
rmSync(temporary);

const icon = async (file, size, square) => {
  await page.setViewportSize({ width: size, height: size });
  let svg = readFileSync(join(import.meta.dirname, "../docs/design/logo", file), "utf8");
  if (square) svg = svg.replace('rx="14"', ""); // the phone rounds the corners itself
  await page.setContent(`<style>*{margin:0}svg{display:block;width:100vw;height:100vh}</style>${svg}`);
  return page.screenshot({ omitBackground: true });
};
writeFileSync(join(out, "apple-touch-icon.png"), await icon("icon.svg", 180, true));
writeFileSync(join(out, "favicon.png"), await icon("icon-small.svg", 96, false)); // for search engines: Google takes no SVG and wants more than 48
const inIco = [];
for (const size of [32, 48]) inIco.push([size, await icon("icon-small.svg", size, false)]);
const head = Buffer.alloc(6 + 16 * inIco.length);
head.writeUInt16LE(1, 2); head.writeUInt16LE(inIco.length, 4);
let start = head.length;
for (const [n, [size, png]] of inIco.entries()) {
  const at = 6 + 16 * n;
  head[at] = size; head[at + 1] = size; head.writeUInt16LE(1, at + 4); head.writeUInt16LE(32, at + 6);
  head.writeUInt32LE(png.length, at + 8); head.writeUInt32LE(start, at + 12);
  start += png.length;
}
writeFileSync(join(out, "favicon.ico"), Buffer.concat([head, ...inIco.map(([, png]) => png)]));
await browser.close();
