// Serves site/public as the host does (with _headers) and takes pictures of it in a real browser.
//   node site/check.mjs <folder for the pictures> [only]
//   node site/check.mjs <folder> status [width] [names, with commas]: only what /status.json may say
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
const later = (hours) => new Date(Date.now() + hours * 3600e3);
const [web, app] = example.groups;
const both = [{ ...web, eta: later(11) }, { ...app, eta: later(33) }];
const status = (change = {}) => JSON.stringify({ ...example, updated: later(-.06), eta: later(33), groups: both, ...change });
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

// The live count when it is late, missing, old, finished or nonsense, and with everything it may bring later
const release = "https://github.com/talialabs/talia/releases/download/v0.1.0/";
const linux = { name: "Linux, x64", url: `${release}talia-linux-x64.tar.gz`, version: "0.1.0", size: 48e6 };
const mac = { name: "Mac app, Apple silicon", url: `${release}talia-mac-arm64.zip`, version: "0.1.0", size: 21e6 };
const macApp = { ...mac, name: "Mac, Apple silicon", kind: "app", signed: true };
const linuxApp = { name: "Linux, x64", url: `${release}talia-app-linux-x64.tar.gz`, version: "0.1.0", size: 33e6, kind: "app" };
const linuxServer = { ...linux, kind: "server" };
const armServer = { ...linux, name: "Linux, arm64", url: `${release}talia-linux-arm64.tar.gz`, kind: "server" };
const done = (group) => ({ ...group, done: group.all, percent: 100, eta: null });
const calls = (n) => ({ parts: example.parts.map((p, i) => (i ? p : { ...p, done: n })) });
const answers = {
  slow: { body: status(), wait: 1500 },
  failed: { status: 503, body: "{}", counted: false }, cut: { abort: true, counted: false }, page: { body: "<!DOCTYPE html>", counted: false },
  old: { body: status({ updated: later(-7) }), counted: false },
  finished: { body: status({ percent: 100, eta: null, groups: undefined }), counted: false },
  odd: { body: status({ percent: null, groups: "x", parts: 3, downloads: {} }), counted: false },
  nogroups: { body: status({ groups: undefined, eta: later(13) }), says: /^75% Done (today|tomorrow), about/ },
  noguess: { body: status({ groups: undefined, eta: null }), says: /No guess right now Counted/ },
  far: { body: status({ percent: 88.9, groups: both.map((g) => ({ ...g, eta: later(9 * 24) })) }), says: /^88%/ },
  nopace: { body: status({ groups: both.map((g) => ({ ...g, eta: null })) }), says: /no guess right now Counted/ },
  onedone: { body: status({ groups: [done(web), both[1]] }), says: /Server and web 100% done Native/ },
  bothdone: { body: status({ percent: 100, eta: null, groups: [done(web), done(app)] }), says: /^100% .*Native app 100% done Counted/ },
  more: { body: status(calls(277)), awake: 277, others: "The other four are asleep." },
  allcalls: { body: status(calls(278)), awake: 278, others: "The other three are left out on purpose." },
  fewer: { body: status(calls(270)), awake: 270, others: "The other 11 are asleep." },
  onefile: { body: status({ downloads: [linux] }), links: [linux.url] },
  twofiles: { body: status({ downloads: [mac, linux] }), links: [linux.url, mac.url], xattr: true },
  onamac: { body: status({ downloads: [linux, mac] }), links: [mac.url, linux.url], platform: "MacIntel", xattr: true },
  kinds: { body: status({ downloads: [linuxServer, armServer, macApp, linuxApp] }), links: [linuxApp.url, macApp.url, linux.url, armServer.url], platform: "Linux x86_64", button: "Download the Linux app" },
  kindsonamac: { body: status({ downloads: [linuxServer, armServer, macApp, linuxApp] }), links: [macApp.url, linuxApp.url, linux.url, armServer.url], platform: "MacIntel", button: "Download the Mac app" },
  serverfits: { body: status({ downloads: [macApp, linuxServer] }), links: [linux.url, macApp.url], platform: "Linux x86_64", button: "Download the Linux server" },
  unsigned: { body: status({ downloads: [{ ...macApp, signed: false }, linuxServer] }), links: [macApp.url, linux.url], platform: "MacIntel", xattr: true },
  foreign: { body: status({ downloads: [{ ...linux, url: "https://example.com/talia.tar.gz" }, { ...linux, url: `${release}../../../../../else/x.tar.gz` }, { ...linux, url: "javascript:alert(1)" }] }), links: [] },
};
const only2 = process.argv[5]?.split(",");
if (!only || only === "status") for (const [width, height] of [[360, 740], [390, 664], [390, 844], [768, 1024], [844, 390], [1024, 768], [1440, 900]]) for (const colorScheme of ["light", "dark"]) for (const [name, answer] of Object.entries(answers)) {
  if (process.argv[4] && String(width) !== process.argv[4]) continue;
  if (only2 && !only2.includes(name)) continue;
  if (colorScheme === "dark" && !["slow", "kinds"].includes(name)) continue;
  const at = `status ${name} at ${width}x${height} ${colorScheme}`;
  const page = await browser.newPage({ viewport: { width, height }, colorScheme });
  page.on("pageerror", (e) => complain(`${at}: ${e}`));
  await page.addInitScript((platform) => {
    window.shift = 0;
    new PerformanceObserver((l) => { for (const e of l.getEntries()) window.shift += e.value; }).observe({ type: "layout-shift", buffered: true });
    if (platform) { Object.defineProperty(navigator, "platform", { get: () => platform }); Object.defineProperty(navigator, "userAgentData", { get: () => undefined }); }
  }, answer.platform);
  await page.route("**/status.json", async (route) => {
    if (answer.abort) return route.abort();
    if (answer.wait) await new Promise((r) => setTimeout(r, answer.wait));
    return route.fulfill({ status: answer.status ?? 200, contentType: "application/json", body: answer.body });
  });
  await page.goto(url);
  await page.waitForTimeout(1300 + (answer.wait ?? 0));
  const got = await page.evaluate(() => {
    const plain = (el) => el.textContent.replace(/\s+/g, " ").trim();
    const right = (selector) => Math.max(0, ...[...document.querySelectorAll(selector)].map((el) => el.getBoundingClientRect().right));
    const bottom = (selector) => Math.max(0, ...[...document.querySelectorAll(selector)].map((el) => el.getBoundingClientRect().bottom));
    // Nothing may lie under the cut or the mark: every line of words is measured against the edges of both.
    const mark = document.getElementById("bolt").getBoundingClientRect();
    const u = mark.width / 64;
    const wide = innerWidth / innerHeight >= .8;
    const hit = [...document.querySelectorAll(".words h1, .words p, .words .guess span, .words .guess b, .get a, .words .plain")].filter((el) => {
      const range = document.createRange();
      range.selectNodeContents(el);
      return [...range.getClientRects()].some((box) => box.width && (wide
        ? box.bottom > mark.top + (46.38 - 4.82) * u + mark.left / 2 - box.right / 2 || (box.right > mark.left && box.bottom > mark.top + 12 * u)
        : box.top < mark.top + (52.62 + 4.82) * u + mark.left / 2 - box.left / 2));
    }).map((el) => plain(el).slice(0, 30));
    return {
      hit, xattr: Boolean(document.querySelector(".more .mac")), button: plain({ textContent: document.querySelector(".get a")?.firstChild.textContent ?? "" }),
      counted: document.documentElement.classList.contains("counted"), parts: !document.getElementById("parts").hidden,
      text: plain(document.querySelector(".count")), all: document.body.textContent, state: plain(document.querySelector(".state")),
      awake: document.querySelectorAll(".wall svg:not(.shut)").length, headline: plain(document.querySelector(".calls h2")), others: plain(document.getElementById("others")),
      links: [...document.querySelectorAll(".get a:not(.second), .more a")].map((a) => a.href),
      right: right(".words .guess *, .get a, .more *"), bottom: bottom(".words .guess *, .get a, .more *"), shift: window.shift,
    };
  });
  const should = (what, is, expected) => { if (JSON.stringify(is) !== JSON.stringify(expected)) complain(`${at}: ${what} is ${JSON.stringify(is)}, not ${JSON.stringify(expected)}`); };
  should("counted", got.counted, answer.counted ?? true);
  should("parts", got.parts, answer.counted ?? true);
  should("awake", got.awake, answer.awake ?? 275);
  should("headline", got.headline, `${answer.awake ?? 275} of 281 are awake.`);
  if (answer.others) should("the others", got.others, answer.others);
  should("under the cut or the mark", got.hit, []);
  should("the line about the unsigned app", got.xattr, answer.xattr ?? false);
  if (answer.button) should("button", got.button, answer.button);
  should("links", got.links, answer.links ?? []);
  should("state", got.state, answer.links?.length ? "First version. Expect rough edges." : "In development, not released yet.");
  if (answer.says && !answer.says.test(got.text)) complain(`${at}: says ${got.text}`);
  if (/NaN|undefined|null|Invalid/.test(got.all)) complain(`${at}: a hole in the text`);
  if (got.shift > 0.001) complain(`${at}: layout shift ${got.shift}`);
  if (got.right > width) complain(`${at}: goes ${Math.round(got.right - width)}px over the side`);
  if (got.bottom > height + 90) complain(`${at}: ends ${Math.round(got.bottom - height)}px under the screen`);
  if (width === 1440 && colorScheme === "light" && got.counted) console.log(`${name}: ${got.text}`);
  await page.screenshot({ path: join(out, `status-${width}x${height}-${colorScheme}-${name}.png`) });
  await page.close();
}
await browser.close();
server.close();
console.log(bad ? `${bad} problems` : "no problems");
process.exitCode = bad ? 1 : 0;
