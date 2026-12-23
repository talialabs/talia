// What upstream's own `t3 triage` does with scripted agents on `PATH` in a
// temporary home, what its menu reads, and the `--help` of the commands, into
// tests/fixtures/triage.json.
//
//   . scripts/upstream-env.sh && node crates/talia-cli/tests/oracle/triage.mjs

import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { PassThrough } from "node:stream";
import { fileURLToPath, pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const here = path.dirname(fileURLToPath(import.meta.url));
const bin = path.join(upstream, "apps/server/src/bin.ts");
const load = (file) => import(pathToFileURL(path.join(upstream, file)));

const top = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "talia-triage-")));

// Each with programs of these names, which end with this code. `mode` 0o644 is
// a file nobody can run.
const RUNS = [
  { name: "none", agents: {} },
  { name: "none with flags", agents: {}, args: ["--model", "x"] },
  { name: "not installed", agents: { claude: {} }, args: ["--agent", "antigravity"] },
  { name: "nothing installed", agents: {}, args: ["--agent", "codex"] },
  { name: "claude", agents: { claude: {} } },
  { name: "codex with a model", agents: { codex: {} }, args: ["--model", "gpt 5"] },
  { name: "antigravity", agents: { agy: {} }, args: ["--model", "g"] },
  { name: "a dash for a model", agents: { codex: {} }, args: ["--model", "-"] },
  { name: "a number below zero for a model", agents: { codex: {} }, args: ["--model", "-1.5"] },
  { name: "a dashed model after =", agents: { claude: {} }, args: ["--model=--yolo"] },
  { name: "chosen of three", agents: { claude: {}, codex: {}, agy: {} }, args: ["--agent", "codex"] },
  { name: "three and no terminal", agents: { claude: {}, codex: {}, agy: {} } },
  { name: "not executable", agents: { claude: { mode: 0o644 }, codex: {} } },
  { name: "claude fails", agents: { claude: { code: 3 } } },
  {
    name: "codex fails with a folder of its own",
    agents: { codex: { code: 7 } },
    env: { CODEX_HOME: "  /elsewhere/codex  " },
  },
  { name: "antigravity fails, blank folder", agents: { agy: { code: 1 } }, env: { GEMINI_HOME: " " } },
  { name: "killed", agents: { claude: { signal: "KILL" } } },
];

function run(test, at) {
  const root = path.join(top, `run${at}`);
  const programs = path.join(root, "bin");
  const home = path.join(root, "home");
  const base = path.join(root, "base");
  for (const dir of [programs, home]) fs.mkdirSync(dir, { recursive: true });
  for (const [name, { code = 0, mode = 0o755, signal }] of Object.entries(test.agents)) {
    const ends = signal ? `kill -${signal} $$` : `exit ${code}`;
    const script = `#!/bin/sh\n{ pwd; printf '%s\\n' "\${0##*/}" "$@"; } >"$HOME/started"\n${ends}\n`;
    fs.writeFileSync(path.join(programs, name), script, { mode });
  }
  const ran = spawnSync(
    process.execPath,
    [bin, "triage", ...(test.args ?? []), "--base-dir", base],
    { env: { HOME: home, PATH: programs, ...test.env }, cwd: root, encoding: "utf8" },
  );
  const sessions = path.join(base, "userdata", "triage");
  const [session] = fs.readdirSync(sessions);
  const started = path.join(home, "started");
  const normalize = (text) => text.replaceAll(root, "<TOP>").replaceAll(session, "<session>");
  return {
    ...test,
    code: ran.status,
    stdout: normalize(ran.stdout),
    stderr: normalize(failure(ran.stderr)),
    started: fs.existsSync(started) ? normalize(fs.readFileSync(started, "utf8")) : null,
  };
}

const failure = (stderr) => {
  const thrown = stderr.match(/ERROR \(#\d+\): \w+: ([^]*?)\n {4}at /);
  return thrown ? `${thrown[1]}\n` : stderr;
};

// Lines the parser refuses: its first error.
const REFUSED = [
  ["--model", "-x"],
  ["--model", "--agent", "claude"],
  ["--model", "-5x"],
  ["--model"],
  ["--agent", "-x"],
];

function refused(args) {
  const ran = spawnSync(process.execPath, [bin, "triage", ...args], {
    env: { HOME: top, PATH: top },
    encoding: "utf8",
  });
  return { args, code: ran.status, error: ran.stderr.match(/^ERRORS?\n {2}(.*)$/m)?.[1] };
}

// The "Server process" line for what lies in server-runtime.json.
const state = { version: 1, pid: 1, port: 3773, origin: "http://127.0.0.1:3773", startedAt: "t" };
const SERVERS = [
  null,
  "",
  "not JSON",
  JSON.stringify(state),
  `  ${JSON.stringify({ ...state, serverVersion: "1.2.3", extra: true })}\n`,
  JSON.stringify({ ...state, pid: 2147483646, serverVersion: "1.2.3" }),
  JSON.stringify({ ...state, pid: 0 }),
  JSON.stringify({ ...state, version: 2 }),
  JSON.stringify({ ...state, port: undefined }),
  JSON.stringify({ ...state, startedAt: undefined }),
];

function server(file, at) {
  const root = path.join(top, `server${at}`);
  const base = path.join(root, "base");
  fs.mkdirSync(path.join(base, "userdata"), { recursive: true });
  if (file !== null) fs.writeFileSync(path.join(base, "userdata", "server-runtime.json"), file);
  spawnSync(process.execPath, [bin, "triage", "--base-dir", base], {
    env: { HOME: root, PATH: root },
    cwd: root,
    encoding: "utf8",
  });
  const sessions = path.join(base, "userdata", "triage");
  const [session] = fs.readdirSync(sessions);
  const context = fs.readFileSync(path.join(sessions, session, "context.md"), "utf8");
  return { file, line: context.split("\n").find((line) => line.startsWith("- Server process:")) };
}

// The menu: each line is typed once it has been asked; then the input ends.
const ANSWERS = [
  ["1"],
  [" 2 "],
  ["3"],
  ["CLAUDE"],
  ["  Antigravity\t"],
  ["", "4", "0", "01", "claude code", "codex"],
  ["9"],
  [],
];

async function menus() {
  const { pickAgent } = await load("apps/server/src/cli/triage.ts");
  const Effect = await load("apps/server/node_modules/effect/dist/Effect.js");
  const agents = [
    { id: "claude", label: "Claude Code" },
    { id: "codex", label: "Codex" },
    { id: "antigravity", label: "Antigravity" },
  ];
  const found = [];
  for (const answers of ANSWERS) {
    const input = new PassThrough();
    const output = new PassThrough();
    const left = [...answers];
    let said = "";
    output.on("data", (chunk) => {
      said += chunk;
      if (!String(chunk).endsWith("> ")) return;
      setImmediate(() => (left.length > 0 ? input.write(`${left.shift()}\n`) : input.end()));
    });
    const picked = await Effect.runPromise(pickAgent(agents, input, output));
    found.push({ answers, picked: picked?.id ?? null, said });
  }
  return found;
}

const HELP = [
  ["triage"],
  ["app"],
  ["feedback"],
  ["workflow", "list"],
  ["environment", "link"],
];

const help = HELP.map((words) => {
  const ran = spawnSync(process.execPath, [bin, ...words, "--help"], {
    env: { HOME: top, PATH: top },
    encoding: "utf8",
  });
  return { words, text: ran.stdout };
});

try {
  const saved = {
    runs: RUNS.map(run),
    refused: REFUSED.map(refused),
    servers: SERVERS.map(server),
    menus: await menus(),
    help,
  };
  const fixtures = path.join(here, "../fixtures/triage.json");
  fs.writeFileSync(fixtures, `${JSON.stringify(saved, null, 1)}\n`);
} finally {
  fs.rmSync(top, { recursive: true, force: true });
}
