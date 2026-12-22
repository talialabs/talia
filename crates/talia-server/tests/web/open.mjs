// See `open`.
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { parseArgs } from "node:util";

import { createRoot, createSandbox, removeRoot } from "../../../../parity/lib/run/sandbox.mjs";
import { freePort, killEverything, startServer } from "../../../../parity/lib/run/server.mjs";
import { Calls } from "./calls.mjs";

const { values, positionals } = parseArgs({ allowPositionals: true, options: { out: { type: "string" } } });
if (positionals.length !== 1) {
  console.error("usage: open <talia binary | upstream> [--out <directory>]");
  process.exit(2);
}
const upstream = process.env.TALIA_UPSTREAM;
const app = process.env.TALIA_WEB_APP;
const isUpstream = positionals[0] === "upstream";
const program = isUpstream
  ? "node {upstream}/apps/server/src/bin.ts serve"
  : `'${resolve(positionals[0])}' serve --static-dir '${app}'`;
const command = `${program} --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}`;
const out = resolve(values.out ?? mkdtempSync(join(tmpdir(), "talia-web-")));
mkdirSync(out, { recursive: true });

// Playwright is a dependency of upstream's web app.
const { chromium } = createRequire(join(upstream, "apps", "web", "package.json"))("playwright");

/** The newest headless browser of Playwright's cache; its own version may not be there. */
function installedBrowser() {
  const cache = process.env.PLAYWRIGHT_BROWSERS_PATH ?? join(homedir(), ".cache", "ms-playwright");
  const revision = (name) => Number(name.split("-").at(-1));
  const found = readdirSync(cache)
    .filter((name) => /^chromium_headless_shell-\d+$/.test(name))
    .sort((a, b) => revision(b) - revision(a))
    .flatMap((name) => ["linux64", "linux"].map((system) => join(cache, name, `chrome-headless-shell-${system}`, "chrome-headless-shell")))
    .find(existsSync);
  if (!found) throw new Error(`no chromium_headless_shell in ${cache}`);
  return found;
}

const root = createRoot();
let browser;
let server;
const finish = async (code) => {
  await browser?.close().catch(() => {});
  await server?.stop();
  killEverything();
  removeRoot(root);
  process.exit(code);
};
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) process.on(signal, () => void finish(130));

const calls = new Calls();
const problems = [];
try {
  const sandbox = createSandbox(root, "web");
  server = await startServer({ command, upstream, sandbox, port: await freePort() });
  const { origin } = server;

  browser = await chromium.launch({
    executablePath: installedBrowser(),
    // A page that `route.fulfill` served has no address, and Chrome lets such a
    // page open no socket to this machine.
    args: isUpstream ? ["--disable-features=LocalNetworkAccessChecks"] : [],
  });
  const context = await browser.newContext({ viewport: { width: 1360, height: 860 } });
  // The app may only talk to the server under test.
  await context.route(
    (url) => /^https?:$/.test(url.protocol) && url.origin !== origin,
    (route) => {
      problems.push(`blocked   ${new URL(route.request().url()).origin}`);
      return route.abort();
    },
  );
  // Upstream's server runs from its sources, which hold no built web app.
  if (isUpstream) {
    await context.route(`${origin}/**`, (route) => {
      const { pathname } = new URL(route.request().url());
      const file = join(app, pathname);
      if (pathname !== "/" && existsSync(file)) return route.fulfill({ path: file });
      if (route.request().isNavigationRequest()) return route.fulfill({ path: join(app, "index.html") });
      return route.continue();
    });
  }
  const page = await context.newPage();
  const began = Date.now();
  page.on("websocket", (socket) => {
    calls.follow(socket);
    if (process.env.TALIA_WEB_TRACE) {
      const ticket = new URL(socket.url()).searchParams.get("wsTicket");
      const name = ticket ? `ticket …${ticket.slice(-6)}` : "no ticket";
      const say = (what) => console.log(`${String(Date.now() - began).padStart(6)} ms  socket ${what} (${name})`);
      say("opens");
      socket.on("socketerror", (error) => say(`fails: ${error}`));
      socket.on("close", () => say("closes"));
    }
  });
  page.on("requestfinished", async (request) => {
    if (!process.env.TALIA_WEB_TRACE || !request.url().includes("/api/auth/")) return;
    const status = (await request.response())?.status();
    console.log(`${String(Date.now() - began).padStart(6)} ms  ${request.method()} ${new URL(request.url()).pathname} ${status}`);
  });
  page.on("console", (message) => {
    if (message.type() === "error" || message.type() === "warning") {
      problems.push(`${message.type().padEnd(8)}  ${message.text().replace(/\?client\S*/, "?…").slice(0, 400)}`);
    }
  });
  page.on("pageerror", (error) => problems.push(`thrown    ${String(error.stack ?? error).slice(0, 600)}`));
  page.on("response", (response) => {
    if (response.status() < 400) return;
    problems.push(`HTTP ${response.status()}  ${response.request().method()} ${new URL(response.url()).pathname}`);
  });

  /** Until nothing has come or gone on the sockets for a while. */
  const settle = async (quiet = 2_500, most = 25_000) => {
    const until = Date.now() + most;
    await delay(quiet);
    while (Date.now() - calls.lastChange < quiet && Date.now() < until) await delay(100);
  };
  const shoot = async (name) => {
    await page.screenshot({ path: join(out, `${name}.png`) });
    const seen = (await page.locator("body").innerText()).replaceAll(/\s*\n\s*/g, " | ");
    console.log(`\n${name}: ${new URL(page.url()).pathname}\n  ${seen.slice(0, 500)}`);
  };

  await page.goto(`${origin}/pair#token=${server.token}`);
  await settle();
  await shoot("1-paired");
  await page.reload();
  await settle();
  await shoot("2-reloaded");
  await page.getByRole("button", { name: "Start", exact: true }).click();
  await settle();
  await shoot("3-started");
  await page.getByRole("button", { name: "Add project" }).last().click();
  await settle(1_500);
  await shoot("4-add-project");
  await page.getByRole("option", { name: /^Local folder/ }).click();
  await settle(1_500);
  const search = page.getByRole("dialog").getByRole("combobox");
  await search.fill(sandbox.project);
  await settle(1_500);
  await shoot("5-folder");
  console.log(await page.getByRole("dialog").ariaSnapshot().catch(String));
  await search.press("Enter");
  await settle();
  await shoot("6-project");
  console.log(await page.locator("body").ariaSnapshot().catch(String));
} catch (error) {
  problems.push(`the run stopped: ${error.stack}`);
}

console.log(`\ncalls over ${calls.sockets} sockets\n${calls.lines().map((line) => `  ${line}`).join("\n")}`);
const counted = new Map();
for (const problem of problems) counted.set(problem, (counted.get(problem) ?? 0) + 1);
console.log(`\nconsole and HTTP\n${[...counted].map(([line, count]) => `  ${line}${count > 1 ? `  ×${count}` : ""}`).join("\n")}`);
writeFileSync(join(out, "calls.json"), JSON.stringify(calls.list, null, 2));
if (server) writeFileSync(join(out, "server.log"), readFileSync(join(root, "web", "server.log")));
console.log(`\npictures, calls and the server's log: ${out}`);
await finish(0);
