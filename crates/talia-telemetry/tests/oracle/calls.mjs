// What upstream's real server answers to the calls this crate has, and what its
// `stoppableProcessGroup` says about made-up process tables. Writes
// ../fixtures/calls.json. Run through regenerate.sh.
import { execFileSync, spawn } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";

const [root, port] = process.argv.slice(2);
const upstream = process.env.TALIA_UPSTREAM;
const serverSource = path.join(upstream, "apps/server/src");

const write = (name, text) => {
  const file = path.join(root, name);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text);
};
const off = JSON.stringify({ disableAutoMode: "disable" });
const files = {
  "home/.claude/settings.json": "{}",
  "project/.claude/settings.json": JSON.stringify({ permissions: { disableAutoMode: "disable" } }),
  "local/.claude/settings.local.json": off,
  "allowed/.claude/settings.json": JSON.stringify({ disableAutoMode: false }),
  "broken/.claude/settings.json": "{",
  "work/.claude/settings.json": off,
};
for (const [name, text] of Object.entries(files)) write(name, text);
for (const name of ["plain", "cwd"]) fs.mkdirSync(path.join(root, name));
const instances = {
  claude_work: { driver: "claudeAgent", config: { homePath: "{root}/work" } },
  codex_other: { driver: "codex", config: {} },
};
const fill = (value) => JSON.parse(JSON.stringify(value).replaceAll("{root}", root));
write("base/userdata/settings.json", JSON.stringify({ enableProviderUpdateChecks: false, providerInstances: fill(instances) }));

// Upstream reports to its own service unless told not to.
const env = {
  PATH: `${path.dirname(process.execPath)}:/usr/bin:/bin`,
  HOME: path.join(root, "home"),
  T3CODE_TELEMETRY_ENABLED: "false",
};
const bin = path.join(serverSource, "bin.ts");
const base = path.join(root, "base");
const cwd = path.join(root, "cwd");
const log = fs.openSync(path.join(root, "server.log"), "w");
const server = spawn(process.execPath, [bin, "serve", "--port", port, "--host", "127.0.0.1", "--base-dir", base], {
  cwd,
  env,
  stdio: ["ignore", log, log],
});
const sleep = (millis) => new Promise((resolve) => setTimeout(resolve, millis));
let listener;

// A dev server an agent started: its own group, not a child of the server.
const listen = async () => {
  const program = `require("node:http").createServer((q, s) => s.end()).listen(0, "127.0.0.1", function () { console.log(this.address().port) })`;
  listener = spawn(process.execPath, ["-e", program], {
    env: { ...env, T3CODE_THREAD_ID: "thread:oracle" },
    stdio: ["ignore", "pipe", "inherit"],
    detached: true,
  });
  const exited = new Promise((resolve) => listener.once("exit", (code, signal) => resolve(signal)));
  const line = await new Promise((resolve) => listener.stdout.once("data", resolve));
  return { pid: listener.pid, port: Number(String(line).trim()), exited };
};

async function main() {
  const origin = `127.0.0.1:${port}`;
  for (let tries = 0; ; tries++) {
    const up = await fetch(`http://${origin}/.well-known/t3/environment`).then((r) => r.ok, () => false);
    if (up) break;
    if (tries > 240 || server.exitCode !== null) throw new Error("upstream did not start; see server.log");
    await sleep(500);
  }
  const token = execFileSync(process.execPath, [bin, "auth", "session", "issue", "--base-dir", base, "--token-only"], {
    cwd,
    env,
    encoding: "utf8",
  }).trim();
  const socket = new WebSocket(`ws://${origin}/ws?orchestrationProtocol=2`, {
    headers: { authorization: `Bearer ${token}` },
  });
  const pending = new Map();
  const chunks = new Map();
  socket.addEventListener("message", (event) => {
    const frame = JSON.parse(String(event.data));
    if (frame._tag === "Exit") pending.get(String(frame.requestId))?.(frame.exit);
    if (frame._tag === "Chunk") {
      socket.send(JSON.stringify({ _tag: "Ack", requestId: frame.requestId }));
      chunks.get(String(frame.requestId))?.(frame.values);
    }
  });
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve);
    socket.addEventListener("error", () => reject(new Error("the socket did not open")));
  });
  let id = 0;
  const request = (tag, payload) => {
    const requestId = String(++id);
    const exit = new Promise((resolve) => pending.set(requestId, resolve));
    socket.send(JSON.stringify({ _tag: "Request", id: requestId, tag, payload, headers: [] }));
    return { requestId, exit };
  };
  const call = (tag, payload) => request(tag, payload).exit;

  const limits = [];
  for (const [instanceId, folder] of [
    ["claudeAgent", "plain"],
    ["claudeAgent", "project"],
    ["claudeAgent", "local"],
    ["claudeAgent", "allowed"],
    ["claudeAgent", "broken"],
    ["claudeAgent", "not-there"],
    ["claude_work", "plain"],
    ["claude_work", "project"],
    ["codex_other", "project"],
    ["nobody", "project"],
  ]) {
    const exit = await call("server.getProviderRuntimeModeLimits", { instanceId, cwd: path.join(root, folder) });
    limits.push({ instanceId, folder, exit });
  }

  const activity = await call("server.reportClientActivity", {
    clientId: "tab",
    clientKind: "web",
    visible: true,
    focused: true,
    recentlyInteracted: true,
    scopes: [{ type: "server-config" }],
    observedAt: new Date().toISOString(),
  });

  const dev = await listen();
  const subscription = request("subscribeDiscoveredLocalServers", {});
  const first = await new Promise((resolve) => chunks.set(subscription.requestId, resolve));
  const listed = { ...first[0], servers: first[0].servers.filter((found) => found.port === dev.port) };
  socket.send(JSON.stringify({ _tag: "Interrupt", requestId: subscription.requestId, interruptors: [] }));
  const stop = {
    otherPort: await call("preview.stopLocalServer", { pid: dev.pid, port: dev.port === 1 ? 2 : dev.port - 1 }),
    stopped: await call("preview.stopLocalServer", { pid: dev.pid, port: dev.port }),
    signal: await dev.exited,
    again: await call("preview.stopLocalServer", { pid: dev.pid, port: dev.port }),
  };
  socket.close();

  const { stoppableProcessGroup } = await import(path.join(serverSource, "preview/PortScanner.ts"));
  // Small tables, so that shared groups and ancestors are common.
  let seed = 7;
  const random = (below) => {
    seed = (seed * 48271) % 2147483647;
    return seed % below;
  };
  const groups = [];
  for (let n = 0; n < 400; n++) {
    const rows = [[1, 0, 1]];
    for (let pid = 2; pid < 12; pid++) {
      const parent = 1 + random(pid - 1);
      const group = [pid, rows[parent - 1][2], 1 + random(pid - 1)][random(3)];
      rows.push([pid, parent, group]);
    }
    const table = new Map(rows.map(([pid, ppid, pgid]) => [pid, { pid, ppid, pgid }]));
    const serverPid = 2 + random(6);
    const answers = rows.map(([pid]) => stoppableProcessGroup(table, pid, serverPid));
    groups.push({ serverPid, rows, answers });
  }

  const found = listed.servers[0];
  if (found === undefined) throw new Error("upstream did not list the server");
  const recorded = {
    files,
    instances,
    limits,
    activity,
    listed,
    ran: { pid: dev.pid, port: dev.port },
    stop,
    groups,
  };
  fs.writeFileSync(path.join(import.meta.dirname, "../fixtures/calls.json"), `${JSON.stringify(recorded)}\n`);
}

let code = 0;
try {
  await main();
} catch (error) {
  console.error(error);
  code = 1;
}
listener?.kill("SIGKILL");
server.kill("SIGINT");
await Promise.race([new Promise((resolve) => server.once("exit", resolve)), sleep(10_000)]);
if (server.exitCode === null) server.kill("SIGKILL");
process.exit(code);
