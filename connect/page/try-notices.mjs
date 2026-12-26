// Tries the notices on a phone: the built page in a headless browser at a phone's size, against a
// talia on this machine with made-up data. The browser has no push service: its address is made up
// here, and so is what a machine in an account answers, because a talia that is in none has no key.
// Everything else is real: the page, its service worker, the pairing, the sign-in of each request.
// Nothing outside this machine is reached, and talia is never told an address.
//
//   . scripts/upstream-env.sh && node connect/page/try-notices.mjs <talia's address> <folder of pictures> <pairing code>
//     [path of a thread on it] [built page]
//
// The pairing code is one of `talia auth pairing create --json`, of a talia with a home of its own.
import { existsSync, mkdirSync, readFileSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { dirname, extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const [talia, pictures, code, threadPath = "/made-up/thread", dist = join(here, "dist")] = process.argv.slice(2);
if (!talia || !code) throw new Error("try-notices.mjs <talia's address> <folder of pictures> <pairing code>");
const { chromium } = createRequire(join(process.env.TALIA_UPSTREAM, "apps/web/package.json"))("playwright");
const TYPES = { ".css": "text/css", ".html": "text/html; charset=utf-8", ".js": "text/javascript", ".json": "application/json",
  ".mjs": "text/javascript", ".png": "image/png", ".svg": "image/svg+xml", ".wasm": "application/wasm",
  ".webmanifest": "application/manifest+json", ".woff2": "font/woff2" };
const server = createServer((request, response) => {
  let file = join(dist, normalize(decodeURIComponent(new URL(request.url, "http://x").pathname)));
  if (!existsSync(file) || !statSync(file).isFile()) file = join(dist, "index.html");
  response.writeHead(200, { "content-type": TYPES[extname(file)] ?? "application/octet-stream" });
  response.end(readFileSync(file));
});
await new Promise((listening) => server.listen(0, "127.0.0.1", listening));
const base = `http://127.0.0.1:${server.address().port}`;
mkdirSync(pictures, { recursive: true });

const problems = [];
const check = (what, right) => {
  console.log(`${right ? "ok " : "NO "} ${what}`);
  if (!right) problems.push(what);
};
const ANDROID = "Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";
const browser = await chromium.launch();
const context = await browser.newContext({ viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true, userAgent: ANDROID });

// As much of Clerk's script as the page asks of it, with somebody signed in who can sign out.
const CLERK = `(() => {
  const user = { id: "user_1", organizationMemberships: [] };
  const session = { id: "sess_1", status: "active", user, getToken: async () => null, lastActiveToken: { jwt: { claims: { sub: "user_1", sid: "sess_1" } } } };
  const listeners = new Set();
  const signedIn = !localStorage.getItem("test:signed-out");
  let now = signedIn
    ? { client: { id: "client_1", sessions: [session] }, session, user, organization: null }
    : { client: { id: "client_1", sessions: [] }, session: null, user: null, organization: null };
  const nothing = () => () => {};
  window.__internal_ClerkUICtor = class {};
  const clerk = {
    loaded: false, status: "loading", version: "0.0.0", then: undefined,
    get client() { return now.client; }, get session() { return now.session; }, get user() { return now.user; }, organization: null,
    get __internal_lastEmittedResources() { return now; },
    async load() { this.loaded = true; this.status = "ready"; },
    addListener(listener) { listeners.add(listener); listener(now); return () => listeners.delete(listener); },
    on(name, listener, options) { if (name === "status" && options?.notify) listener("ready"); },
    openSignIn(props) { window.__signInAsked = props; },
  };
  window.__signOut = () => {
    localStorage.setItem("test:signed-out", "1");
    now = { client: { id: "client_1", sessions: [] }, session: null, user: null, organization: null };
    for (const listener of listeners) listener(now);
  };
  window.Clerk = new Proxy(clerk, { get: (all, name) => (name in all ? all[name] : typeof name === "string" && /^(mount|unmount|open|close|off|__internal)/.test(name) ? nothing : undefined) });
})();`;
await context.route((url) => url.hostname !== "127.0.0.1", (route) =>
  new URL(route.request().url()).pathname.startsWith("/npm/@clerk/")
    ? route.fulfill({ contentType: "text/javascript", body: CLERK })
    : route.abort());

// What the browser's push service would do, and a person who allows it: this browser refuses by itself.
await context.addInitScript(() => {
  Object.defineProperty(Notification, "permission", { get: () => "granted" });
  Notification.requestPermission = async () => "granted";
  const KEPT = "test:push";
  const read = () => JSON.parse(localStorage.getItem(KEPT) ?? "null");
  const subscription = (kept) => ({
    endpoint: kept.endpoint,
    options: { applicationServerKey: Uint8Array.from(atob(kept.key.replaceAll("-", "+").replaceAll("_", "/")), (one) => one.charCodeAt(0)).buffer },
    toJSON: () => ({ endpoint: kept.endpoint, keys: { p256dh: "made-up", auth: "made-up" } }),
    unsubscribe: async () => { localStorage.removeItem(KEPT); return true; },
  });
  PushManager.prototype.getSubscription = async () => (read() ? subscription(read()) : null);
  PushManager.prototype.subscribe = async ({ applicationServerKey }) => {
    const count = Number(localStorage.getItem("test:made") ?? 0) + 1;
    localStorage.setItem("test:made", String(count));
    localStorage.setItem(KEPT, JSON.stringify({ endpoint: `https://push.invalid/${count}`, key: applicationServerKey }));
    return subscription(read());
  };
});
// A talia from before the capability was told: the page would call it outdated.
await context.routeWebSocket(/\/ws/, (socket) => {
  const upstream = socket.connectToServer();
  upstream.onMessage((message) =>
    socket.send(typeof message === "string" && !message.includes('"phoneNotices"')
      ? message.replace('"repositoryIdentity":true', '"repositoryIdentity":true,"phoneNotices":true')
      : message));
});

// The machine's answers once it is in an account, as docs/design/as-built/talia-connect.md has them.
const KEY = Buffer.concat([Buffer.from([4]), Buffer.alloc(64, 7)]).toString("base64url");
let inAccount = false;
let kept = null;
const asked = [];
await context.route(/\/api\/connect\/notices/, async (route) => {
  const request = route.request();
  if (request.method() === "OPTIONS") return route.continue();
  const what = `${request.method()} ${new URL(request.url()).pathname.replace("/api/connect/notices", "") || "/"}`;
  asked.push([what, request.postData()]);
  if (!inAccount) return route.continue();
  if (!request.headers().authorization) return route.fulfill({ status: 401, json: {} });
  const json = (body, status = 200) => route.fulfill({ status, headers: { "access-control-allow-origin": "*" }, json: body });
  if (what === "GET /") return json({ publicKey: KEY, on: kept !== null, onlyWhenNeeded: kept?.onlyWhenNeeded ?? false });
  if (what === "POST /") kept = JSON.parse(request.postData());
  if (what === "POST /off") kept = null;
  return json({ ok: true });
});

const page = await context.newPage();
page.setDefaultTimeout(8_000);
page.on("pageerror", (error) => { if (!/clerk/i.test(error.message)) check(`no error in the page: ${error.message}`, false); });
const words = () => page.evaluate(() => document.body.innerText);
const until = async (what, test, patience = 12_000) => {
  let right = false;
  for (let waited = 0; !(right = await test()) && waited < patience; waited += 200) await page.waitForTimeout(200);
  check(what, right);
};
const toggle = page.getByRole("switch", { name: "Notify me on this phone" });
const picture = async (name) => {
  for (const colorScheme of ["light", "dark"]) {
    await page.emulateMedia({ colorScheme });
    await page.waitForTimeout(400);
    await page.screenshot({ path: join(pictures, `${name}-${colorScheme}.png`) });
  }
};

await page.goto(`${base}/pair?host=${encodeURIComponent(talia)}#token=${code}`);
await page.getByRole("button", { name: "Add backend" }).click();
await page.getByText("Backend paired").waitFor();
await page.goto(`${base}/settings/general`);
await toggle.waitFor({ timeout: 20_000 });
await page.waitForTimeout(4000);
await picture("off");

// 1. The real answer of a machine that is in no account.
await toggle.click();
await until("a machine in no account is named, with what is missing", async () => (await words()).includes("Is not connected to Talia Connect."));
check("and the switch stays off", (await toggle.getAttribute("aria-checked")) === "false");
await picture("no-machine");

// 2. On, the option, the test.
inAccount = true;
await toggle.click();
await until("switched on, the machine has the address", async () => kept?.address === "https://push.invalid/1");
await until("and the switch shows it", async () => (await toggle.getAttribute("aria-checked")) === "true");
await page.getByRole("switch", { name: "Only when a thread needs you" }).click();
await until("the option reaches the machine", async () => kept?.onlyWhenNeeded === true);
await page.getByRole("button", { name: "Send a test notice" }).click();
await until("a test is asked for", async () => asked.some(([what]) => what === "POST /test") && (await words()).includes("Sent."));
await picture("on");

// 3. The worker: a push shows a notice, a tap opens the thread in the open page.
const worker = context.serviceWorkers().find((one) => one.url().endsWith("/notices-worker.js"));
check("the worker runs, and has nothing for the network", worker !== undefined);
const [environmentId, threadId] = threadPath.split("/").filter(Boolean).map(decodeURIComponent);
const shown = await worker.evaluate(async (message) => {
  const told = [];
  self.registration.showNotification = async (title, options) => void told.push({ title, ...options });
  for (const data of [message, "not JSON"]) self.dispatchEvent(new PushEvent("push", { data: typeof data === "string" ? data : JSON.stringify(data) }));
  await new Promise((later) => setTimeout(later, 300));
  return told;
}, { v: 1, environmentId, threadId, kind: "input", title: "Fix the date picker", line: "Input needed: made-up-project" });
check("a push shows its words", shown[0]?.title === "Fix the date picker" && shown[0]?.body === "Input needed: made-up-project");
check("one that cannot be read shows a notice too", shown[1]?.title === "Talia");
await worker.evaluate((data) => {
  const event = new ExtendableEvent("notificationclick");
  Object.defineProperty(event, "notification", { value: { close() {}, data } });
  self.dispatchEvent(event);
}, { environmentId, threadId });
await until("a tap opens the thread in the open page", async () => decodeURIComponent(new URL(page.url()).pathname) === `/${environmentId}/${threadId}`);
await until("the machine hears that it is open here", async () => asked.some(([what, body]) => what === "POST /looking" && body?.includes(threadId)));

// 4. Signed out: the browser's address ends, the machine is told, and stays off at the next opening.
await page.goto(`${base}/settings/general`);
await toggle.waitFor();
await page.waitForTimeout(3000);
check("still on after the page was opened anew", (await toggle.getAttribute("aria-checked")) === "true" && kept !== null);
await page.evaluate(() => window.__signOut());
await until("signed out, the machine forgets the phone", async () => kept === null);
await until("and the address has ended in the browser", async () => (await page.evaluate(() => localStorage.getItem("test:push"))) === null);
await until("and the switch is off", async () => (await toggle.getAttribute("aria-checked")) === "false");

// 5. A tapped notice on a phone where nobody is signed in and no machine is known.
const stranger = "/00000000-0000-4000-8000-000000000001/00000000-0000-4000-8000-000000000002";
await page.goto(base + stranger);
await until("signed out, the address of a thread asks for the sign-in", async () => (await words()).includes("Sign in to open this thread"));
await picture("signed-out-thread");
await page.getByRole("button", { name: "Sign in", exact: true }).last().click();
check("and comes back to the thread", ((await page.evaluate(() => window.__signInAsked?.forceRedirectUrl)) ?? "").endsWith(stranger));
await context.close();

// 6. Where it cannot work: an iPhone in Safari, and an old one.
for (const [name, version, text] of [["iphone-in-safari", "18_1", "Add to Home Screen"], ["old-iphone", "16_2", "This needs iOS 16.4 or later."]]) {
  const phone = await browser.newContext({ viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true,
    userAgent: `Mozilla/5.0 (iPhone; CPU iPhone OS ${version} like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/${version.replace("_", ".")} Mobile/15E148 Safari/604.1` });
  await phone.route((url) => url.hostname !== "127.0.0.1", (route) => route.abort());
  const view = await phone.newPage();
  await view.goto(`${base}/settings/general`);
  await view.getByRole("switch", { name: "Notify me on this phone" }).waitFor({ timeout: 20_000 });
  const said = await view.evaluate(() => document.body.innerText);
  check(`${name}: it says what to do`, said.includes(text));
  check(`${name}: and cannot be switched on`, await view.getByRole("switch", { name: "Notify me on this phone" }).isDisabled());
  for (const colorScheme of ["light", "dark"]) {
    await view.emulateMedia({ colorScheme });
    await view.waitForTimeout(400);
    await view.screenshot({ path: join(pictures, `${name}-${colorScheme}.png`) });
  }
  await phone.close();
}
await browser.close();
server.close();
if (problems.length > 0) {
  console.error(`try-notices.mjs: ${problems.length} not as it should be`);
  process.exit(1);
}
console.log(`try-notices.mjs: pictures in ${pictures}`);
