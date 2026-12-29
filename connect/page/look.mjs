// Opens the built page in a headless browser, at its own address but from this machine, at a phone's size and a
// laptop's, and takes pictures. Nothing outside this machine is reached: Clerk's and the
// service's addresses, real or made up, are cut off, so what needs a sign-in is not seen. Only /connect and "Apps" in the
// account window are also opened with a stand-in for Clerk's script that says somebody is signed in.
//
//   . scripts/upstream-env.sh && node connect/page/look.mjs [built page] [folder for pictures]
//
// Fails on an error in the page that is not about Clerk or the service, and on a wrong way from /connect.
import { existsSync, mkdirSync, readFileSync, statSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";
import { serveAtItsAddress } from "./at-its-address.mjs";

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
// The two files that Cloudflare reads, without the lines that only say something.
const linesOf = (file) =>
  readFileSync(join(dist, file), "utf8").split("\n").filter((line) => line.trim() && !line.startsWith("#"));
const headers = {};
let own;
for (const line of linesOf("_headers")) {
  const [, name, value] = /^ {2}([\w-]+): (.+)$/.exec(line) ?? [];
  if (name) own[name] = value;
  else own = headers[line] = {};
}
const redirects = new Map(linesOf("_redirects").map((line) => line.split(" ")).map(([from, ...leads]) => [from, leads]));

// As Cloudflare serves it: where _redirects leads, else the file, or for any other address the page itself.
const { base, local, args, close } = await serveAtItsAddress((request, response) => {
  const path = normalize(decodeURIComponent(new URL(request.url, "http://x").pathname));
  const sent = { ...headers["/*"], ...headers[path] };
  if (redirects.has(path)) {
    const [location, code] = redirects.get(path);
    response.writeHead(Number(code), { ...sent, location });
    response.end();
    return;
  }
  let file = join(dist, path);
  if (!existsSync(file) || !statSync(file).isFile()) file = join(dist, "index.html");
  response.writeHead(200, {
    ...sent,
    "content-type": TYPES[extname(file)] ?? "application/octet-stream",
  });
  response.end(readFileSync(file));
});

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
  ["phone-dark", { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, userAgent, colorScheme: "dark" }],
  ["laptop-dark", { viewport: { width: 1280, height: 800 }, colorScheme: "dark" }],
];
// What the page without a computer says to run there.
const GET = "curl -fsSL https://app.talialabs.dev/get | sh";
const FIRST = [`$${GET}`, "$talia connect",
  "Skip the install if you already have talia.", "Or download the desktop app"];
const expected = /clerk|talia\.invalid|relay\.talialabs\.dev|ERR_FAILED|ERR_NAME_NOT_RESOLVED|failed_to_load_clerk/i;

mkdirSync(pictures, { recursive: true });
const browser = await chromium.launch({ args });
const problems = [];
// The sizes at the same time, and beside what comes below: most of it is waiting.
const pages = Promise.all(SIZES.map(async ([size, device]) => {
  for (const [name, path] of size.endsWith("-dark") ? PAGES.slice(0, 1) : PAGES) {
    const context = await browser.newContext(device);
    await context.route(
      (url) => url.origin !== base,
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
    if (name === "home") {
      const said = text.replace(/\s+/g, " ").replaceAll("$ ", "$");
      for (const words of FIRST) if (!said.includes(words)) problems.push(`${size} ${name}: it does not say: ${words}`);
      // Who reads it on a phone types it at the computer: it may break, and nothing of it may be cut off.
      const isWhole = await page.evaluate((line) => {
        const shown = [...document.querySelectorAll("span")].filter((one) => one.textContent.endsWith(line));
        return shown.length > 0 && shown.every((one) => {
          const { left, right } = one.getBoundingClientRect();
          return one.scrollWidth <= one.clientWidth && left >= 0 && right <= document.documentElement.clientWidth;
        });
      }, GET);
      if (!isWhole) problems.push(`${size} ${name}: the install line is cut off`);
      if (/powershell/i.test(said)) problems.push(`${size} ${name}: a line for Windows, which talia has no version for`);
    }
    await context.close();
  }
}));
// The install line's address leads to the script on GitHub, and the page does not answer in its place.
const SCRIPT = "302 https://raw.githubusercontent.com/talialabs/talia/main/scripts/get no-store";
for (const path of ["/get", "/get/"]) {
  const answer = await fetch(local + path, { redirect: "manual" });
  const said = [answer.status, answer.headers.get("location"), answer.headers.get("cache-control")].join(" ");
  console.log(`--- ${path}: ${said}`);
  if (said !== SCRIPT) problems.push(`${path} answers "${said}"`);
}
if (!existsSync(join(here, "../../scripts/get"))) problems.push("scripts/get is not where the install line leads");
// What a phone draws on its home screen.
const { icons } = JSON.parse(readFileSync(join(dist, "manifest.webmanifest"), "utf8"));
for (const { src } of icons) if (!existsSync(join(dist, src))) problems.push(`the manifest names ${src}, which is not there`);
if (!icons.some(({ purpose }) => purpose === "maskable")) problems.push("no icon that Android can cut");

// As much of Clerk's script as the page asks of it here.
const SIGNED_IN = `(() => {
  const user = { id: "user_1", organizationMemberships: [], primaryEmailAddress: { emailAddress: "robin@example.org" } };
  const session = { id: "sess_1", status: "active", user, getToken: async () => "a-token",
    lastActiveToken: { jwt: { claims: { sub: "user_1", sid: "sess_1" } } } };
  const resources = { client: { sessions: [session] }, session, user, organization: null };
  const nothing = () => () => {};
  const listeners = new Set();
  window.__internal_ClerkUICtor = class {};
  window.Clerk = new Proxy({
    ...resources, __internal_lastEmittedResources: resources, loaded: false, status: "loading", version: "0.0.0", then: undefined,
    async load() { this.loaded = true; this.status = "ready"; },
    addListener(listener) { listeners.add(listener); listener(resources); return () => listeners.delete(listener); },
    // With a callback Clerk goes nowhere, and tells the page that nobody is signed in any more.
    async signOut(after) {
      if (typeof after !== "function") throw new Error("the page would be left");
      await after();
      const out = { client: { sessions: [] }, session: null, user: null, organization: null };
      Object.assign(window.Clerk, out, { __internal_lastEmittedResources: out });
      for (const listener of listeners) listener(out);
    },
    // The account window, open at once and with one of the page's own pages in it.
    mountUserButton(node, { userProfileProps }) {
      if (document.getElementById("account-window")) return;
      const opened = document.body.appendChild(document.createElement("div"));
      opened.id = "account-window";
      opened.style = "position: fixed; inset: 0; z-index: 100; overflow: auto; padding: 24px; background: var(--popover)";
      userProfileProps.customPages.find(({ url }) => url === "apps").mount(opened);
    },
    unmountUserButton() {},
    openSignIn(options) { window.signInOpened = [...(window.signInOpened ?? []), options]; },
    on(name, listener, options) { if (name === "status" && options?.notify) listener("ready"); },
  }, { get: (clerk, name) => (name in clerk ? clerk[name] : typeof name === "string" && /^(mount|unmount|open|close|off|__internal)/.test(name) ? nothing : undefined) });
})();`;
// `waits`: the command's page waits for "Continue" (patches/06), the app's goes on by itself unless it asks
// for another account (patches/08). `another`: that is what is pressed, and the way is the one the sign-in gets.
// `service`: what the account's service answers to the app's key. `refused`: the page says so, and only then is it asked where it went.
const KEY = "k".repeat(43);
const CODE = "c".repeat(43);
const sentTo = async (rest, waits, another = false, service = { status: 404 }, refused = false) => {
  const context = await browser.newContext();
  let target;
  await context.route(
    (url) => url.origin !== base,
    (route) => {
      const url = new URL(route.request().url());
      if (url.pathname.startsWith("/npm/@clerk/")) {
        return route.fulfill({ contentType: "text/javascript", body: SIGNED_IN });
      }
      if (url.pathname === "/v1/client/app-sign-ins") {
        const asked = route.request();
        if (asked.method() !== "POST" || asked.postDataJSON()?.key !== KEY) problems.push(`${rest}: /connect tells the service another key`);
        return route.fulfill({ ...service, headers: { "access-control-allow-origin": "*" } });
      }
      if (url.pathname !== "/oauth/authorize") return route.abort();
      target = url.searchParams;
      return route.fulfill({ contentType: "text/plain", body: "Clerk" });
    },
  );
  const page = await context.newPage();
  await page.goto(`${base}/connect#state=abc&challenge=def&${rest}`);
  if (waits) {
    const button = page.getByRole("button", { name: "Continue" });
    await button.waitFor();
    const words = await page.evaluate(() => document.body.innerText);
    for (const text of [waits.says, "Signed in as robin@example.org"]) if (!words.includes(text)) problems.push(`${rest}: /connect does not say: ${text}`);
    await page.waitForTimeout(1_000);
    if (target) problems.push(`${rest}: /connect goes on before anybody could read`);
    await page.screenshot({ path: join(pictures, `laptop-${waits.picture}.png`) });
    if (another) {
      await page.getByRole("button", { name: "Use another account" }).click();
      await page.getByRole("button", { name: "Sign in" }).waitFor();
      await page.waitForTimeout(1_000);
      const opened = await page.evaluate(() => window.signInOpened ?? []);
      if (target) problems.push(`${rest}: /connect goes on without the other account`);
      if (opened.length !== 1) problems.push(`${rest}: the sign-in opened ${opened.length} times`);
      await context.close();
      return opened[0] && new URL(opened[0].forceRedirectUrl).searchParams;
    }
    await button.click();
  }
  if (refused) await page.getByText("This connect link is incomplete").waitFor();
  if (service.status === 503) {
    await page.getByText("Could not reach Talia Connect").waitFor();
    await page.screenshot({ path: join(pictures, "laptop-app-unreached.png") });
  }
  // Where no way on is expected, less has to do.
  const most = refused || service.status === 503 ? 6_000 : 20_000;
  for (let waited = 0; !target && waited < most; waited += 250) await page.waitForTimeout(250);
  await context.close();
  return target;
};
const ofCommand = { says: "only on the computer where you ran “talia connect”", picture: "cli-signed-in" };
const ofApp = { says: "Only go on if you have just pressed “Use another account” in the Talia app.", picture: "app-another-account" };
const waysOn = async () => {
  const command = await sentTo("port=4000", ofCommand);
  const app = await sentTo("port=34339&client=app");
  const choosing = "port=34339&client=app&choose=1";
  if (command?.get("client_id") === app?.get("client_id")) problems.push("/connect: one client id for both");
  for (const [who, target, port] of [
    ["the command", command, 4000],
    ["the command, another account", await sentTo("port=4000", ofCommand, true), 4000],
    ["the app", app, 34339],
    ["the app, asked and stayed", await sentTo(choosing, ofApp), 34339],
    ["the app, another account", await sentTo(choosing, ofApp, true), 34339],
  ]) {
    console.log(`--- signed in, ${who} is sent on with ${target}`);
    const right =
      target?.get("client_id") &&
      target.get("redirect_uri") === `http://127.0.0.1:${port}/callback` &&
      target.get("state") === "abc" &&
      target.get("code_challenge") === "def";
    // Clerk is to ask the person in the app's case: any program here can open this address in its name.
    if ((target?.get("prompt") === "consent") !== who.startsWith("the app")) problems.push(`/connect: the prompt for ${who}`);
    if (target?.get("client_id") !== (who.startsWith("the app") ? app : command)?.get("client_id")) problems.push(`/connect: the client id for ${who}`);
    if (!right) problems.push(`/connect does not send ${who} on as it should`);
  }
};
// The app's key: with a code, with a service from before it knew the apps, and with one that is away.
const withAKey = async () => {
  const withKey = `port=34339&key=${KEY}&client=app`;
  const known = { status: 200, contentType: "application/json", body: JSON.stringify({ code: CODE }) };
  for (const [service, state] of [[known, `abc.${CODE}`], [{ status: 404 }, "abc"], [{ status: 503 }, undefined]]) {
    const got = (await sentTo(withKey, undefined, false, service))?.get("state");
    if (got !== state) problems.push(`/connect with a key and a service that says ${service.status} sends on ${got}`);
  }
};
const refused = async () => {
  for (const rest of ["port=34341&client=app", "port=34341&client=app&choose=1", "port=34338&client=another", "port=34338&client="]) {
    if (await sentTo(rest, undefined, false, undefined, true)) problems.push(`/connect sends somebody on with ${rest}`);
  }
};
// "Apps" in the account window (patches/11): a lost computer is signed out, and what is said about the others.
const ago = (days) => new Date(Date.now() - days * 86_400_000).toISOString();
const signIn = (key, name, system, more) => (
  { key: key.repeat(43), name, system, firstUsedAt: ago(60), lastUsedAt: ago(0.1), confirmed: true, endedAt: null, ...more });
const appsWindow = async () => {
  for (const [size, language, sees, press, asks, out] of [
    ["laptop", "en", "If a computer is lost", "Sign out", "until somebody signs in there again (older versions after an update): Workshop", "Has to be signed in again. An older version has to be updated first."],
    ["phone-dark", "en", "is signed in to your account", "Sign out", "it can open no more machines, until somebody signs in there again.", "Signed out"],
    ["phone", "de", "Computer, auf denen die Talia-App in deinem Konto angemeldet ist.", "Abmelden", "kann sie keine Rechner mehr öffnen, bis sich dort jemand neu anmeldet.", "Muss neu angemeldet werden. Eine ältere Version muss vorher aktualisiert werden."],
  ]) {
    const apps = [
      signIn("a", "Study", "macOS 15.6"),
      signIn("b", "Travel laptop", "macOS 26.1", { firstUsedAt: ago(0.2), lastUsedAt: ago(0.05) }),
      signIn("c", "Workshop", "Ubuntu 24.04", { lastUsedAt: ago(9), confirmed: false }),
    ];
    const context = await browser.newContext(SIZES.find(([name]) => name === size)[1]);
    await context.addInitScript((settings) => localStorage.setItem("t3code:client-settings:v1", settings), JSON.stringify({ language }));
    await context.route((url) => url.origin !== base, (route) => {
      const { pathname } = new URL(route.request().url());
      if (pathname.startsWith("/npm/@clerk/")) return route.fulfill({ contentType: "text/javascript", body: SIGNED_IN });
      if (!pathname.startsWith("/v1/client/app-sign-ins")) return route.abort();
      const isEnd = route.request().method() === "DELETE";
      if (isEnd) apps.find(({ key }) => pathname.endsWith(`/${key}`)).endedAt = ago(0);
      return route.fulfill({ contentType: "application/json", headers: { "access-control-allow-origin": "*" }, body: JSON.stringify(isEnd ? { ok: true } : { apps }) });
    });
    const page = await context.newPage();
    page.on("pageerror", (error) => problems.push(`apps, ${size}: ${error.message}`));
    await page.goto(`${base}/settings/about`);
    const opened = page.locator("#account-window");
    const picture = (name) => page.screenshot({ path: join(pictures, `${size}-apps-${name}.png`) });
    try {
      await opened.getByText(sees).first().waitFor();
      await picture("list");
      const row = opened.locator("li", { hasText: "Travel laptop" });
      await row.getByText(language === "de" ? "Neu" : "New", { exact: true }).waitFor();
      await row.locator("button").first().click();
      await row.getByText(asks).waitFor();
      await page.waitForTimeout(500);
      if (apps.some(({ endedAt }) => endedAt)) problems.push(`apps, ${size}: signed out before the question was answered`);
      await picture("question");
      await row.locator("button", { hasText: new RegExp(`^${press}$`) }).last().click();
      await opened.getByText(out, { exact: true }).first().waitFor();
      await page.waitForTimeout(500);
      await picture("signed-out");
      console.log(`--- apps, ${size}, ${language}\n${await opened.innerText()}`);
      if (apps.map(({ endedAt }) => Boolean(endedAt)).join() !== "false,true,false") problems.push(`apps, ${size}: another app was signed out`);
      if (await opened.evaluate((one) => one.scrollWidth > one.clientWidth)) problems.push(`apps, ${size}: it is wider than the window`);
    } catch (error) {
      await picture("wrong");
      problems.push(`apps, ${size}, ${language}: ${error.message}`);
    }
    await context.close();
  }
};
// Our texts (texts.mjs), as they are and in another language.
const ourTexts = async () => {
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
    ["de", "port=34338&client=app&choose=1", "wenn du gerade in der Talia-App auf „Use another account“ geklickt hast."],
    ["de", "port=80&client=app", "Klicke in der Talia-App erneut auf „Sign in“."],
  ]) {
    const context = await browser.newContext();
    await context.route((url) => url.origin !== base, (route) => route.abort());
    await context.addInitScript((settings) => localStorage.setItem("t3code:client-settings:v1", settings), JSON.stringify({ language }));
    const page = await context.newPage();
    await page.goto(`${base}/connect#state=abc&challenge=abc&${rest}`);
    // As long as it takes beside all the rest.
    let words = "";
    for (let waited = 0; waited < 20_000 && !texts.every((text) => words.includes(text)); waited += 250) {
      await page.waitForTimeout(250);
      words = await page.evaluate(() => document.body.innerText);
    }
    console.log(`--- ${language}, ${rest}\n${words}`);
    for (const text of texts) if (!words.includes(text)) problems.push(`${language}, ${rest}: it does not say: ${text}`);
    await context.close();
  }
};
await Promise.all([pages, waysOn(), withAKey(), refused(), appsWindow(), ourTexts()]);
await browser.close();
close();
if (problems.length > 0) {
  for (const problem of problems) console.error(problem);
  console.error(`look.mjs: ${problems.length} problems that are not about Clerk or the service`);
  process.exit(1);
}
console.log(`look.mjs: pictures in ${pictures}`);
