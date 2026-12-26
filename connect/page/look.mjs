// Opens the built page in a headless browser, from a server on 127.0.0.1, at a phone's size and a
// laptop's, and takes pictures. Nothing outside this machine is reached: the made-up Clerk and
// service addresses are cut off, so what needs a sign-in is not seen.
//
//   . scripts/upstream-env.sh && node connect/page/look.mjs [built page] [folder for pictures]
//
// Fails on an error in the page that is not about Clerk or the service.
import { existsSync, mkdirSync, readFileSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { dirname, extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const dist = process.argv[2] ?? join(here, "dist");
const pictures = process.argv[3] ?? join(here, "pictures");
const { chromium, devices } = createRequire(
  join(process.env.TALIA_UPSTREAM, "apps/web/package.json"),
)("playwright");

const TYPES = {
  ".css": "text/css",
  ".html": "text/html; charset=utf-8",
  ".ico": "image/x-icon",
  ".js": "text/javascript",
  ".json": "application/json",
  ".mjs": "text/javascript",
  ".png": "image/png",
  ".svg": "image/svg+xml",
  ".txt": "text/plain; charset=utf-8",
  ".wasm": "application/wasm",
  ".webmanifest": "application/manifest+json",
  ".woff2": "font/woff2",
};
const headers = Object.fromEntries(
  [...readFileSync(join(dist, "_headers"), "utf8").matchAll(/^ {2}([\w-]+): (.+)$/gm)].map(
    ([, name, value]) => [name, value],
  ),
);

// As Cloudflare serves it: the file, or for any other address the page itself.
const server = createServer((request, response) => {
  const path = normalize(decodeURIComponent(new URL(request.url, "http://x").pathname));
  let file = join(dist, path);
  if (!existsSync(file) || !statSync(file).isFile()) file = join(dist, "index.html");
  response.writeHead(200, {
    ...headers,
    "content-type": TYPES[extname(file)] ?? "application/octet-stream",
  });
  response.end(readFileSync(file));
});
await new Promise((listening) => server.listen(0, "127.0.0.1", listening));
const base = `http://127.0.0.1:${server.address().port}`;

const PAGES = [
  ["home", "/"],
  ["connections", "/settings/connections"],
  ["about", "/settings/about"],
  ["appearance", "/settings/appearance"],
  ["link", "/new?prompt=Look%20at%20the%20failing%20test"],
  ["cli-sign-in", "/connect#state=abc&challenge=abc&port=34338"],
  ["app-sign-in", "/connect#state=abc&challenge=abc&port=34339&client=app"],
  ["incomplete-sign-in", "/connect#state=abc&challenge=abc&port=34338&client=another"],
];
// The phone says that it is one: the app offers less to a phone.
const { userAgent } = devices["iPhone 13"];
const SIZES = [
  ["phone", { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, userAgent }],
  ["laptop", { viewport: { width: 1280, height: 800 } }],
];
const expected = /clerk|talia\.invalid|ERR_FAILED|ERR_NAME_NOT_RESOLVED|failed_to_load_clerk/i;

mkdirSync(pictures, { recursive: true });
const browser = await chromium.launch();
const problems = [];
for (const [size, device] of SIZES) {
  for (const [name, path] of PAGES) {
    const context = await browser.newContext(device);
    await context.route(
      (url) => url.hostname !== "127.0.0.1",
      (route) => route.abort(),
    );
    const page = await context.newPage();
    const report = (kind, text) => {
      console.log(`${size} ${name} ${kind}: ${text.slice(0, 300)}`);
      if (!expected.test(text)) problems.push(`${size} ${name}: ${text}`);
    };
    page.on("pageerror", (error) => report("error", `${error.message}\n${error.stack}`));
    page.on("console", (message) => {
      if (message.type() === "error") {
        report("console", `${message.text()} ${message.location().url}`);
      }
    });
    await page.goto(base + path);
    // The app gives up on Clerk's script after a while, and draws what it can.
    await page.waitForTimeout(12_000);
    await page.screenshot({ path: join(pictures, `${size}-${name}.png`) });
    const text = await page.evaluate(() => document.body.innerText);
    console.log(`--- ${size} ${name} (${page.url().replace(base, "")})\n${text.slice(0, 700)}`);
    await context.close();
  }
}
await browser.close();
server.close();
if (problems.length > 0) {
  console.error(`look.mjs: ${problems.length} errors that are not about Clerk or the service`);
  process.exit(1);
}
console.log(`look.mjs: pictures in ${pictures}`);
