// Measures released apps side by side on one Mac: the same invented home, the same keys, the same clock.
//   node run.mjs --app <name>=<app>[,<download>] --app ... [--rounds 5] [--only open,scroll] --out <folder>
// It presses keys for the whole system and takes the place of the apps' own data in the home folder, so it runs on a
// GitHub Mac only. What each number means: README.md.
import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, chmodSync, existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { FAR, makeHome, NEEDLE, THREADS } from "./home.mjs";
import { report } from "./report.mjs";

// CI=true is easily set by hand, so also the runner's own account has to be there, and no data that this did not put there.
const { GITHUB_ACTIONS, HOME, RUNNER_TEMP } = process.env;
if (GITHUB_ACTIONS !== "true" || HOME !== "/Users/runner" || homedir() !== HOME || !RUNNER_TEMP || !existsSync(RUNNER_TEMP))
  throw new Error("Only on a Mac of GitHub's: it presses keys for the whole system and replaces the apps' data.");
const here = dirname(fileURLToPath(import.meta.url));
const args = { app: [], rounds: "5" };
for (let i = 2; i < process.argv.length; i += 2) {
  const name = process.argv[i].slice(2);
  if (name === "app") args.app.push(process.argv[i + 1]);
  else args[name] = process.argv[i + 1];
}
const rounds = Number(args.rounds);
const only = args.only ? new Set(args.only.split(",")) : null;
const out = resolve(args.out ?? "results");
mkdirSync(out, { recursive: true });

const sleep = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
const said = (command, words, options) => {
  const { stdout, stderr } = spawnSync(command, words, { encoding: "utf8", maxBuffer: 1 << 28, ...options });
  // Reading text on a virtual Mac complains of a missing scaler each time.
  if (stderr?.trim() && !stderr.includes("ScalerParavirtDriver")) appendFileSync(join(out, "errors.log"), `${command} ${String(words[0]).slice(0, 80)}: ${stderr.trim()}\n`);
  return (stdout ?? "").trim();
};
const plist = (app, key) => said("defaults", ["read", join(app, "Contents/Info"), key]);
const DATA = { "T3 Code": [".t3", "t3code-v2"], talia: [".talia", "talia desktop"] };
const apps = args.app.map((one) => {
  const [name, paths] = one.split("=");
  const [path, download] = paths.split(",").map((part) => resolve(part));
  if (!existsSync(join(path, "Contents/Info.plist"))) throw new Error(`no app at ${path}`);
  if (!DATA[name]) throw new Error(`unknown app ${name}: it is one of ${Object.keys(DATA).join(", ")}`);
  const [folder, support] = DATA[name];
  return {
    name, path, download, version: plist(path, "CFBundleShortVersionString"), bundle: plist(path, "CFBundleIdentifier"),
    state: join(homedir(), folder), support: join(homedir(), "Library/Application Support", support), kept: join(out, `.kept-${folder.slice(1)}`),
  };
});

for (const theirs of apps.flatMap(({ state, support }) => [state, support])) if (existsSync(theirs)) throw new Error(`${theirs} is there already, and not from here`);

const tools = join(out, ".tools");
mkdirSync(tools, { recursive: true });
execFileSync("swiftc", ["-O", "-o", join(tools, "watch"), join(here, "watch.swift")], { stdio: ["ignore", "ignore", "inherit"] });
execFileSync("swiftc", ["-o", join(tools, "ax"), join(here, "../../native/scripts/mac-dialogs.swift")], { stdio: ["ignore", "ignore", "inherit"] });
const screen = said(join(tools, "watch"), ["screen"]);
sleep(3000);

// The scripted stand-in for an agent, where both apps look for the real one.
const claude = join(tools, "claude");
// It thinks for two seconds before it answers, so that a sent message is seen by itself.
writeFileSync(claude, `#!/bin/sh\nexport PARITY_BEAT_MS=1000\nexec "${process.execPath}" "${resolve(here, "../../parity/fake-claude/claude.mjs")}" "$@"\n`);
chmodSync(claude, 0o755);
said("sudo", ["ln", "-sf", claude, "/usr/local/bin/claude"]);
const environment = { T3CODE_DISABLE_AUTO_UPDATE: "1", TALIA_DISABLE_AUTO_UPDATE: "1", T3CODE_TELEMETRY_ENABLED: "false", TALIA_AGENT_SCOPES: "" };

const running = (app) =>
  said("ps", ["-axo", "pid=,command="]).split("\n").filter((line) => (line.includes(`${app.path}/`) || line.includes(`${app.state}/`)) && !line.includes("run.mjs")).map((line) => Number(line.trim().split(" ")[0]));
function quit(app) {
  said("osascript", ["-e", "with timeout of 20 seconds", "-e", `tell application "${app.path}" to quit`, "-e", "end timeout"]);
  for (let i = 0; i < 30 && running(app).length; i++) sleep(500);
  for (const signal of ["SIGTERM", "SIGKILL"]) {
    for (const pid of running(app)) try { process.kill(pid, signal); } catch {}
    if (running(app).length) sleep(3000);
  }
}
const tell = (app, ...lines) =>
  said("osascript", ["-e", "with timeout of 20 seconds", "-e", `tell application "System Events" to tell (first process whose bundle identifier is "${app.bundle}")`, ...lines.flatMap((line) => ["-e", line]), "-e", "end tell", "-e", "end timeout"]);
/** macOS asks, in front of the window, whether an app may look for devices on the network. */
function allow() {
  for (const pid of said("pgrep", ["-x", "UserNotificationCenter"]).split("\n").filter(Boolean)) spawnSync(join(tools, "ax"), ["press", pid, "Allow"], { stdio: "ignore" });
}
const results = join(out, "results.ndjson");
function watch(app, name, spec) {
  const given = { name, programs: [`${app.path}/`, `${app.state}/`], pictures: join(out, "pictures", app.name.replace(" ", "")), ...spec };
  const line = said(join(tools, "watch"), [JSON.stringify(given)]);
  let result;
  try { result = JSON.parse(line); } catch { result = { name, error: "no answer" }; }
  return result;
}

// The thread of the warming up is the newest and has cmd+1; the measured ones follow in their order.
const OPENED = THREADS.map(({ title, last }, i) => ({ key: `cmd+${i + 2}`, name: title.split(" ").at(-1).replace("thread", "small"), last }));
const longest = OPENED.at(-1).key;
const press = (key) => ({ key });
const type = (words) => ({ type: words });
const pause = (ms) => ({ wait: ms });
const launch = (app) => ({ launch: app.path, environment });
const send = (words) => [press("cmd+n"), pause(1500), type(words), pause(500), press("return")];

const closed = [press("escape"), pause(700), press("escape"), pause(700)];
/** Groups of which no moment is timed, or of which the pauses between two pictures are. */
const UNSEEN = new Set(["rest", "scroll", "stream", "many"]);
/** Where the terminal stands in both windows: the default is the conversation. */
const TERMINAL = [0.2, 0.72, 0.75, 0.25];

/**
 * One round: every step has a group (what `--only` names), a name and what to do. The order is the same for both apps.
 * `before` and `after` are not timed; a group leaves the window as it found it, so that each can run without the others.
 */
const STEPS = [
  { group: "start", name: "start-cold", fresh: true, seconds: 15, do: (app) => [launch(app)], expect: ["Thread of 30000"] },
  { group: "rest", name: "rest", seconds: 30 },
  { group: "start", name: "start-again", quit: true, seconds: 10, do: (app) => [launch(app)], expect: ["Thread of 30000"] },
  ...OPENED.map(({ key, name, last }) => ({ group: "open", name: `open-${name}`, seconds: 7, do: () => [press(key)], expect: [last] })),
  ...OPENED.map(({ key, name, last }) => ({ group: "open", name: `again-${name}`, seconds: 4, do: () => [press(key)], expect: [last] })),
  { group: "scroll", name: "scroll", seconds: 6, before: [press(longest), pause(2000)], do: () => [{ scroll: 90, for: 5 }] },
  { group: "type", name: "type", seconds: 11, before: [press("cmd+1"), pause(1000), press(longest), pause(2500)], crop: [0.25, 0.7, 0.75, 0.3], width: 1080, do: () => [{ keys: "the quick brown fox jumps", every: 400 }], expect: ["fox jumps"], after: [press("cmd+a"), press("delete"), pause(800)] },
  { group: "palette", name: "palette", seconds: 3, do: () => [press("cmd+k")] },
  { group: "palette", name: "palette-search", seconds: 4, do: () => [type(FAR.typed)], expect: [FAR.found], after: closed },
  { group: "files", name: "files", seconds: 5, before: [press("cmd+p"), pause(2500)], do: () => [type(NEEDLE.slice(0, 5))], expect: [NEEDLE], after: closed },
  { group: "find", name: "find", seconds: 15, before: [press("cmd+1"), pause(1000), press(longest), pause(2500), { scroll: 90, for: 2 }, pause(1000), press("cmd+f"), pause(1500)], do: () => [type("ends here")], expect: [OPENED.at(-1).last], after: closed },
  { group: "diff", name: "diff", seconds: 8, do: () => [press("cmd+d")], after: [press("cmd+d"), pause(1500)] },
  { group: "terminal", name: "terminal", seconds: 5, look: TERMINAL, do: () => [press("cmd+j")] },
  { group: "terminal", name: "terminal-flood", seconds: 15, look: TERMINAL, before: [type("seq 1 300000; echo everything is printed"), pause(500)], do: () => [press("return")], expect: ["everything is printed"], after: [press("cmd+j"), pause(1500)] },
  { group: "send", name: "new-thread", seconds: 4, before: [press("cmd+1"), pause(1500)], do: () => [press("cmd+n")] },
  { group: "send", name: "send", seconds: 1.8, before: [type("hello there"), pause(600)], do: () => [press("return")], expect: ["hello there", "Working"] },
  { group: "stream", name: "stream", seconds: 20, before: send("PARITY STREAM 4000").concat(pause(3000)), do: () => [] },
  { group: "many", name: "many", seconds: 20, before: [pause(22_000), ...[1, 2, 3, 4].flatMap(() => send("PARITY STREAM 4000").concat(pause(1500)))], do: () => [] },
  { group: "rest", name: "rest-after", seconds: 30, before: [pause(30_000), press("cmd+1"), pause(3000)] },
].filter(({ group }) => !only || only.has(group));

const project = join(homedir(), "bench-home");
console.log("the invented home:", JSON.stringify(makeHome(project)));
const machine = {
  machine: said("sysctl", ["-n", "hw.model"]), chip: said("sysctl", ["-n", "machdep.cpu.brand_string"]), cores: Number(said("sysctl", ["-n", "hw.ncpu"])),
  memory_gb: Math.round(Number(said("sysctl", ["-n", "hw.memsize"])) / 2 ** 30), macos: said("sw_vers", ["-productVersion"]), screen, rounds, date: new Date().toISOString().slice(0, 10),
  apps: apps.map((app) => ({
    name: app.name, version: app.version, installed_mb: Math.round(Number(said("du", ["-sk", app.path]).split("\t")[0]) / 1000),
    ...(app.download && existsSync(app.download) && { download_mb: Math.round(statSync(app.download).size / 1e6) }),
  })),
};
writeFileSync(join(out, "machine.json"), `${JSON.stringify(machine, null, 2)}\n`);

// Once, not measured: each app takes the home over, gets its window's size, and asks what it asks a new person.
for (const app of apps) {
  rmSync(app.state, { recursive: true, force: true });
  rmSync(app.support, { recursive: true, force: true });
  mkdirSync(app.state, { recursive: true });
  said("cp", ["-cR", join(project, "userdata"), app.state]);
  said(join(tools, "watch"), [JSON.stringify({ name: "warm", seconds: 35, programs: [`${app.path}/`], do: [launch(app)] })]);
  said("screencapture", ["-x", join(out, `first-${app.name.replace(" ", "")}.png`)]);
  allow();
  tell(app, "set frontmost to true", "set position of window 1 to {20, 40}", "set size of window 1 to {1440, 900}");
  sleep(3000);
  watch(app, "warm-open", { seconds: 10, do: [press("cmd+1")] });
  watch(app, "warm-send", { seconds: 10, before: send("hello"), do: [] });
  allow();
  // The thread that is open last: a page full of text, and none of the measured ones.
  watch(app, "warm-back", { seconds: 5, do: [press(`cmd+${THREADS.length + 2}`)] });
  said("screencapture", ["-x", join(out, `warm-${app.name.replace(" ", "")}.png`)]);
  quit(app);
  rmSync(app.kept, { recursive: true, force: true });
  mkdirSync(app.kept);
  said("cp", ["-cR", app.state, join(app.kept, "state")]);
  if (existsSync(app.support)) said("cp", ["-cR", app.support, join(app.kept, "support")]);
}
rmSync(results, { force: true });

for (let round = 1; round <= rounds; round++) {
  for (const app of round % 2 ? apps : apps.toReversed()) {
    rmSync(app.state, { recursive: true, force: true });
    rmSync(app.support, { recursive: true, force: true });
    said("cp", ["-cR", join(app.kept, "state"), app.state]);
    if (existsSync(join(app.kept, "support"))) said("cp", ["-cR", join(app.kept, "support"), app.support]);
    let started = false;
    for (const step of STEPS) {
      const launches = step.group === "start";
      if (step.fresh || step.quit) quit(app);
      if (step.fresh) said("sudo", ["purge"]);
      if (step.fresh || step.quit) sleep(3000);
      if (!started && !launches) watch(app, "unmeasured", { seconds: 15, do: [launch(app)] });
      if (!started || launches) allow();
      started = true;
      const result = watch(app, `r${round}-${step.name}`, { seconds: step.seconds, ...(step.before && { before: step.before }), do: step.do?.(app) ?? [], ...(step.after && { after: step.after }), ...(step.expect && { expect: step.expect }), ...(step.look && { look: step.look }), dot: !UNSEEN.has(step.group), ...(step.crop && { crop: step.crop, width: step.width }) });
      if (launches) { allow(); tell(app, "set frontmost to true"); sleep(1500); }
      appendFileSync(results, `${JSON.stringify({ app: app.name, version: app.version, round, test: step.name, ...result })}\n`);
      console.log(app.name, round, step.name, result.error ?? `${result.ok === false ? `NOT THERE: ${result.missing} ` : ""}shown ${result.shown_ms ?? "-"} ms, cpu ${result.cpu_ms} ms, ${result.mb_peak} MB`);
    }
    if (round === 1) said("screencapture", ["-x", join(out, `end-${app.name.replace(" ", "")}.png`)]);
    quit(app);
  }
}
for (const app of apps) rmSync(app.kept, { recursive: true, force: true });
rmSync(tools, { recursive: true, force: true });
said("sudo", ["rm", "-f", "/usr/local/bin/claude"]);
writeFileSync(join(out, "results.md"), report(machine, readFileSync(results, "utf8").trim().split("\n").map((line) => JSON.parse(line))));
console.log(readFileSync(join(out, "results.md"), "utf8"));
