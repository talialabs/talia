// Draws the page's icons from talia's logo, under the names the web app asks for. The results are beside this file and
// committed: run it only when the logo changes.
//   . scripts/upstream-env.sh && node connect/page/brand/draw.mjs     (CHROME: the path of a Chromium, when
//   Playwright's own is not there)
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

const here = import.meta.dirname;
const root = join(here, "../../..");
const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set: . scripts/upstream-env.sh");
const { chromium } = createRequire(join(upstream, "apps/web/package.json"))("playwright");

const name = readFileSync(join(root, "docs/design/logo/icon-name.svg"), "utf8");
const mark = readFileSync(join(root, "docs/design/logo/icon-small.svg"), "utf8");

const browser = await chromium.launch({ executablePath: process.env.CHROME });
const page = await browser.newPage();
const draw = async (svg, size, square = false) => {
  await page.setViewportSize({ width: size, height: size });
  // A phone rounds the corners of a home screen icon itself.
  const shape = square ? svg.replace(' rx="14"', "") : svg;
  await page.setContent(`<style>*{margin:0}svg{display:block;width:100vw;height:100vh}</style>${shape}`);
  return page.screenshot({ omitBackground: true });
};
const put = (file, content) => writeFileSync(join(here, file), content);

put("favicon-16x16.png", await draw(mark, 16));
put("favicon-32x32.png", await draw(mark, 32));
put("apple-touch-icon.png", await draw(name, 180, true));
put("icon-192x192.png", await draw(name, 192));
put("icon-512x512.png", await draw(name, 512));
// Android cuts a shape of its own out of this one, and keeps what is within 40 % of its side from the middle.
put("icon-maskable-512x512.png", await draw(name.replace('viewBox="0 0 64 64"', 'viewBox="-6 -6 76 76"').replace(/<rect [^>]*\/>/, '<rect x="-6" y="-6" width="76" height="76" fill="#0d0d14"/>'), 512));
put("app-icon.png", await draw(mark, 180));

// An .ico that holds one PNG.
const png = await draw(mark, 48);
const head = Buffer.alloc(22);
head.writeUInt16LE(1, 2);
head.writeUInt16LE(1, 4);
head[6] = 48;
head[7] = 48;
head.writeUInt16LE(1, 10);
head.writeUInt16LE(32, 12);
head.writeUInt32LE(png.length, 14);
head.writeUInt32LE(22, 18);
put("favicon.ico", Buffer.concat([head, png]));
await browser.close();
