// Tries the notices on a phone: the built page in a headless browser at a phone's size, against a
// talia on this machine with made-up data. Made up here are:
//   - the push service: a headless browser has none;
//   - Clerk and the account service: they list this talia, and hand out a pairing code of it. So the
//     page reaches it as a machine of the account, with a key of its own (DPoP), at an https address
//     that leads to it;
//   - what the machine says about notices, because a talia that is in no account has no key for them.
//     Each request goes to the real one first, whose sign-in has to let it through.
// Nothing outside this machine is reached.
//
//   . scripts/upstream-env.sh && node connect/page/try-notices.mjs <talia's address> <folder of pictures> <pairing codes>
//     [path of a thread on it] [built page]
//
// The pairing codes are three of `talia auth pairing create --json`, with commas between them, of a
// talia with a home of its own. try-notices.sh starts one, and does all of this. TALIA_CONNECT_RELAY_URL is the
// one that the page was built with.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync } from "node:fs";
import { createServer, request as ask } from "node:http";
import { createServer as createSecureServer } from "node:https";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, extname, join, normalize } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const [talia, pictures, codes, threadPath = "/made-up/thread", dist = join(here, "dist")] = process.argv.slice(2);
if (!talia || codes?.split(",").length !== 3) throw new Error("try-notices.mjs <talia's address> <folder of pictures> <three pairing codes>");
const [pairing, ...credentials] = codes.split(",");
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

// The way to the machine that the account service would have made: https outside, this talia behind it.
const certificates = mkdtempSync(join(tmpdir(), "try-notices-"));
execFileSync("openssl", ["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2",
  "-subj", "/CN=studio.talia.invalid", "-keyout", join(certificates, "key"), "-out", join(certificates, "certificate")], { stdio: "ignore" });
const tls = { key: readFileSync(join(certificates, "key")), cert: readFileSync(join(certificates, "certificate")) };
rmSync(certificates, { recursive: true });
const onward = ({ method, url, headers }) => ask(new URL(url, talia), { method, headers: { ...headers, "x-forwarded-proto": "https" } });
const tunnel = createSecureServer(tls, (request, response) => {
  const inner = onward(request);
  inner.on("response", (answer) => { response.writeHead(answer.statusCode, answer.headers); answer.pipe(response); });
  inner.on("error", () => response.destroy());
  request.pipe(inner);
});
tunnel.on("upgrade", (request, socket, head) => {
  const inner = onward(request);
  inner.on("upgrade", (answer, far, first) => {
    socket.write(`HTTP/1.1 101 Switching Protocols\r\n${answer.rawHeaders.map((one, at) => (at % 2 ? `${one}\r\n` : `${one}: `)).join("")}\r\n`);
    if (first.length) socket.write(first);
    if (head.length) far.write(head);
    far.on("error", () => socket.destroy()).pipe(socket);
    socket.on("error", () => far.destroy()).pipe(far);
  });
  inner.on("response", () => socket.destroy()).on("error", () => socket.destroy());
  inner.end();
});
await new Promise((listening) => tunnel.listen(0, "127.0.0.1", listening));
const MACHINE = `https://studio.talia.invalid:${tunnel.address().port}`;
const descriptor = await (await fetch(new URL("/.well-known/t3/environment", talia))).json();

const problems = [];
const check = (what, right) => {
  console.log(`${right ? "ok " : "NO "} ${what}`);
  if (!right) problems.push(what);
};
const ANDROID = "Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";
const PHONE = { viewport: { width: 390, height: 844 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true, userAgent: ANDROID, ignoreHTTPSErrors: true };
const browser = await chromium.launch({ args: ["--host-resolver-rules=MAP studio.talia.invalid 127.0.0.1, MAP * ~NOTFOUND, EXCLUDE 127.0.0.1"] });
const context = await browser.newContext(PHONE);

// As much of Clerk's script as the page asks of it, with somebody signed in who can sign out.
const CLERK = `(() => {
  const user = { id: "user_1", organizationMemberships: [] };
  const session = { id: "sess_1", status: "active", user, getToken: async () => "made-up", lastActiveToken: { jwt: { claims: { sub: "user_1", sid: "sess_1" } } } };
  const listeners = new Set();
  const signedIn = !localStorage.getItem("test:signed-out");
  const nobody = { client: { id: "client_1", sessions: [] }, session: null, user: null, organization: null };
  let now = signedIn
    ? { client: { id: "client_1", sessions: [session] }, session, user, organization: null }
    : nobody;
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
    // As Clerk 6.50 does it: with a callback it stays on the page and tells it. Without one the page
    // is loaded anew, and the old one never hears of it.
    async signOut(after) {
      localStorage.setItem("test:signed-out", "1");
      if (typeof after !== "function") return void (location.href = "/");
      await after();
      now = nobody;
      for (const listener of listeners) listener(now);
    },
  };
  window.Clerk = new Proxy(clerk, { get: (all, name) => (name in all ? all[name] : typeof name === "string" && /^(mount|unmount|open|close|off|__internal)/.test(name) ? nothing : undefined) });
})();`;
const outside = (url) => url.hostname !== "127.0.0.1" && url.hostname !== "studio.talia.invalid";
await context.route(outside, (route) =>
  new URL(route.request().url()).pathname.startsWith("/npm/@clerk/")
    ? route.fulfill({ contentType: "text/javascript", body: CLERK })
    : route.abort());

// The account service, with this one machine. At the address that the page was built with.
const SERVICE = new URL(process.env.TALIA_CONNECT_RELAY_URL ?? "https://relay.talia.invalid").hostname;
const ANYWHERE = { "access-control-allow-origin": "*", "access-control-allow-headers": "*, authorization", "access-control-allow-methods": "*" };
const endpoint = { httpBaseUrl: `${MACHINE}/`, wsBaseUrl: `${MACHINE.replace("https", "wss")}/`, providerKind: "cloudflare_tunnel" };
const { environmentId: studio, label } = descriptor;
await context.route((url) => url.hostname === SERVICE, (route) => {
  const request = route.request();
  const path = new URL(request.url()).pathname;
  const json = (body, status = 200) => route.fulfill({ status, headers: ANYWHERE, json: body });
  if (request.method() === "OPTIONS") return route.fulfill({ status: 204, headers: ANYWHERE });
  if (path === "/v1/environments") return json({ environments: [{ environmentId: studio, label, endpoint, linkedAt: "2026-01-01T00:00:00.000Z" }] });
  if (path === "/v1/client/dpop-token") {
    const { scope } = Object.fromEntries(new URLSearchParams(request.postData() ?? ""));
    return json({ access_token: "made-up", issued_token_type: "urn:ietf:params:oauth:token-type:access_token", token_type: "DPoP", expires_in: 3600, scope });
  }
  if (path.endsWith("/status")) return json({ environmentId: studio, endpoint, status: "online", checkedAt: new Date().toISOString(), descriptor });
  if (path.endsWith("/connect") && credentials.length > 0) {
    return json({ environmentId: studio, endpoint, credential: credentials.shift(), expiresAt: new Date(Date.now() + 60_000).toISOString() });
  }
  return json({}, 404);
});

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
    unsubscribe: async () => {
      if (localStorage.getItem("test:offline")) throw new Error("no push service");
      localStorage.removeItem(KEPT);
      return true;
    },
  });
  PushManager.prototype.getSubscription = async () => (read() ? subscription(read()) : null);
  PushManager.prototype.subscribe = async ({ applicationServerKey }) => {
    const count = Number(localStorage.getItem("test:made") ?? 0) + 1;
    localStorage.setItem("test:made", String(count));
    localStorage.setItem(KEPT, JSON.stringify({ endpoint: `https://push.invalid/${count}`, key: applicationServerKey }));
    return subscription(read());
  };
});
// The machine's answers once it can send, as docs/design/as-built/talia-connect.md has them. What it
// says about the sign-in and the form of a request is the real one's: 401, 403, 400 and 415.
const KEY = Buffer.concat([Buffer.from([4]), Buffer.alloc(64, 7)]).toString("base64url");
let canSend = false;
let kept = null;
const asked = [];
const really = (request) => new Promise((resolve, reject) => {
  const inner = onward({ method: request.method(), url: new URL(request.url()).pathname, headers: { ...request.headers(), host: new URL(MACHINE).host } });
  inner.on("error", reject).on("response", (answer) => { answer.resume(); resolve(answer.statusCode); });
  inner.end(request.postData() ?? undefined);
});
await context.route(/\/api\/connect\/notices/, async (route) => {
  const request = route.request();
  if (request.method() === "OPTIONS") return route.fulfill({ status: 204, headers: ANYWHERE });
  const what = `${request.method()} ${new URL(request.url()).pathname.replace("/api/connect/notices", "") || "/"}`;
  if (!canSend) { asked.push([what, request.postData()]); return route.continue(); }
  const json = (body, status = 200) => route.fulfill({ status, headers: ANYWHERE, json: body });
  // Not the made-up push address: the real one refuses it.
  const status = what === "POST /" ? "not asked" : await really(request);
  const signed = /^DPoP ./.test(request.headers().authorization ?? "") && Boolean(request.headers().dpop);
  check(`${what}: signed with the phone's key, and let in (${status})`, signed && ![400, 401, 403, 404, 415].includes(status));
  asked.push([what, request.postData()]);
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
  for (let waited = 0; !(right = await test()) && waited < patience; waited += 200) await new Promise((later) => setTimeout(later, 200));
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

await page.goto(`${base}/settings/general`);
await toggle.waitFor({ timeout: 20_000 });
await page.waitForTimeout(6000);
await picture("off");

// 1. The real answer of a machine that has no link of its own.
await toggle.click();
await until("a machine that is not linked is named, with what is missing", async () => (await words()).includes("Is not connected to Talia Connect."));
check("and the switch stays off", (await toggle.getAttribute("aria-checked")) === "false");
await picture("no-machine");

// 2. On, the option, the test.
canSend = true;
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

// 4. Signed out, without a push service at first: the machine is told all the same, by the new page
// that never was connected to it, and the address ends at the next opening.
await page.goto(`${base}/settings/general`);
await toggle.waitFor();
await page.waitForTimeout(3000);
check("still on after the page was opened anew", (await toggle.getAttribute("aria-checked")) === "true" && kept !== null);
await page.evaluate(() => { localStorage.setItem("test:offline", "1"); void window.Clerk.signOut(); });
await page.waitForURL((url) => !url.pathname.startsWith("/settings"));
await until("signed out and loaded anew, the machine forgets the phone", async () => kept === null);
const left = () => page.evaluate(() => localStorage.getItem("test:push"));
check("the address could not be ended yet", (await left()) !== null);
await page.evaluate(() => localStorage.removeItem("test:offline"));
await page.goto(`${base}/settings/general`);
await toggle.waitFor();
await until("and has ended at the next opening", async () => (await left()) === null);
check("and the switch is off", (await toggle.getAttribute("aria-checked")) === "false");

// 5. The other way to sign out: "Use another account" on /connect, which stays on that page.
await page.evaluate(() => localStorage.removeItem("test:signed-out"));
await page.goto(`${base}/settings/general`);
await toggle.waitFor();
await page.waitForTimeout(6000);
await toggle.click();
await until("signed in again, on again, with another address", async () => kept !== null && kept.address !== "https://push.invalid/1");
await page.goto(`${base}/connect#state=abc&challenge=def&port=4000`);
await page.getByRole("button", { name: "Use another account" }).click();
await until("another account on /connect: the machine forgets the phone", async () => kept === null);
await until("and the address has ended before anybody else signs in", async () => (await left()) === null && (await page.evaluate(() => window.__signInAsked)) !== undefined);

// 6. A tapped notice on a phone where nobody is signed in and no machine is known.
const stranger = "/00000000-0000-4000-8000-000000000001/00000000-0000-4000-8000-000000000002";
await page.goto(base + stranger);
await until("signed out, the address of a thread asks for the sign-in", async () => (await words()).includes("Sign in to open this thread"));
await picture("signed-out-thread");
await page.getByRole("button", { name: "Sign in", exact: true }).last().click();
check("and comes back to the thread", ((await page.evaluate(() => window.__signInAsked?.forceRedirectUrl)) ?? "").endsWith(stranger));
await context.close();

// 7. A phone that is only paired with a machine, and has nobody signed in.
const alone = await browser.newContext(PHONE);
await alone.route(outside, (route) =>
  new URL(route.request().url()).pathname.startsWith("/npm/@clerk/")
    ? route.fulfill({ contentType: "text/javascript", body: CLERK })
    : route.abort());
await alone.addInitScript(() => {
  localStorage.setItem("test:signed-out", "1");
  Object.defineProperty(Notification, "permission", { get: () => "granted" });
  Notification.requestPermission = async () => "granted";
});
const told = [];
alone.on("request", (request) => { if (request.url().includes("/api/connect/notices")) told.push(request.url()); });
const paired = await alone.newPage();
paired.setDefaultTimeout(8_000);
await paired.goto(`${base}/pair?host=${encodeURIComponent(talia)}#token=${pairing}`);
await paired.getByRole("button", { name: "Add backend" }).click();
await paired.getByText("Backend paired").waitFor();
await paired.goto(`${base}/settings/general`);
const its = paired.getByRole("switch", { name: "Notify me on this phone" });
await its.waitFor({ timeout: 20_000 });
await paired.waitForTimeout(3000);
await its.click();
const said = () => paired.evaluate(() => document.body.innerText);
await until("only paired: the page says that it takes the account", async () => (await said()).includes("Only machines in your Talia Connect account can send notices to a phone."));
check("only paired: it stays off, and the machine hears nothing", (await its.getAttribute("aria-checked")) === "false" && told.length === 0);
for (const colorScheme of ["light", "dark"]) {
  await paired.emulateMedia({ colorScheme });
  await paired.waitForTimeout(400);
  await paired.screenshot({ path: join(pictures, `only-paired-${colorScheme}.png`) });
}
// A thread that is not stored here, of a machine that is switched off: signing in would not open it.
await paired.goto(`${base}/settings/connections`);
await paired.getByLabel(`Switch off ${label}`).first().click();
await paired.getByLabel(`Switch on ${label}`).first().waitFor();
await paired.goto(`${base}/${studio}/not-stored-here`);
await until("a thread of a paired machine that is switched off is only unavailable", async () => (await said()).includes("Thread unavailable") && !(await said()).includes("Sign in to open"));
await alone.close();

// 8. Where it cannot work: an iPhone in Safari, and an old one.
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
tunnel.close();
tunnel.closeAllConnections();
if (problems.length > 0) {
  console.error(`try-notices.mjs: ${problems.length} not as it should be`);
  process.exit(1);
}
console.log(`try-notices.mjs: pictures in ${pictures}`);
