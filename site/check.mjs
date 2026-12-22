// Serves site/public as the host does (with _headers) and takes pictures of it in a real browser.
//   node site/check.mjs <folder for the pictures> [only]
// PLAYWRIGHT: the path of an installed playwright-core; CHROME: the path of a Chromium.
import { createServer } from "node:http";
import { existsSync, mkdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { extname, join } from "node:path";

const { chromium } = createRequire(import.meta.url)(process.env.PLAYWRIGHT ?? "playwright-core");
const dir = join(import.meta.dirname, "public");
const [out = "site-pictures", only = ""] = process.argv.slice(2);
mkdirSync(out, { recursive: true });

const types = { ".html": "text/html; charset=utf-8", ".css": "text/css", ".js": "text/javascript", ".svg": "image/svg+xml", ".png": "image/png", ".webp": "image/webp", ".woff2": "font/woff2", ".ico": "image/x-icon" };
const csp = readFileSync(join(dir, "_headers"), "utf8").match(/Content-Security-Policy: (.*)/)[1];
const server = createServer((request, response) => {
  let path = new URL(request.url, "http://x").pathname;
  if (path === "/") path = "/index.html";
  const found = existsSync(join(dir, path));
  if (!found) path = "/404.html";
  response.writeHead(found ? 200 : 404, { "content-type": types[extname(path)] ?? "text/plain", "content-security-policy": csp });
  response.end(readFileSync(join(dir, path)));
}).listen(0);
const url = `http://127.0.0.1:${server.address().port}`;

const browser = await chromium.launch({ executablePath: process.env.CHROME });
const sizes = [[360, 740], [390, 844], [600, 800], [768, 1024], [844, 390], [1024, 768], [1440, 900], [2200, 1240]];
let bad = 0;
const complain = (text) => { bad++; console.log("BAD", text); };
for (const [width, height] of sizes) for (const colorScheme of ["light", "dark"]) for (const reducedMotion of ["no-preference", "reduce"]) {
  const name = `${width}-${colorScheme}${reducedMotion === "reduce" ? "-calm" : ""}`;
  if (!name.startsWith(only)) continue;
  if (reducedMotion === "reduce" && colorScheme === "dark") continue;
  const page = await browser.newPage({ viewport: { width, height }, colorScheme, reducedMotion, hasTouch: width < 800, deviceScaleFactor: width < 800 ? 2 : 1 });
  page.on("console", (m) => m.type() === "error" && !page.url().endsWith("/nothing") && complain(`${name}: ${m.text()}`));
  page.on("pageerror", (e) => complain(`${name}: ${e}`));
  await page.addInitScript(() => { window.shift = 0; new PerformanceObserver((l) => { for (const e of l.getEntries()) window.shift += e.value; }).observe({ type: "layout-shift", buffered: true }); });
  await page.goto(url);
  await page.waitForTimeout(1500);
  if (width > 800) { await page.mouse.move(width * .2, height * .55); await page.waitForTimeout(150); }
  const shot = (part) => page.screenshot({ path: join(out, `${name}-${part}.png`) });
  await shot("1-top");
  const measure = () => page.evaluate(() => ({ wide: document.documentElement.scrollWidth - document.documentElement.clientWidth, shift: window.shift }));
  let found;
  if (reducedMotion === "reduce") {
    found = await measure(); // the picture of the whole page changes the size of the window
    await page.screenshot({ path: join(out, `${name}-all.png`), fullPage: true });
  } else {
    const room = await page.evaluate(() => document.getElementById("cut").offsetHeight - innerHeight);
    for (const [part, share] of [["2-parting", .3], ["3-inside", .95]]) {
      await page.evaluate((y) => scrollTo(0, y), room * share);
      await page.waitForTimeout(250);
      await shot(part);
    }
    for (const [part, selector] of [["4-calls", ".calls"], ["5-wall", ".wall"], ["6-speed", ".speed"], ["7-end", "footer"]]) {
      await page.evaluate((s) => document.querySelector(s).scrollIntoView(), selector);
      await page.waitForTimeout(part === "5-wall" ? 2600 : 900);
      await shot(part);
    }
  }
  const { wide, shift } = found ?? await measure();
  if (wide > 0) complain(`${name}: scrolls sideways by ${wide}px`);
  if (shift > 0.001) complain(`${name}: layout shift ${shift}`);
  if (reducedMotion !== "reduce") { await page.goto(`${url}/nothing`); await page.waitForTimeout(300); await shot("8-404"); }
  await page.close();
}
await browser.close();
server.close();
console.log(bad ? `${bad} problems` : "no problems");
process.exitCode = bad ? 1 : 0;
