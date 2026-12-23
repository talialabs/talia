// Starts upstream's real server with a private home and one scripted `claude`
// instance, changes its settings one step after another, and records every
// entry the config stream shows for it: the one at once, in which the models
// listed before are still there, and the one after the check.
//
//   . scripts/upstream-env.sh
//   node crates/talia-providers/tests/oracle/settings-change.mjs [port]
//
// tests/it/upstream.rs replays the steps with talia and compares.
import { spawn, execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { isDeepStrictEqual } from "node:util";

const upstream = process.env.TALIA_UPSTREAM;
const port = process.argv[2] ?? "43951";
if (!upstream) {
  console.error("usage: TALIA_UPSTREAM=… node settings-change.mjs [port]");
  process.exit(2);
}
const here = import.meta.dirname;
const scenarios = JSON.parse(fs.readFileSync(path.join(here, "../fixtures/scenarios.json"), "utf8"));
const fake = path.join(here, "../fixtures/fake-claude");
const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "talia-settings-change-")));

const write = (file, text) => {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text);
};

// Three CLIs, made from the signed-in one of the scenarios: it lists models of
// a gateway besides upstream's own, one lists none of those, and one never
// gets to say anything. Each is a second slow, so that the entry shown before
// its check is seen.
const signedIn = scenarios.claude.find((scenario) => scenario.name === "claudeAgent").files;
const full = { ...signedIn, "version-slow": "" };
const cases = {
  full,
  none: { ...full, "init.json": { ...full["init.json"], models: [] } },
  fails: { ...full, "init-exit": "1" },
};
for (const [name, files] of Object.entries(cases)) {
  for (const [file, content] of Object.entries(files)) {
    write(path.join(root, "cases", name, file), typeof content === "string" ? content : JSON.stringify(content));
  }
  fs.copyFileSync(fake, path.join(root, "cases", name, "claude"));
  fs.chmodSync(path.join(root, "cases", name, "claude"), 0o755);
}

/** The entry of the instance whose settings change. */
const claude = (cli, config = {}, more = {}) => ({
  driver: "claudeAgent",
  ...more,
  config: { binaryPath: `<root>/cases/${cli}/claude`, ...config },
});
const mine = [
  "local/mine",
  { slug: "local/other", name: "Other" },
];
const label = { displayName: "Mine", accentColor: "#123456" };
// `kept`: upstream goes on with the running instance, so the one entry it
// shows is the one a server has to show at once.
const steps = [
  { name: "a CLI that does not answer", entry: claude("fails") },
  { name: "the first one again", entry: claude("full") },
  { name: "models of one's own", entry: claude("full", { customModels: mine }) },
  { name: "one of them taken away", entry: claude("full", { customModels: mine.slice(1) }) },
  { name: "a CLI that lists none of the gateway's", entry: claude("none") },
  { name: "back to the gateway's", entry: claude("full") },
  { name: "no such program", entry: claude("nowhere") },
  { name: "the program again", entry: claude("full") },
  { name: "turned off", entry: claude("full", {}, { enabled: false }) },
  { name: "turned on", entry: claude("full") },
  { name: "a new name and colour", entry: claude("full", {}, label), kept: true },
  {
    name: "usage access granted",
    entry: claude("full", {}, { ...label, accentColor: "#654321", usageAccess: "allowed" }),
    kept: true,
  },
  { name: "name and colour taken away", entry: claude("full", {}, { usageAccess: "allowed" }), kept: true },
  { name: "settings that do not read", entry: claude("full", { customModels: 5 }) },
  { name: "readable again", entry: claude("full") },
  { name: "another home", entry: claude("fails", { homePath: "<root>/elsewhere" }) },
];
const first = claude("full");

const home = path.join(root, "home");
const cwd = path.join(root, "cwd");
const base = path.join(root, "base");
fs.mkdirSync(home, { recursive: true });
fs.mkdirSync(cwd, { recursive: true });
const instances = (entry) => ({ claudeAgent: JSON.parse(JSON.stringify(entry).split("<root>").join(root)) });
write(
  path.join(base, "userdata/settings.json"),
  JSON.stringify({ enableProviderUpdateChecks: false, providerInstances: instances(first) }, null, 2),
);

const env = { PATH: `${path.dirname(process.execPath)}:/usr/bin:/bin`, HOME: home };
const bin = path.join(upstream, "apps/server/src/bin.ts");
const log = fs.openSync(path.join(root, "server.log"), "w");
const server = spawn(
  process.execPath,
  [bin, "serve", "--port", port, "--host", "127.0.0.1", "--base-dir", base],
  { cwd, env, stdio: ["ignore", log, log], detached: true },
);
const sleep = (millis) => new Promise((resolve) => setTimeout(resolve, millis));

async function main() {
  const origin = `127.0.0.1:${port}`;
  for (let tries = 0; ; tries++) {
    const up = await fetch(`http://${origin}/.well-known/t3/environment`).then(
      (r) => r.ok,
      () => false,
    );
    if (up) break;
    if (tries > 240 || server.exitCode !== null) throw new Error("upstream did not start; see server.log");
    await sleep(500);
  }
  const token = execFileSync(
    process.execPath,
    [bin, "auth", "session", "issue", "--base-dir", base, "--token-only"],
    { cwd, env, encoding: "utf8" },
  ).trim();
  const socket = new WebSocket(`ws://${origin}/ws?orchestrationProtocol=2`, {
    headers: { authorization: `Bearer ${token}` },
  });
  const pending = new Map();
  /** Every entry the config stream showed since the list was last emptied. */
  let seen = [];
  let checkedAt;
  const note = (providers) => {
    const found = providers?.find((provider) => provider.instanceId === "claudeAgent");
    if (!found) return;
    const { checkedAt: at, ...entry } = found;
    checkedAt = at;
    if (!isDeepStrictEqual(seen.at(-1), entry)) seen.push(entry);
  };
  socket.addEventListener("message", (event) => {
    const frame = JSON.parse(String(event.data));
    if (frame._tag === "Exit") pending.get(String(frame.requestId))?.(frame.exit);
    if (frame._tag !== "Chunk") return;
    for (const item of frame.values) {
      if (item.type === "snapshot") note(item.config.providers);
      if (item.type === "providerStatuses") note(item.payload.providers);
    }
    socket.send(JSON.stringify({ _tag: "Ack", requestId: frame.requestId }));
  });
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve);
    socket.addEventListener("error", () => reject(new Error("the socket did not open")));
  });
  let id = 0;
  const send = (tag, payload) => {
    const requestId = String(++id);
    socket.send(JSON.stringify({ _tag: "Request", id: requestId, tag, payload, headers: [] }));
    return requestId;
  };
  const call = async (tag, payload) => {
    const exit = new Promise((resolve) => pending.set(String(id + 1), resolve));
    send(tag, payload);
    const result = await exit;
    if (result._tag !== "Success") throw new Error(`${tag}: ${JSON.stringify(result)}`);
    return result.value;
  };

  send("subscribeServerConfig", {});
  await call("server.refreshProviders", {});
  await sleep(2000);
  // The time of the recording, by which a model is "new" or not.
  const recording = { at: checkedAt, cases, first, before: seen.at(-1), steps: [] };
  for (const step of steps) {
    seen = [];
    await call("server.updateSettings", { patch: { providerInstances: instances(step.entry) } });
    await sleep(4000);
    if (seen.length === 0) throw new Error(`${step.name}: nothing was shown`);
    recording.steps.push({ ...step, shown: seen });
  }
  socket.close();
  const text = JSON.stringify(recording, null, 1).split(root).join("<root>");
  fs.writeFileSync(path.join(here, "../fixtures/settings-change.json"), `${text}\n`);
  for (const step of recording.steps) {
    console.log(
      `${step.name}: ${step.shown.map((e) => `${e.status}/${e.models.length}${e.modelsRetained ? " retained" : ""}`).join(" → ")}`,
    );
  }
}

try {
  await main();
} catch (error) {
  console.error(fs.readFileSync(path.join(root, "server.log"), "utf8").slice(-3000));
  throw error;
} finally {
  // The group: the server and the scripted CLIs.
  try {
    process.kill(-server.pid, "SIGKILL");
  } catch {}
  fs.rmSync(root, { recursive: true, force: true });
}
