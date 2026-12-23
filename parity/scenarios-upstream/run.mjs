// Runs upstream's web scenarios against a server and writes one line per scenario. `run` is the
// entry; README.md says how.
import { spawn } from "node:child_process";
import {
  appendFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  readlinkSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { compare } from "./pictures.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const SERVERS = ["upstream", "talia", "upstream-dev"];
/** A scenario has 300 s itself; this stops a runner that hangs around it. */
const HANG_MS = 8 * 60 * 1000;

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    server: { type: "string", default: "talia" },
    talia: { type: "string" },
    list: { type: "string" },
    shard: { type: "string" },
    out: { type: "string" },
    /** A folder holding what upstream's server did, so that only talia is played. */
    reference: { type: "string" },
    /** A picture's share of differing pixels above which a side by side picture is written. */
    limit: { type: "string", default: "0.001" },
  },
});

const servers = values.server.split(",");
for (const server of servers) {
  if (!SERVERS.includes(server)) fail(`--server is ${SERVERS.join(", ")} or a list of them`);
}
if (servers.includes("talia") && !values.talia) fail("--talia <binary> is needed for talia");

const copy = resolve(process.env.TALIA_SCN_COPY ?? join(homedir(), "code/t3code-wt/scenarios"));
const scripts = join(copy, "scripts");
if (!existsSync(join(scripts, "talia.e2e.config.ts"))) fail(`run parity/scenarios-upstream/setup first`);

function fail(message) {
  console.error(message);
  process.exit(2);
}

/** Two columns, `#` comments: `scenario<TAB>cause`. */
function readTable(file) {
  if (!existsSync(file)) return new Map();
  return new Map(
    readFileSync(file, "utf8")
      .split("\n")
      .filter((line) => line && !line.startsWith("#"))
      .map((line) => line.split("\t")),
  );
}

const notApplicable = readTable(join(here, "not-applicable.tsv"));
const expected = readTable(join(here, "expected-failures.tsv"));

const all = readdirSync(join(scripts, "scenarios"))
  .filter((name) => name.endsWith(".e2e.ts"))
  .map((name) => name.slice(0, -".e2e.ts".length))
  .sort();

let names = positionals.map((name) => name.replace(/^.*\//, "").replace(/\.e2e\.ts$/, ""));
if (values.list) {
  names = names.concat(
    readFileSync(values.list, "utf8")
      .split("\n")
      .map((line) => line.split("#")[0].trim())
      .filter(Boolean),
  );
}
if (names.length === 0) names = all;
for (const name of names) if (!all.includes(name)) fail(`no scenario ${name}`);
if (values.shard) {
  const [index, count] = values.shard.split("/").map(Number);
  if (!(index >= 1 && index <= count)) fail("--shard is i/n with 1 <= i <= n");
  // Every n-th, not a slice: names that start alike tend to cost alike.
  names = names.filter((_, position) => position % count === index - 1);
}

/** Why a scenario cannot run here at all, or undefined. */
function notApplicableReason(name) {
  const listed = notApplicable.get(name);
  if (listed) return listed;
  const source = readFileSync(join(scripts, "scenarios", `${name}.e2e.ts`), "utf8");
  return source.includes('from "./t3-mobile.ts"') ? "phone app" : undefined;
}

const out = resolve(values.out ?? join(homedir(), ".cache/talia/scenarios/latest"));
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });
const resultsFile = join(out, "results.tsv");
const picturesFile = join(out, "pictures.tsv");
writeFileSync(resultsFile, "scenario\tserver\tstatus\tseconds\tpeakMB\tserverMB\treason\n");
writeFileSync(picturesFile, "scenario\tpicture\tshare\tnote\n");

// Upstream's side is the same for a pin and a harness: recorded once, then read from the folder. A
// scenario the folder lacks is run on upstream and added, and `recorded` tells that it grew.
const reference = values.reference && resolve(values.reference);
const referenceFile = reference && join(reference, "results.tsv");
const known = new Map();
if (reference) {
  mkdirSync(reference, { recursive: true });
  if (existsSync(referenceFile)) {
    for (const line of readFileSync(referenceFile, "utf8").split("\n").filter(Boolean)) {
      known.set(line.split("\t")[0], line);
    }
  }
}

const work = mkdtempSync(join(tmpdir(), "talia-scn-"));
const web = join(copy, "apps/web/dist");

/** The environment of a run, built from nothing: no real agents, homes, or network. */
function environment(server, name) {
  const root = join(work, server);
  rmSync(root, { recursive: true, force: true });
  const home = join(root, "home");
  const temporary = join(root, "tmp");
  const bin = join(root, "bin");
  for (const folder of [home, temporary, bin]) mkdirSync(folder, { recursive: true });
  // The config asks tailscale for this machine's address; say there is none.
  writeFileSync(join(bin, "tailscale"), "#!/bin/sh\nexit 1\n", { mode: 0o755 });
  writeFileSync(
    join(home, ".gitconfig"),
    "[user]\n\tname = Scenario\n\temail = scenario@example.invalid\n[init]\n\tdefaultBranch = main\n",
  );
  const env = {
    HOME: home,
    TMPDIR: temporary,
    PATH: [bin, join(copy, "node_modules/.bin"), dirname(process.execPath), "/usr/bin", "/bin"].join(
      ":",
    ),
    TZ: "UTC",
    LANG: "C.UTF-8",
    TALIA_AGENT_SCOPES: "",
    CI: "1",
    E2E_TELEMETRY_DISABLED: "1",
    PLAYWRIGHT_BROWSERS_PATH:
      process.env.PLAYWRIGHT_BROWSERS_PATH ?? join(homedir(), ".cache/ms-playwright"),
    // Nothing but this machine answers.
    HTTP_PROXY: "http://127.0.0.1:9",
    HTTPS_PROXY: "http://127.0.0.1:9",
    NO_PROXY: "127.0.0.1,localhost,::1",
    NODE_USE_ENV_PROXY: "1",
    T3_SCENARIO_INHERIT_ENV: "HTTP_PROXY,HTTPS_PROXY,NO_PROXY,NODE_USE_ENV_PROXY,TZ,LANG",
  };
  if (server !== "upstream-dev") {
    env.TALIA_SCN_SERVER = server;
    env.TALIA_SCN_APP_LOG = `.e2e-talia/${server}/${name}/app.log`;
  }
  if (server === "talia") {
    env.TALIA_SCN_BINARY = resolve(values.talia);
    env.TALIA_SCN_WEB = web;
  }
  return env;
}

/** `pid -> parent` of every process. */
function parents() {
  const table = new Map();
  for (const entry of readdirSync("/proc")) {
    const pid = Number(entry);
    if (!pid) continue;
    try {
      const stat = readFileSync(`/proc/${pid}/stat`, "utf8");
      const fields = stat.slice(stat.lastIndexOf(")") + 2).split(" ");
      table.set(pid, { parent: Number(fields[1]), started: fields[19] });
    } catch {
      // Gone meanwhile.
    }
  }
  return table;
}

/** Proportional set size in MB: memory shared between processes counted once. */
function pss(pid) {
  try {
    const rollup = readFileSync(`/proc/${pid}/smaps_rollup`, "utf8");
    return Number(/^Pss:\s+(\d+)/m.exec(rollup)?.[1] ?? 0) / 1024;
  } catch {
    return 0;
  }
}

function isServer(pid) {
  try {
    const command = readFileSync(`/proc/${pid}/cmdline`, "utf8").split("\0");
    if (values.talia && readlinkSync(`/proc/${pid}/exe`) === resolve(values.talia)) return true;
    return command.some((part) => part === "apps/server/src/bin.ts" || part.endsWith("/bin.ts"));
  } catch {
    return false;
  }
}

/** Runs a command, sampling the memory of it and everything it starts. */
function runMeasured(command, args, options, logFile) {
  return new Promise((done) => {
    const child = spawn(command, args, { ...options, stdio: ["ignore", "pipe", "pipe"] });
    let output = "";
    for (const stream of [child.stdout, child.stderr]) {
      stream.on("data", (data) => (output += data));
    }
    const seen = new Map();
    let peak = 0;
    let serverPeak = 0;
    const sample = () => {
      if (process.platform !== "linux") return;
      const table = parents();
      const tree = [child.pid];
      for (let index = 0; index < tree.length; index += 1) {
        for (const [pid, { parent }] of table) if (parent === tree[index]) tree.push(pid);
      }
      let total = 0;
      let server = 0;
      for (const pid of tree) {
        const entry = table.get(pid);
        if (entry) seen.set(pid, entry.started);
        const size = pss(pid);
        total += size;
        if (isServer(pid)) server += size;
      }
      peak = Math.max(peak, total);
      serverPeak = Math.max(serverPeak, server);
    };
    const sampler = setInterval(sample, 500);
    const hang = setTimeout(() => child.kill("SIGKILL"), HANG_MS);
    child.on("close", (code) => {
      clearInterval(sampler);
      clearTimeout(hang);
      // What is left of the tree is stopped by its pid, and only if it is still the same process.
      const table = parents();
      for (const [pid, started] of seen) {
        if (pid !== child.pid && table.get(pid)?.started === started) {
          try {
            process.kill(pid, "SIGKILL");
          } catch {
            // Gone meanwhile.
          }
        }
      }
      mkdirSync(dirname(logFile), { recursive: true });
      writeFileSync(logFile, output);
      done({ code, output, peak, serverPeak });
    });
  });
}

/** The first line of a message, without colours, short enough for a table. */
function oneLine(message) {
  return (
    String(message ?? "")
      // eslint-disable-next-line no-control-regex
      .replace(/\u001b\[[0-9;]*m/g, "")
      .split("\n")
      .map((line) => line.trim())
      .filter(Boolean)
      .slice(0, 2)
      .join(" | ")
      .slice(0, 240)
  );
}

function alive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error.code === "EPERM";
  }
}

/** One scenario at a time in a copy: the T3 home there is one fixed folder, which
 * a second run would wipe from under the first. Waits for a live holder and takes
 * over from a dead one. Returns what lets go. */
async function holdCopy() {
  const lock = join(copy, ".talia-run.lock");
  for (let turn = 0; ; turn += 1) {
    try {
      writeFileSync(lock, String(process.pid), { flag: "wx" });
      return () => rmSync(lock, { force: true });
    } catch (error) {
      if (error.code !== "EEXIST") throw error;
    }
    let holder, written;
    try {
      holder = Number(readFileSync(lock, "utf8"));
      written = statSync(lock).mtimeMs;
    } catch {
      continue; // let go meanwhile
    }
    // An empty file is one being written, unless it stays so.
    if (holder ? !alive(holder) : Date.now() - written > 10_000) {
      rmSync(lock, { force: true });
      continue;
    }
    if (turn === 0) console.log(`waiting: run ${holder} is using ${copy}`);
    await new Promise((done) => setTimeout(done, 500 + Math.random() * 1000));
  }
}

async function runOne(name, server) {
  const release = await holdCopy();
  try {
    return await runAlone(name, server);
  } finally {
    release();
  }
}

async function runAlone(name, server) {
  const env = environment(server, name);
  const output = `.e2e-talia/${server}/${name}`;
  rmSync(join(scripts, output), { recursive: true, force: true });
  const args = [
    "run",
    ...(server === "upstream-dev" ? [] : ["--config", "talia.e2e.config.ts"]),
    `scenarios/${name}.e2e.ts`,
    "--target",
    "web",
    "--retries",
    "0",
    "--output",
    output,
  ];
  const began = Date.now();
  const measured = await runMeasured(
    join(scripts, "node_modules/.bin/e2e"),
    args,
    { cwd: scripts, env },
    join(out, "logs", server, `${name}.log`),
  );
  const seconds = Math.round((Date.now() - began) / 1000);

  const result = { status: "fail", reason: "", pictures: [] };
  let report;
  try {
    report = JSON.parse(readFileSync(join(scripts, output, "report.json"), "utf8")).run;
  } catch {
    report = undefined;
  }
  const test = report?.results.find(
    (candidate) => candidate.file === `scenarios/${name}.e2e.ts` && candidate.attempts.length > 0,
  );
  const attempt = test?.attempts.at(-1);
  if (attempt?.status === "passed") result.status = "pass";
  else if (attempt) result.reason = oneLine(attempt.error?.message ?? attempt.status);
  else {
    result.reason = oneLine(
      report?.errors?.[0]?.message ??
        report?.results.find((candidate) => candidate.skip)?.skip?.reason ??
        measured.output.slice(-400),
    );
  }

  // Artifact paths in the report are relative to this folder.
  const evidence = join(scripts, output, "results");
  for (const artifact of attempt?.artifacts ?? []) {
    if (artifact.kind !== "screenshot" || !artifact.path) continue;
    const label = artifact.path.split("/").at(-1).replace(/^\d+-/, "").replace(/\.png$/, "");
    // e2e's own picture of where it stopped is for reading the failure, not for comparing.
    const own = label === "failure";
    const target = own
      ? join(out, "failures", server, `${name}.png`)
      : join(out, "shots", server, name, `${label}.png`);
    mkdirSync(dirname(target), { recursive: true });
    cpSync(join(evidence, artifact.path), target);
    if (!own) result.pictures.push(label);
  }
  if (result.status === "fail") {
    const keep = join(out, "failures", server);
    mkdirSync(keep, { recursive: true });
    // e2e's account of the steps lies in the test's own folder under the results.
    const account = existsSync(evidence)
      ? readdirSync(evidence)
          .map((folder) => join(evidence, folder, "trace.md"))
          .find((path) => existsSync(path))
      : undefined;
    for (const [from, to] of [
      [join(scripts, output, "app.log"), `${name}.app.log`],
      [account, `${name}.md`],
    ]) {
      if (from && existsSync(from)) cpSync(from, join(keep, to));
    }
  }
  rmSync(join(scripts, output), { recursive: true, force: true });
  return { ...result, seconds, peak: measured.peak, serverPeak: measured.serverPeak };
}

const compared = ["upstream", "talia"];

/** Where a server's pictures of a scenario are. */
function shots(server, name) {
  return server === "upstream" && reference
    ? join(reference, "shots", name)
    : join(out, "shots", server, name);
}

/** Compares the pictures upstream's server and talia gave of one scenario. */
function comparePictures(name, pictures) {
  for (const label of new Set(pictures)) {
    const paths = compared.map((server) => join(shots(server, name), `${label}.png`));
    if (!paths.every(existsSync)) {
      const missing = compared.filter((_, index) => !existsSync(paths[index]));
      appendFileSync(picturesFile, `${name}\t${label}\t\tonly without ${missing.join(", ")}\n`);
      continue;
    }
    const side = join(out, "diff", `${name}--${label}.png`);
    mkdirSync(dirname(side), { recursive: true });
    const { share } = compare(paths[0], paths[1], { out: side, limit: Number(values.limit) });
    appendFileSync(picturesFile, `${name}\t${label}\t${share.toFixed(5)}\t\n`);
  }
}

const counts = new Map();
const unexpected = [];
const fixed = [];
const flaky = [];
/** One line of `results.tsv`. */
function row(name, server, result) {
  return [
    name,
    server,
    result.status,
    result.seconds,
    Math.round(result.peak),
    Math.round(result.serverPeak),
    result.reason,
  ].join("\t");
}

/** Upstream's result of a scenario as recorded, with the pictures it has. */
function recorded(name) {
  const line = known.get(name);
  if (!line) return undefined;
  const [, , status, seconds, peak, serverPeak, reason] = line.split("\t");
  const folder = shots("upstream", name);
  const pictures = existsSync(folder)
    ? readdirSync(folder).map((file) => file.replace(/\.png$/, ""))
    : [];
  return { status, seconds: Number(seconds), peak: Number(peak), serverPeak: Number(serverPeak), reason: reason ?? "", pictures };
}

/** Adds what upstream's server just did to the reference. */
function record(name, result) {
  rmSync(join(reference, "shots", name), { recursive: true, force: true });
  const taken = join(out, "shots", "upstream", name);
  if (existsSync(taken)) cpSync(taken, join(reference, "shots", name), { recursive: true });
  appendFileSync(referenceFile, `${row(name, "upstream", result)}\n`);
  writeFileSync(join(out, "recorded"), "the reference grew\n");
}

// With a reference, upstream's side is part of every scenario, whether run now or read.
const sides = reference && !servers.includes("upstream") ? ["upstream", ...servers] : servers;

for (const [position, name] of names.entries()) {
  const skip = notApplicableReason(name);
  const ran = [];
  for (const server of sides) {
    const old = !skip && server === "upstream" && reference ? recorded(name) : undefined;
    let result = skip
      ? { status: "na", reason: skip, seconds: 0, peak: 0, serverPeak: 0, pictures: [] }
      : (old ?? (await runOne(name, server)));
    // Some scenarios race the browser. A failure nothing explains is tried once
    // more; one that passes then is named at the end and does not fail the run.
    if (server === "talia" && result.status === "fail" && !expected.has(name)) {
      const again = await runOne(name, server);
      if (again.status === "pass") {
        flaky.push(`${name} (${result.reason})`);
        result = again;
      }
    }
    if (reference && server === "upstream" && !skip && !old) record(name, result);
    ran.push(result);
    appendFileSync(resultsFile, `${row(name, server, result)}\n`);
    const key = `${server} ${result.status}`;
    counts.set(key, (counts.get(key) ?? 0) + 1);
    if (server === "talia") {
      if (result.status === "fail" && !expected.has(name)) unexpected.push(name);
      if (result.status === "pass" && expected.has(name)) fixed.push(name);
    }
    console.log(
      `[${position + 1}/${names.length}] ${result.status.padEnd(4)} ${server.padEnd(12)} ${name}` +
        ` (${result.seconds} s, ${Math.round(result.peak)} MB)` +
        (result.reason ? `\n      ${result.reason}` : ""),
    );
  }
  if (!skip && compared.every((server) => sides.includes(server))) {
    comparePictures(
      name,
      ran.flatMap((result, index) => (compared.includes(sides[index]) ? result.pictures : [])),
    );
  }
}

rmSync(work, { recursive: true, force: true });
console.log("");
for (const [key, count] of [...counts].sort()) console.log(`${key}: ${count}`);
if (unexpected.length > 0) console.log(`\nFailing on talia and not listed: ${unexpected.join(" ")}`);
if (fixed.length > 0) console.log(`\nListed as failing and passing now: ${fixed.join(" ")}`);
if (flaky.length > 0) console.log(`\nPassed only when tried again:\n${flaky.join("\n")}`);
console.log(`\nResults: ${resultsFile}`);
process.exitCode = unexpected.length > 0 ? 1 : 0;
