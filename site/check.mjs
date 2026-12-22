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
const example = JSON.parse(readFileSync(join(import.meta.dirname, "example-status.json"), "utf8"));
const status = (change = {}) => JSON.stringify({ ...example, updated: new Date(Date.now() - 200e3), eta: new Date(Date.now() + 13 * 3600e3), ...change });
const server = createServer((request, response) => {
  if (request.url === "/status.json") return response.writeHead(200, { "content-type": "application/json" }).end(status());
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
    for (const [part, selector] of [["4-calls", ".calls"], ["5-wall", ".wall"], ["5b-parts", ".parts"], ["6-speed", ".speed"], ["7-end", "footer"]]) {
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

// The live count when it is late, missing, old, finished, without a guess, or nonsense
const answers = {
  slow: { body: status(), wait: 1500 }, failed: { status: 503, body: "" }, cut: { abort: true }, page: { body: "<!DOCTYPE html>" },
  old: { body: status({ updated: new Date(Date.now() - 7 * 3600e3) }) }, finished: { body: status({ percent: 100, eta: null }) },
  odd: { body: status({ percent: null }) }, noguess: { body: status({ eta: null }) }, far: { body: status({ percent: 88.9, eta: new Date(Date.now() + 9 * 24 * 3600e3) }) },
};
const shown = ["slow", "noguess", "far"];
if (!only || only === "status") for (const [width, height] of [[390, 844], [390, 664], [1440, 900]]) for (const [name, answer] of Object.entries(answers)) {
  const page = await browser.newPage({ viewport: { width, height } });
  page.on("pageerror", (e) => complain(`${name}: ${e}`));
  await page.addInitScript(() => { window.shift = 0; new PerformanceObserver((l) => { for (const e of l.getEntries()) window.shift += e.value; }).observe({ type: "layout-shift", buffered: true }); });
  await page.route("**/status.json", async (route) => {
    if (answer.abort) return route.abort();
    if (answer.wait) await new Promise((r) => setTimeout(r, answer.wait));
    return route.fulfill({ status: answer.status ?? 200, contentType: "application/json", body: answer.body });
  });
  await page.goto(url);
  await page.waitForTimeout(1200 + (answer.wait ?? 0) + 800);
  const { counted, parts, text, shift } = await page.evaluate(() => ({ counted: document.documentElement.classList.contains("counted"), parts: !document.getElementById("parts").hidden, text: document.querySelector(".count").textContent.replace(/\s+/g, " ").trim(), shift: window.shift }));
  if (counted !== shown.includes(name) || parts !== counted) complain(`status ${name} at ${width}: shown ${counted}, parts ${parts}`);
  if (/NaN|undefined|null|Invalid/.test(text)) complain(`status ${name}: ${text}`);
  if (shift > 0.001) complain(`status ${name}: layout shift ${shift}`);
  if (width === 1440 && counted) console.log(`${name}: ${text}`);
  await page.screenshot({ path: join(out, `status-${width}x${height}-${name}.png`) });
  await page.close();
}
await browser.close();
server.close();
console.log(bad ? `${bad} problems` : "no problems");
process.exitCode = bad ? 1 : 0;
