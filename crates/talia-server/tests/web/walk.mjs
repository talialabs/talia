// See `walk`.
import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createRequire } from "node:module";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { antigravity } from "../../../../parity/scenarios/shared/antigravity.mjs";
import { createRoot, createSandbox, removeRoot, withScopes } from "../../../../parity/lib/run/sandbox.mjs";
import { freePort, killEverything, startServer } from "../../../../parity/lib/run/server.mjs";
import { Calls } from "./calls.mjs";
import { shard } from "./shard.mjs";
import { REAL, looks, stepsFor } from "./steps.mjs";

const { values } = parseArgs({
  options: {
    binary: { type: "string" },
    dark: { type: "boolean", default: false },
    imported: { type: "string" },
    look: { type: "string", default: "upstream" },
    only: { type: "string", multiple: true },
    out: { type: "string" },
    package: { type: "string" },
    shard: { type: "string" },
    "real-claude": { type: "boolean", default: false },
    size: { type: "string", default: "1360x860" },
    upstream: { type: "boolean", default: false },
    web: { type: "string" },
  },
});
const repository = resolve(dirname(fileURLToPath(import.meta.url)), "../../../..");
const real = values["real-claude"];
const configDir = process.env.TALIA_REAL_CLAUDE_CONFIG_DIR;
if (real && !configDir) {
  console.error("--real-claude needs TALIA_REAL_CLAUDE_CONFIG_DIR: the configuration folder of the login to use");
  process.exit(2);
}
const upstream = process.env.TALIA_UPSTREAM;
const app = resolve(process.env.TALIA_WEB_APP);
if (!existsSync(join(app, "index.html"))) {
  console.error(`no built web app in ${app}`);
  process.exit(2);
}
const [width, height] = values.size.split("x").map(Number);
if (!looks.includes(values.look) || !(width > 0 && height > 0)) {
  console.error(`--look is one of ${looks.join(", ")}; --size is like 1360x860`);
  process.exit(2);
}
const [part, parts] = (values.shard ?? "1/1").split("/").map(Number);
if (!(part >= 1 && part <= parts) || (values.shard && (values.only || values.imported))) {
  console.error("--shard is like 1/3, and goes without --only and --imported");
  process.exit(2);
}
const colorScheme = values.dark ? "dark" : "light";
const isUpstream = values.upstream;
const binary = resolve(values.binary ?? join(repository, "target/debug/talia"));
let program = `'${binary}' serve --static-dir '${app}'`;
if (isUpstream) program = "node {upstream}/apps/server/src/bin.ts serve";
// A package finds its web app itself, as it does for its user.
if (values.package) program = `'${join(resolve(values.package), "talia")}' serve`;
const command = `${program} --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}`;
const which = [isUpstream ? "upstream" : "talia", real ? "real" : "scripted"].join("-");
const out = resolve(values.out ?? join(repository, "target/walk", which));
rmSync(join(out, "walk.log"), { force: true });
if (existsSync(out)) {
  for (const name of readdirSync(out)) if (name.endsWith(".png")) rmSync(join(out, name));
}
mkdirSync(out, { recursive: true });
/** What is only of interest once a step failed. */
const detail = (text) => appendFileSync(join(out, "walk.log"), `${text}\n`);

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

/** The installed CLI, not the scripted one of the sandbox. */
function installedClaude() {
  const found = (process.env.PATH ?? "").split(":").map((folder) => join(folder, "claude")).find(existsSync);
  if (!found) throw new Error("no `claude` on the PATH");
  return found;
}

/**
 * Puts the real `claude` behind its guard in the sandbox. Returns what removes
 * the transcripts the CLI leaves in the login's folder.
 */
function useRealClaude(sandbox) {
  const settings = join(sandbox.dir, "real-claude.json");
  const log = join(sandbox.dir, "real-claude.log");
  writeFileSync(settings, JSON.stringify({ program: installedClaude(), configDir, log, ...REAL }));
  const guard = join(dirname(fileURLToPath(import.meta.url)), "real-claude.mjs");
  writeFileSync(join(sandbox.bin, "claude"), `#!/bin/sh\nexec '${process.execPath}' '${guard}' '${settings}' "$@"\n`);
  // The server looks for transcripts below its own HOME: it sees this project's
  // and nothing else of the login's folder.
  const name = sandbox.project.replaceAll(/[^A-Za-z0-9]/g, "-");
  const transcripts = join(configDir, "projects", name);
  if (existsSync(transcripts)) throw new Error("the temporary project has transcripts already");
  mkdirSync(join(sandbox.home, ".claude", "projects"), { recursive: true });
  symlinkSync(transcripts, join(sandbox.home, ".claude", "projects", name));
  return () => {
    if (existsSync(log)) copyFileSync(log, join(out, "real-claude.log"));
    rmSync(transcripts, { recursive: true, force: true });
  };
}

/** Whether a process of the sandbox runs exactly this command. */
function runs(sandbox, command) {
  return readdirSync("/proc").some((entry) => {
    if (!/^\d+$/.test(entry)) return false;
    try {
      const words = readFileSync(`/proc/${entry}/cmdline`, "utf8").split("\0").filter(Boolean);
      return (
        words.join(" ") === command &&
        readFileSync(`/proc/${entry}/environ`, "utf8").split("\0").includes(`PARITY_SANDBOX=${sandbox.dir}`)
      );
    } catch {
      return false; // ended meanwhile, or somebody else's
    }
  });
}

/**
 * The home `--imported` names (`crates/talia-import/tests/home/make`). Its rows
 * name their paths, so it is used where it is, and put back afterwards.
 */
const made = values.imported && join(resolve(values.imported), "origin");
function putBack() {
  if (!made || !existsSync(`${made}.kept`)) return;
  rmSync(made, { recursive: true, force: true, maxRetries: 3 });
  renameSync(`${made}.kept`, made);
}

/** The made home as a server has it: upstream's own, or talia's after an import. */
function importedSandbox(root) {
  putBack(); // after a walk that was killed
  execFileSync("cp", ["-a", made, `${made}.kept`]);
  // The home's `claude` runs the script of the checkout that made it, which may
  // be another one or gone: this one's is meant.
  const agent = join(repository, "parity/fake-claude/claude.mjs");
  writeFileSync(join(made, "bin", "claude"), `#!/bin/sh\nexec '${process.execPath}' '${agent}' "$@"\n`);
  const env = JSON.parse(readFileSync(join(made, "env.json"), "utf8"));
  let base = join(made, "base");
  const db = new DatabaseSync(join(base, "userdata", "statev2.sqlite"), { readOnly: true });
  const last = db
    .prepare(
      `SELECT json_extract(payload_json, '$.text') AS text FROM orchestration_v2_projection_turn_items
       WHERE thread_id = 'parity-long' AND type = 'user_message' ORDER BY ordinal DESC LIMIT 1`,
    )
    .get().text;
  const { title } = db.prepare("SELECT title FROM projection_projects WHERE workspace_root = ?").get(join(made, "project"));
  db.close();
  if (!isUpstream) {
    base = join(root, "imported");
    const talia = values.package ? join(resolve(values.package), "talia") : binary;
    const said = execFileSync(talia, ["import", "--from", join(made, "base"), "--to", base], { env, encoding: "utf8" });
    console.log(said.split("\n")[0]);
  }
  return {
    dir: made, env, base, last, title,
    project: join(made, "project"),
    home: join(made, "home"),
    claudeLog: env.PARITY_CLAUDE_LOG,
    serverLog: join(root, "server.log"),
  };
}

const root = createRoot();
const others = [];
/** Servers that ended though nobody stopped them, not yet reported. */
const deaths = [];
const onDeath = (server) => deaths.push(server);
const lastLines = (server) => server.tail().replace(/^/gm, "        | ");
let forgetClaude;
let browser;
let server;
const finish = async (code) => {
  await browser?.close().catch(() => {});
  await server?.stop();
  for (const other of others) await other.stop();
  killEverything();
  forgetClaude?.();
  putBack();
  removeRoot(root);
  process.exit(code);
};
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) process.on(signal, () => void finish(130));

const calls = new Calls();
const problems = [];
const failed = [];
let shoot;
let sandbox;
try {
  sandbox = made ? importedSandbox(root) : createSandbox(root, "web", antigravity);
  // For the preview's browser: test machines forbid its sandbox.
  sandbox.env.T3CODE_SERVER_BROWSER_SANDBOX = "0";
  // Agents have the tools that write widgets for the phone's Home Screen.
  sandbox.env.T3CODE_FEATURE_FLAGS = "home_widgets";
  if (!isUpstream) withScopes(sandbox.env);
  if (real) forgetClaude = useRealClaude(sandbox);
  const port = await freePort();
  server = await startServer({ command, upstream, sandbox, port, onDeath });
  const { origin } = server;

  browser = await chromium.launch({
    executablePath: installedBrowser(),
    // A page that `route.fulfill` served has no address, and Chrome lets such a
    // page open no socket to this machine.
    args: isUpstream ? ["--disable-features=LocalNetworkAccessChecks"] : [],
  });
  /**
   * A page in a browser of its own, which has at most the cookies of another.
   * `at` is where it finds the server.
   */
  const open = async (cookies, at = origin) => {
    const context = await browser.newContext({ viewport: { width, height }, colorScheme });
    if (cookies) await context.addCookies(cookies);
    // The app may only talk to the server under test.
    await context.route(
      (url) => /^https?:$/.test(url.protocol) && url.origin !== at,
      (route) => {
        problems.push(`blocked   ${new URL(route.request().url()).origin}`);
        return route.abort();
      },
    );
    // Upstream's server runs from its sources, which hold no built web app.
    if (isUpstream) {
      await context.route(`${at}/**`, (route) => {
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
        const say = (what) => detail(`${String(Date.now() - began).padStart(6)} ms  socket ${what} (${name})`);
        say("opens");
        socket.on("socketerror", (error) => say(`fails: ${error}`));
        socket.on("close", () => say("closes"));
      }
    });
    page.on("requestfinished", async (request) => {
      if (!process.env.TALIA_WEB_TRACE || !request.url().includes("/api/auth/")) return;
      const status = (await request.response())?.status();
      detail(`${String(Date.now() - began).padStart(6)} ms  ${request.method()} ${new URL(request.url()).pathname} ${status}`);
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
    return page;
  };

  /** Until nothing has come or gone on the sockets for a while. */
  const settle = async (quiet = 2_500, most = 25_000) => {
    const until = Date.now() + most;
    await delay(quiet);
    while (Date.now() - calls.lastChange < quiet && Date.now() < until) await delay(100);
  };
  let pictures = 0;
  shoot = async (name, page = walk.page) => {
    pictures += 1;
    await page.screenshot({ path: join(out, `${String(pictures).padStart(2, "0")}-${name}.png`) });
    const seen = (await page.locator("body").innerText()).replaceAll(/\s*\n\s*/g, " | ");
    detail(`\n${name}: ${new URL(page.url()).pathname}\n  ${seen}`);
  };

  const running = (command) => runs(sandbox, command);
  const commandRuns = async (command) => {
    const until = Date.now() + 90_000;
    while (!running(command)) {
      if (Date.now() > until) throw new Error(`the agent does not run ${command}`);
      await delay(200);
    }
    // The app gets to know of it a moment later.
    await delay(1_500);
  };
  const walk = {
    kept: [], real, isUpstream, look: values.look, sandbox, origin, port, token: server.token,
    headlessShell: installedBrowser(),
    page: await open(), open, calls, settle, shoot: (...args) => shoot(...args), detail, running, commandRuns,
    /** Another machine: the same program with a home of its own, listening on `host`. */
    another: async (name, { env = {}, settings = {}, prepare = () => {}, host = "127.0.0.1", start = false } = {}) => {
      const its = createSandbox(root, name.replaceAll(" ", "-"));
      if (!isUpstream) withScopes(its.env);
      Object.assign(its.env, env);
      const file = join(its.base, "userdata", "settings.json");
      const before = existsSync(file) ? JSON.parse(readFileSync(file, "utf8")) : {};
      writeFileSync(file, JSON.stringify({ ...before, ...settings, environmentName: name }));
      const itsPort = await freePort();
      prepare(its, itsPort);
      // `start` is what a person types: unlike `serve` it takes up the folder it is started in.
      const typed = start ? command.replace(" serve ", " start --no-browser ") : command;
      const line = typed.replace("--host 127.0.0.1", `--host ${host}`);
      const at = { command: line, upstream, sandbox: its, port: itsPort, onDeath };
      let other = await startServer(at);
      others.push(other);
      const restart = async () => {
        await other.stop();
        other = await startServer(at);
        others.push(other);
      };
      return { ...other, sandbox: its, restart };
    },
    /** `whileDown` runs when the server has stopped and before it starts again. */
    restart: async (whileDown) => {
      await server.stop();
      whileDown?.();
      server = await startServer({ command, upstream, sandbox, port, onDeath });
    },
  };
  const small = width < 640;
  let steps = stepsFor({ real, small, only: values.only, imported: Boolean(made), upstream: isUpstream });
  if (values.shard) steps = shard(steps, part, parts);
  if (steps.length === 0) throw new Error(`no step has ${values.only} in its name`);
  for (const step of steps) {
    const unmet = (step.needs ?? []).filter((name) => failed.includes(name));
    if (unmet.length > 0) {
      failed.push(step.name);
      console.log(`FAIL  ${step.name}  (not tried: it needs "${unmet[0]}")`);
      continue;
    }
    const started = Date.now();
    detail(`\n===== ${step.name}`);
    try {
      await step.run(walk);
      console.log(`pass  ${step.name} (${((Date.now() - started) / 1000).toFixed(1)} s)`);
    } catch (error) {
      failed.push(step.name);
      detail(error.stack);
      const place = /(steps|walk)\.mjs:\d+/.exec(error.stack)?.[0] ?? "";
      // Enough lines that an assertion still names what it found: a step that passes the
      // second time leaves no other trace of why it failed.
      console.log(`FAIL  ${step.name}  (${place})\n      ${error.message.split("\n").slice(0, 20).join("\n      ")}`);
      // Whether the step failed because there is no server any more.
      const state = server.ended() ? `ended by itself: ${server.ended()}` : "still runs";
      console.log(`      the server ${state}; its last lines:\n${lastLines(server)}`);
      // What a locator could have found instead.
      detail(await walk.page.locator("body").ariaSnapshot().catch(() => ""));
      await shoot(`FAILED-${step.name.replaceAll(/\W+/g, "-")}`).catch(() => {});
      // What the step left open must not stand in the way of the next one.
      await walk.page.goto(origin).catch(() => {});
    }
    reportDeaths(step.name);
  }
} catch (error) {
  failed.push("start");
  detail(error.stack);
  console.log(`FAIL  the walk itself: ${error.message}`);
}

/**
 * A server that ends by itself fails the walk, whatever its steps say: `DIED`
 * keeps `scripts/ci-walk.sh` from passing it on a second try.
 */
function reportDeaths(during) {
  for (const dead of deaths.splice(0)) {
    failed.push("the server ended by itself");
    console.log(`DIED  the server, during ${during}: ${dead.ended()}; its last lines:\n${lastLines(dead)}`);
  }
}
reportDeaths("the walk");

const guardLog = join(root, "web", "real-claude.log");
if (real && existsSync(guardLog)) {
  const violations = readFileSync(guardLog, "utf8").split("\n").filter((line) => line.includes('"violation"'));
  if (violations.length > 0) {
    failed.push("isolation");
    console.log(`FAIL  the real agent was stopped: ${violations.join(" ")}`);
  }
}

detail(`\ncalls over ${calls.sockets} sockets\n${calls.lines().map((line) => `  ${line}`).join("\n")}`);
const counted = new Map();
for (const problem of problems) counted.set(problem, (counted.get(problem) ?? 0) + 1);
detail(`\nconsole and HTTP\n${[...counted].map(([line, count]) => `  ${line}${count > 1 ? `  ×${count}` : ""}`).join("\n")}`);
writeFileSync(join(out, "calls.json"), JSON.stringify(calls.list, null, 2));
// What reached the scripted agent.
const claudeLog = sandbox?.claudeLog;
if (claudeLog && existsSync(claudeLog)) copyFileSync(claudeLog, join(out, "claude.log"));
const serverLog = sandbox?.serverLog ?? "";
if (existsSync(serverLog)) {
  copyFileSync(serverLog, join(out, "server.log"));
} else if (server) {
  failed.push("sandbox");
  console.log(`FAIL  something removed ${root} during the walk, so the steps say nothing about the server`);
}
const missing = calls.lines().filter((line) => line.startsWith("missing"));
if (missing.length > 0) console.log(`calls nobody answers: ${missing.map((line) => line.replace(/^missing\s+/, "")).join(", ")}`);
console.log(`pictures and logs: ${out}`);
console.log(failed.length > 0 ? `FAIL: ${failed.join(", ")}` : "PASS");
await finish(failed.length > 0 ? 1 : 0);
