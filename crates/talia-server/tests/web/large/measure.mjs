// What a person waits for on a large home, on talia or on upstream's server:
// starting, the list of threads, opening a very long thread, scrolling and
// jumping in it, sending into it, searching, and the server's memory.
//
//   node measure.mjs <folder> --base <home> (--binary <talia> | --upstream) [--turns 2000] [--out <dir>]
//
// <folder> is what `seed.mjs` and `grow.mjs` made; <home> a copy of its
// origin/base, or for talia what `talia import` made of it. TALIA_WEB_APP is the
// built web app and TALIA_UPSTREAM upstream's checkout. Prints one line of JSON,
// with the server's processor time over all of it and in each step.
import { existsSync, mkdirSync, readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { parseArgs } from "node:util";

import { freePort, killEverything, startServer } from "../../../../../parity/lib/run/server.mjs";

const { positionals, values } = parseArgs({
  allowPositionals: true,
  options: {
    base: { type: "string" },
    binary: { type: "string" },
    upstream: { type: "boolean", default: false },
    turns: { type: "string", default: "2000" },
    look: { type: "string", default: "upstream" },
    out: { type: "string" },
  },
});
const folder = resolve(positionals[0]);
const origin = join(folder, "origin");
const base = resolve(values.base);
const turns = Number(values.turns);
const upstream = process.env.TALIA_UPSTREAM;
const app = resolve(process.env.TALIA_WEB_APP);
const isUpstream = values.upstream;
const out = resolve(values.out ?? join(folder, isUpstream ? "out-upstream" : "out-talia"));
mkdirSync(out, { recursive: true });
const env = {
  ...JSON.parse(readFileSync(join(origin, "env.json"), "utf8")),
  PARITY_SANDBOX: join(folder, isUpstream ? "run-upstream" : "run-talia"),
  PARITY_BEAT_MS: "10",
  // Upstream runs from its sources here: this spares it compiling them on every start.
  NODE_COMPILE_CACHE: join(folder, "compile-cache"),
};
const sandbox = { dir: env.PARITY_SANDBOX, env, base, project: join(origin, "project"), serverLog: join(out, "server.log") };
const program = isUpstream
  ? "node {upstream}/apps/server/src/bin.ts serve"
  : `'${resolve(values.binary)}' serve --static-dir '${app}'`;
const command = `${program} --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}`;
const port = await freePort();

process.on("exit", killEverything);
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(1));

const { chromium } = createRequire(join(upstream, "apps", "web", "package.json"))("playwright");
function installedBrowser() {
  const cache = process.env.PLAYWRIGHT_BROWSERS_PATH ?? join(homedir(), ".cache", "ms-playwright");
  const revision = (name) => Number(name.split("-").at(-1));
  return readdirSync(cache)
    .filter((name) => /^chromium_headless_shell-\d+$/.test(name))
    .sort((a, b) => revision(b) - revision(a))
    .flatMap((name) => ["linux64", "linux"].map((system) => join(cache, name, `chrome-headless-shell-${system}`, "chrome-headless-shell")))
    .find(existsSync);
}

/** The server's own processes: everything of this run but the scripted agents. */
function processes() {
  const marker = `PARITY_SANDBOX=${sandbox.dir}`;
  return readdirSync("/proc").flatMap((pid) => {
    if (!/^\d+$/.test(pid) || Number(pid) === process.pid) return [];
    try {
      if (!readFileSync(`/proc/${pid}/environ`, "utf8").split("\0").includes(marker)) return [];
      const command = readFileSync(`/proc/${pid}/cmdline`, "utf8").replaceAll("\0", " ");
      if (/fake-claude|^\/bin\/sh /.test(command)) return [];
      const status = readFileSync(`/proc/${pid}/status`, "utf8");
      const read = (name) => Number(new RegExp(`${name}:\\s+(\\d+) kB`).exec(status)?.[1] ?? 0) / 1024;
      // Fields 14 and 15, after the name, which may hold spaces; a tick is 10 ms.
      const times = readFileSync(`/proc/${pid}/stat`, "utf8").split(") ").at(-1).split(" ");
      const cpu = (Number(times[11]) + Number(times[12])) / 100;
      return [{ pid, command: command.slice(0, 80), now: read("VmRSS"), peak: read("VmHWM"), cpu }];
    } catch {
      return [];
    }
  });
}
const memory = () => {
  const all = processes();
  const sum = (of) => Math.round(all.reduce((total, one) => total + one[of], 0));
  return { now: sum("now"), peak: sum("peak"), processes: all.length };
};
/** Processor seconds, of the servers already stopped and the running one. */
let spent = 0;
let mark = 0;
const processorTime = () => spent + processes().reduce((total, one) => total + one.cpu, 0);
/** What was spent since the last call. */
const step = (name) => {
  const now = processorTime();
  results[`${name}: processor time (s)`] = Math.round((now - mark) * 100) / 100;
  mark = now;
};
const stop = async () => {
  spent = processorTime();
  await server.stop();
};

const results = { server: isUpstream ? "upstream" : "talia" };
const log = (name, value) => {
  results[name] = value;
  console.error(`${name}: ${JSON.stringify(value)}`);
};
const median = (all) => [...all].sort((a, b) => a - b)[Math.floor(all.length / 2)];
const since = (from) => Math.round(performance.now() - from);

const browser = await chromium.launch({
  executablePath: installedBrowser(),
  args: isUpstream ? ["--disable-features=LocalNetworkAccessChecks"] : [],
});
const context = async (cookies) => {
  const made = await browser.newContext({ viewport: { width: 1360, height: 860 } });
  made.setDefaultTimeout(180_000);
  if (cookies) await made.addCookies(cookies);
  if (isUpstream) {
    await made.route(`http://127.0.0.1:${port}/**`, (route) => {
      const { pathname } = new URL(route.request().url());
      const file = join(app, pathname);
      if (pathname !== "/" && existsSync(file)) return route.fulfill({ path: file });
      if (route.request().isNavigationRequest()) return route.fulfill({ path: join(app, "index.html") });
      return route.continue();
    });
  }
  return made;
};
/** The row of the newest very long thread in the list. */
const row = (page) => page.getByRole("button", { name: /^A very long thread 1, / }).first();
const composer = (page) => page.getByRole("textbox", { name: /^Message/ });
const conversation = (page) => page.getByRole("region", { name: "Conversation" });
const shown = (page, text) => conversation(page).getByText(text).first();

// ---------------------------------------------------------------- starting

let started = performance.now();
let server = await startServer({ command, upstream, sandbox, port, readyTimeoutMs: 600_000 });
log("first start, until the server answers (ms)", since(started));
const first = await context();
let page = await first.newPage();
await page.goto(`${server.origin}/pair#token=${server.token}`);
// A home that was used may go straight in.
const start = page.getByRole("button", { name: "Start", exact: true });
await start.or(row(page)).first().waitFor().catch(async (error) => {
  await page.screenshot({ path: join(out, "not-signed-in.png") });
  throw error;
});
if (await start.isVisible()) await start.click();
await row(page).waitFor().catch(async (error) => {
  await page.screenshot({ path: join(out, "no-list.png") });
  throw error;
});
const cookies = await first.cookies();
await first.close();

const ready = [];
const usable = [];
step("first start and pairing");

for (let time = 0; time < 3; time += 1) {
  await stop();
  await delay(1_000);
  started = performance.now();
  server = await startServer({ command, upstream, sandbox, port, readyTimeoutMs: 600_000 });
  ready.push(since(started));
  const made = await context(cookies);
  const opened = await made.newPage();
  await opened.goto(server.origin);
  await row(opened).waitFor();
  usable.push(since(started));
  await made.close();
}
log("start until the server answers (ms)", median(ready));
log("start until the thread list shows (ms)", median(usable));
step("three starts, each with a list");

const lists = [];
for (let time = 0; time < 3; time += 1) {
  const made = await context(cookies);
  const opened = await made.newPage();
  const from = performance.now();
  await opened.goto(server.origin);
  await row(opened).waitFor();
  lists.push(since(from));
  await made.close();
}
log("thread list in an open server (ms)", median(lists));
step("three lists in an open server");

// ---------------------------------------------------------------- one long thread

const main = await context(cookies);
page = await main.newPage();
/** What came over the socket, and the older pages over HTTP. */
let received = 0;
const pages = [];
page.on("websocket", (socket) => socket.on("framereceived", ({ payload }) => (received += payload.length)));
page.on("requestfinished", async (request) => {
  if (!/\/api\/orchestration\/threads\//.test(request.url())) return;
  const timing = request.timing();
  const body = await (await request.response())?.body().catch(() => null);
  pages.push({ ms: Math.round(timing.responseEnd - timing.requestStart), bytes: body?.length ?? 0 });
});
await page.goto(server.origin);
await row(page).waitFor();
await delay(15_000);
log("memory at rest (MB)", memory().now);
step("open the app and rest");

const measure = async (name, act, until) => {
  const before = { received, pages: pages.length };
  const from = performance.now();
  try {
    await act();
    await until();
    log(`${name} (ms)`, since(from));
  } catch (error) {
    log(`${name} (ms)`, `failed: ${error.message.split("\n")[0]}`);
  }
  await delay(1_500);
  step(name);
  const asked = pages.slice(before.pages);
  results[`${name}: bytes`] = received - before.received + asked.reduce((sum, one) => sum + one.bytes, 0);
  if (asked.length > 0) results[`${name}: history requests`] = asked;
  await page.screenshot({ path: join(out, `${name.replaceAll(/\W+/g, "-")}.png`) });
};

await measure("open the long thread", () => row(page).click(), () => shown(page, new RegExp(`step ${turns}\\b`)).waitFor());

await measure(
  "scroll back 40 turns",
  async () => {
    await conversation(page).hover();
    const far = shown(page, new RegExp(`step ${turns - 40}\\b`));
    for (let time = 0; time < 2_000 && !(await far.isVisible()); time += 1) {
      await page.mouse.wheel(0, -1_500);
      await delay(30);
    }
  },
  () => shown(page, new RegExp(`step ${turns - 40}\\b`)).waitFor({ timeout: 10_000 }),
);

await measure(
  "jump to the start",
  async () => {
    await composer(page).click();
    await page.keyboard.press("Home");
  },
  // Exactly: "hello, step 1999" starts the same way.
  () => conversation(page).getByText("hello, step 1", { exact: true }).first().waitFor(),
);

await measure(
  "jump back to the end",
  async () => {
    await composer(page).click();
    await page.keyboard.press("End");
  },
  () => shown(page, new RegExp(`step ${turns}\\b`)).waitFor(),
);

const answers = conversation(page).getByText("This is the second paragraph.");
await measure(
  "send a message in it, until the answer",
  async () => {
    await composer(page).click();
    await composer(page).pressSequentially("Are you there, after all that?");
    await page.getByRole("button", { name: "Submit message" }).click();
  },
  () => answers.last().waitFor(),
);

// ---------------------------------------------------------------- searching

await page.goto(server.origin);
await row(page).waitFor();
await delay(3_000);
const search = page.getByRole("combobox", { name: "Search threads" });
const results_ = page.getByRole("listbox", { name: "Thread search results" }).getByRole("option");
await measure(
  "search all threads",
  async () => {
    await search.click();
    await search.fill("quartz heron");
  },
  () => results_.nth(1).waitFor(),
);
await measure(
  "open the hit far up in the long thread",
  () => page.getByRole("listbox", { name: "Thread search results" }).getByRole("option", { name: /A very long thread 1\b/ }).first().click(),
  async () => {
    const found = shown(page, "quartz heron counts lanterns");
    await found.waitFor();
    for (let time = 0; time < 600; time += 1) {
      const inView = await found.evaluate((element) => {
        const box = element.getBoundingClientRect();
        return box.height > 0 && box.top >= 0 && box.bottom <= window.innerHeight;
      });
      if (inView) return;
      await delay(100);
    }
    throw new Error("found, but not scrolled to");
  },
);

await delay(5_000);
const after = memory();
log("memory after all that (MB)", after.now);
log("memory at most (MB)", after.peak);
step("the rest");
log("processor time (s)", Math.round(processorTime() * 100) / 100);

await browser.close();
await stop();
console.log(JSON.stringify(results));
process.exit(0);
