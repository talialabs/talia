// Opens the built page in a headless browser, from a server on 127.0.0.1, at a phone's size and a
// laptop's, and takes pictures. Nothing outside this machine is reached: the made-up Clerk and
// service addresses are cut off, so what needs a sign-in is not seen. Only /connect is also opened with
// a stand-in for Clerk's script that says somebody is signed in, to see where it sends whom.
//
//   . scripts/upstream-env.sh && node connect/page/look.mjs [built page] [folder for pictures]
//
// Fails on an error in the page that is not about Clerk or the service, and on a wrong way from /connect.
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

// As much of Clerk's script as the page asks of it before it sends a signed-in person on.
const SIGNED_IN = `(() => {
  const user = { id: "user_1", organizationMemberships: [] };
  const session = { id: "sess_1", status: "active", user, getToken: async () => null,
    lastActiveToken: { jwt: { claims: { sub: "user_1", sid: "sess_1" } } } };
  const resources = { client: { sessions: [session] }, session, user, organization: null };
  const nothing = () => () => {};
  window.__internal_ClerkUICtor = class {};
  window.Clerk = new Proxy({
    ...resources, __internal_lastEmittedResources: resources, loaded: false, status: "loading", version: "0.0.0", then: undefined,
    async load() { this.loaded = true; this.status = "ready"; },
    addListener(listener) { listener(resources); return () => {}; },
    on(name, listener, options) { if (name === "status" && options?.notify) listener("ready"); },
  }, { get: (clerk, name) => (name in clerk ? clerk[name] : typeof name === "string" && /^(mount|unmount|open|close|off|__internal)/.test(name) ? nothing : undefined) });
})();`;
// `presses`: the command's page waits for "Continue" (patches/06), the app's goes on by itself.
const sentTo = async (rest, presses = false) => {
  const context = await browser.newContext();
  let target;
  await context.route(
    (url) => url.hostname !== "127.0.0.1",
    (route) => {
      const url = new URL(route.request().url());
      if (url.pathname.startsWith("/npm/@clerk/")) {
        return route.fulfill({ contentType: "text/javascript", body: SIGNED_IN });
      }
      if (url.pathname !== "/oauth/authorize") return route.abort();
      target = url.searchParams;
      return route.fulfill({ contentType: "text/plain", body: "Clerk" });
    },
  );
  const page = await context.newPage();
  await page.goto(`${base}/connect#state=abc&challenge=def&${rest}`);
  if (presses) {
    const button = page.getByRole("button", { name: "Continue" });
    await button.waitFor();
    const words = await page.evaluate(() => document.body.innerText);
    if (!words.includes("only on the computer where you ran “talia connect”")) problems.push("/connect does not say where the command's link works");
    await page.waitForTimeout(1_000);
    if (target) problems.push("/connect sends the command on before anybody could read");
    await page.screenshot({ path: join(pictures, "laptop-cli-signed-in.png") });
    await button.click();
  }
  for (let waited = 0; !target && waited < 6_000; waited += 250) await page.waitForTimeout(250);
  await context.close();
  return target;
};
const command = await sentTo("port=4000", true);
const app = await sentTo("port=34339&client=app");
for (const [who, target, port] of [["the command", command, 4000], ["the app", app, 34339]]) {
  console.log(`--- signed in, ${who} is sent on with ${target}`);
  const right =
    target?.get("client_id") &&
    target.get("redirect_uri") === `http://127.0.0.1:${port}/callback` &&
    target.get("state") === "abc" &&
    target.get("code_challenge") === "def";
  // Clerk is to ask the person in the app's case: any program here can open this address in its name.
  if ((target?.get("prompt") === "consent") !== (who === "the app")) problems.push(`/connect: the prompt for ${who}`);
  if (!right) problems.push(`/connect does not send ${who} on as it should`);
}
if (command?.get("client_id") === app?.get("client_id")) problems.push("/connect: one client id for both");
for (const rest of ["port=34341&client=app", "port=34338&client=another", "port=34338&client="]) {
  if (await sentTo(rest)) problems.push(`/connect sends somebody on with ${rest}`);
}
// Our texts (texts.mjs), as they are and in another language.
for (const [language, rest, ...texts] of [
  ["en", "port=34338&client=app", "Signing in the desktop app", "Only go on if you have just pressed “Sign in” in the Talia app."],
  ["en", "port=80&client=app", "This connect link is incomplete", "Press “Sign in” in the Talia app again."],
  ["en", "port=80a", "This connect link is incomplete", "Re-run `talia connect` in your terminal"],
  [
    ...["de", "port=34338&client=app", "Die Desktop-App wird angemeldet"],
    "Melde dich an, um mit der Autorisierung von Talia Connect für die Desktop-App fortzufahren. " +
      "Fahre nur fort, wenn du gerade in der Talia-App auf „Sign in“ geklickt hast.",
  ],
  ["en", "port=34338", "This works only on the computer where you ran “talia connect”.", "type h and press Enter in that terminal instead."],
  ["de", "port=34338", "nur auf dem Computer, auf dem du „talia connect“ ausgeführt hast."],
  ["de", "port=80&client=app", "Klicke in der Talia-App erneut auf „Sign in“."],
]) {
  const context = await browser.newContext();
  await context.route((url) => url.hostname !== "127.0.0.1", (route) => route.abort());
  await context.addInitScript((settings) => localStorage.setItem("t3code:client-settings:v1", settings), JSON.stringify({ language }));
  const page = await context.newPage();
  await page.goto(`${base}/connect#state=abc&challenge=abc&${rest}`);
  await page.waitForTimeout(4_000);
  const words = await page.evaluate(() => document.body.innerText);
  console.log(`--- ${language}, ${rest}\n${words}`);
  for (const text of texts) if (!words.includes(text)) problems.push(`${language}, ${rest}: it does not say: ${text}`);
  await context.close();
}
await browser.close();
server.close();
if (problems.length > 0) {
  for (const problem of problems) console.error(problem);
  console.error(`look.mjs: ${problems.length} problems that are not about Clerk or the service`);
  process.exit(1);
}
console.log(`look.mjs: pictures in ${pictures}`);
