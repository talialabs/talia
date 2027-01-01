// Serves site/public as the host does (with _headers) and takes pictures of it in a real browser.
//   node site/check.mjs <folder for the pictures> [only: the beginning of a size such as 1440x900, or "pages"]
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
  if (!extname(path)) path += ".html";
  const found = existsSync(join(dir, path));
  if (!found) path = "/404.html";
  response.writeHead(found ? 200 : 404, { "content-type": types[extname(path)] ?? "text/plain", "content-security-policy": csp });
  response.end(readFileSync(join(dir, path)));
}).listen(0);
const url = `http://127.0.0.1:${server.address().port}`;

const browser = await chromium.launch({ executablePath: process.env.CHROME });
const sizes = [[360, 740], [390, 844], [600, 800], [768, 1024], [390, 664], [844, 390], [1024, 768], [1440, 900], [2200, 1240]];
let bad = 0;
const complain = (text) => { bad++; console.log("BAD", text); };
for (const [width, height] of sizes) for (const colorScheme of ["light", "dark"]) for (const reducedMotion of ["no-preference", "reduce"]) {
  const name = `${width}x${height}-${colorScheme}${reducedMotion === "reduce" ? "-calm" : ""}`;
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
  // Nothing may lie under the cut or the mark, and the download is on the first screen.
  const top = await page.evaluate(() => {
    const mark = document.getElementById("bolt").getBoundingClientRect();
    const u = mark.width / 64;
    const wide = innerWidth / innerHeight >= .8;
    const hit = [...document.querySelectorAll(".words h1, .words p, .words a")].filter((el) => {
      const range = document.createRange();
      range.selectNodeContents(el);
      return [...range.getClientRects()].some((box) => box.width && (box.right > innerWidth || (wide
        ? box.bottom > mark.top + (46.38 - 4.82) * u + mark.left / 2 - box.right / 2 || (box.right > mark.left && box.bottom > mark.top + 12 * u)
        : box.top < mark.top + (52.62 + 4.82) * u + mark.left / 2 - box.left / 2)));
    }).map((el) => el.textContent.slice(0, 30));
    return { hit, button: document.querySelector(".act a").getBoundingClientRect().bottom, end: document.querySelector(".words").getBoundingClientRect().bottom };
  });
  if (top.hit.length) complain(`${name}: under the cut or over the side: ${top.hit}`);
  if (top.button > height) complain(`${name}: the button ends ${Math.round(top.button - height)}px under the screen`);
  if (top.end > height + 90) complain(`${name}: the words end ${Math.round(top.end - height)}px under the screen`);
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
    for (const [part, selector] of [["3a-agents", ".agents"], ["4-panes", ".show.wide"], ["5-fast", ".fast"], ["5-machines", ".show.other"], ["5-limits", ".show:has([src*=limits])"], ["6-get", ".get"], ["7-end", "footer"]]) {
      await page.evaluate((s) => document.querySelector(s).scrollIntoView(), selector);
      await page.waitForTimeout(700);
      await shot(part);
    }
  }
  const { wide, shift } = found ?? await measure();
  if (wide > 0) complain(`${name}: scrolls sideways by ${wide}px`);
  if (shift > 0.001) complain(`${name}: layout shift ${shift}`);
  if (reducedMotion !== "reduce") { await page.goto(`${url}/nothing`); await page.waitForTimeout(300); await shot("8-404"); }
  await page.close();
}

// The pages to read: no errors, nothing sideways, every picture there, and every link inside the site leads somewhere
const slugs = [...readFileSync(join(dir, "sitemap.xml"), "utf8").matchAll(/talialabs\.dev\/([\w-]+)</g)].map((m) => m[1]);
for (const slug of slugs) for (const [width, colorScheme] of [[360, "light"], [390, "dark"], [768, "light"], [1440, "dark"], [1440, "light"]]) {
  if (only && only !== "pages") continue;
  const page = await browser.newPage({ viewport: { width, height: 800 }, colorScheme, reducedMotion: "reduce" });
  page.on("console", (m) => m.type() === "error" && complain(`${slug} ${width}: ${m.text()}`));
  await page.goto(`${url}/${slug}`);
  await page.evaluate(() => { for (const one of document.querySelectorAll("details")) one.open = true; });
  const wide = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  if (wide > 0) complain(`${slug} ${width}: scrolls sideways by ${wide}px`);
  const missing = await page.evaluate(async () => {
    const pictures = [...document.images];
    for (const one of pictures) one.loading = "eager";
    await Promise.all(pictures.map((one) => one.decode().catch(() => {})));
    return pictures.filter((one) => !one.naturalWidth).map((one) => one.currentSrc);
  });
  if (missing.length) complain(`${slug} ${width}: no picture at ${missing}`);
  await page.screenshot({ path: join(out, `page-${slug}-${width}-${colorScheme}.png`), fullPage: true });
  await page.close();
}
for (const slug of ["index", ...slugs]) for (const [, to] of readFileSync(join(dir, `${slug}.html`), "utf8").matchAll(/<a [^>]*?href="\/([^"#]*)/g)) {
  if (to && !to.startsWith("download/") && !slugs.includes(to)) complain(`${slug}: a link to /${to}, which is not there`);
}

await browser.close();
server.close();

// Where /download/mac and /download/linux lead: to the file of the newest version that has it, or to the page of all releases
const { default: worker } = await import("./worker.js");
const releases = "https://github.com/talialabs/talia/releases";
const image = (tag) => `${releases}/download/${tag}/talia-mac-app-arm64.dmg`;
const packed = (tag) => `${releases}/download/${tag}/talia-desktop-linux-x64.tar.gz`;
const feed = (...tags) => `<feed>${tags.map((tag) => `<entry><link rel="alternate" href="${releases}/tag/${tag}"/></entry>`).join("")}</feed>`;
const r = "v0.1.0-rehearsal.";
for (const [what, answer, without, to, system = "mac", noLinux = []] of [
  ["the newest", feed(`${r}9`, `${r}21`, `${r}22`), [], image(`${r}22`)],
  ["the first real one", feed(`${r}30`, "v0.1.0"), [], image("v0.1.0")],
  ["the next line", feed(`${r}88`, "v0.2.0", `${r}89`), [], image("v0.2.0")],
  ["10 after 9", feed("v0.2.9", "v0.2.10", "v0.2.1", `${r}99`), [], image("v0.2.10")],
  ["the next line, Linux waits", feed("v0.2.0", `${r}89`), [], packed(`${r}89`), "linux", ["v0.2.0"]],
  ["what is no name of a version", feed("v0.3", "v0.3.1-", "v00.3.1", "v0.3.1.4", "v0.2.0"), [], image("v0.2.0")],
  ["a trial is passed over", feed("v0.1.0-nightly.20261224.92", `${r}21`), [], image(`${r}21`)],
  ["one without an image", feed(`${r}22`, `${r}21`), [`${r}22`], image(`${r}21`)],
  ["Linux, the newest", feed(`${r}22`, `${r}21`), [], packed(`${r}22`), "linux"],
  ["Linux, four versions wait for it", feed(...[26, 25, 24, 23, 22].map((n) => r + n)), [26, 25, 24, 23].map((n) => r + n), packed(`${r}22`), "linux"],
  ["the Mac has it, Linux waits", feed(`${r}22`, `${r}21`), [], image(`${r}22`), "mac", [`${r}22`]],
  ["Linux waits, the Mac has it", feed(`${r}22`, `${r}21`), [], packed(`${r}21`), "linux", [`${r}22`]],
  ["Linux nowhere", feed(`${r}22`, `${r}21`), [], releases, "linux", [`${r}22`, `${r}21`]],
  ["no version", feed(), [], releases],
  ["elsewhere", '<link href="https://github.com/x/y/releases/tag/v9.0.0"/>', [], releases],
  ["an error", null, [], releases],
  ["no answer", new Error("no network"), [], releases],
]) {
  globalThis.fetch = async (address) => {
    if (answer instanceof Error) throw answer;
    if (address === `${releases}.atom`) return new Response(answer ?? "", { status: answer === null ? 500 : 200 });
    return new Response(null, { status: without.some((tag) => address === image(tag) || address === packed(tag)) || noLinux.some((tag) => address === packed(tag)) ? 404 : 302 });
  };
  const got = await worker.fetch(new Request(`https://talialabs.dev/download/${system}`), {});
  if (got.status !== 302 || got.headers.get("location") !== to) complain(`download, ${what}: ${got.status} ${got.headers.get("location")}`);
}
// One address for the page
for (const from of ["http://talialabs.dev/x?y=1", "http://www.talialabs.dev/x?y=1", "https://www.talialabs.dev/x?y=1"]) {
  const got = await worker.fetch(new Request(from), {});
  if (got.status !== 301 || got.headers.get("location") !== "https://talialabs.dev/x?y=1") complain(`address ${from}: ${got.status} ${got.headers.get("location")}`);
}
// The app's pictures: of the newest version, or those that came with the page
const env = { ASSETS: { fetch: async () => new Response("with the page") } };
for (const [what, status, path, want] of [
  ["the newest", 200, "/app/dark-narrow.webp", "from the branch"], ["the large one", 200, "/app/light-large.webp", "from the branch"], ["not there", 404, "/app/light.webp", "with the page"],
  ["no answer", 0, "/app/light.webp", "with the page"], ["another name", 200, "/app/x.webp", "with the page"],
]) {
  globalThis.fetch = async () => { if (!status) throw new Error("no network"); return new Response("from the branch", { status }); };
  const got = await (await worker.fetch(new Request(`https://talialabs.dev${path}`), env)).text();
  if (got !== want) complain(`picture, ${what}: ${got}`);
}
console.log(bad ? `${bad} problems` : "no problems");
process.exitCode = bad ? 1 : 0;
