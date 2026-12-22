// Starts upstream's real server with a private home and the scripted `claude`
// instances of ../fixtures/scenarios.json, and records the `providers` part of
// its config: at once (instances still being checked) and after a refresh.
//
//   node server-config.mjs <empty working folder> <port>
//
// Run by regenerate.sh. tests/it/upstream.rs builds the same folder and
// compares talia with the recording.
import { spawn, execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const [root, port] = process.argv.slice(2);
if (!upstream || !root || !port) {
  console.error("usage: TALIA_UPSTREAM=… node server-config.mjs <folder> <port>");
  process.exit(2);
}
const here = import.meta.dirname;
const scenarios = JSON.parse(fs.readFileSync(path.join(here, "../fixtures/scenarios.json"), "utf8"));
const fake = path.join(here, "../fixtures/fake-claude");

const write = (file, text) => {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text);
};

const instances = { ...scenarios.others };
let defaultBin;
for (const scenario of scenarios.claude) {
  const folder = path.join(root, "cases", scenario.name);
  for (const [name, content] of Object.entries(scenario.files)) {
    write(path.join(folder, name), typeof content === "string" ? content : JSON.stringify(content));
  }
  fs.copyFileSync(fake, path.join(folder, "claude"));
  fs.chmodSync(path.join(folder, "claude"), 0o755);
  const config = { ...scenario.config };
  if (scenario.name === "claudeAgent") defaultBin = folder;
  else config.binaryPath = path.join(root, "cases", scenario.name, scenario.binary ?? "claude");
  if (scenario.home) config.homePath = path.join(folder, "home");
  instances[scenario.name] = {
    driver: "claudeAgent",
    ...(scenario.displayName ? { displayName: scenario.displayName } : {}),
    ...(scenario.accentColor ? { accentColor: scenario.accentColor } : {}),
    ...(scenario.environment ? { environment: scenario.environment } : {}),
    ...(scenario.enabled === undefined ? {} : { enabled: scenario.enabled }),
    ...(Object.keys(config).length ? { config } : {}),
  };
}
const home = path.join(root, "home");
const cwd = path.join(root, "cwd");
const base = path.join(root, "base");
fs.mkdirSync(home, { recursive: true });
fs.mkdirSync(cwd, { recursive: true });
// Without update checks the server fetches no model manifest and no latest
// versions: what it lists is what it ships.
write(
  path.join(base, "userdata/settings.json"),
  JSON.stringify({ enableProviderUpdateChecks: false, providerInstances: instances }, null, 2),
);

const env = { PATH: `${defaultBin}:${path.dirname(process.execPath)}:/usr/bin:/bin`, HOME: home };
const bin = path.join(upstream, "apps/server/src/bin.ts");
const log = fs.openSync(path.join(root, "server.log"), "w");
const server = spawn(
  process.execPath,
  [bin, "serve", "--port", port, "--host", "127.0.0.1", "--base-dir", base],
  { cwd, env, stdio: ["ignore", log, log], detached: true },
);
const sleep = (millis) => new Promise((resolve) => setTimeout(resolve, millis));

const skill = (description, more = "") => `---\ndescription: ${description}\n${more}---\nDo it.\n`;
/** The skills of a project and of the user's home. */
const folderFiles = {
  "work/.claude/skills/pack/SKILL.md": skill("Packs a box"),
  "work/.claude/skills/weigh/SKILL.md": skill("Weighs it", "disable-model-invocation: true\n"),
  "home/.claude/skills/greet/SKILL.md": skill("Greets"),
  "home/.claude/skills/hidden/SKILL.md": skill("Not for people", "user-invocable: false\n"),
};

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
  socket.addEventListener("message", (event) => {
    const frame = JSON.parse(String(event.data));
    if (frame._tag === "Exit") pending.get(String(frame.requestId))?.(frame.exit);
  });
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve);
    socket.addEventListener("error", () => reject(new Error("the socket did not open")));
  });
  let id = 0;
  const call = async (tag, payload) => {
    const requestId = String(++id);
    const exit = new Promise((resolve) => pending.set(requestId, resolve));
    socket.send(JSON.stringify({ _tag: "Request", id: requestId, tag, payload, headers: [] }));
    const result = await exit;
    if (result._tag !== "Success") throw new Error(`${tag}: ${JSON.stringify(result)}`);
    return result.value;
  };

  const first = (await call("server.getConfig", {})).providers;
  const refreshed = (await call("server.refreshProviders", {})).providers;
  const settled = (await call("server.getConfig", {})).providers;
  const unknown = (await call("server.refreshProviders", { instanceId: "no_such" })).providers;
  if (JSON.stringify(unknown) !== JSON.stringify(settled)) {
    throw new Error("an unknown instance changed the list");
  }
  // What Claude offers in one folder, and in one that is gone.
  for (const [name, text] of Object.entries(folderFiles)) write(path.join(root, name), text);
  const folders = {};
  for (const folder of ["work", "gone"]) {
    const wanted = { instanceId: "claudeAgent", cwd: path.join(root, folder), workspaceSnapshotsOnDemand: true };
    const catalog = { providerCatalogsOnDemand: true, machineCatalog: true };
    folders[folder] = [
      (await call("server.refreshProviders", wanted)).providers,
      (await call("server.refreshProviders", { ...wanted, ...catalog })).providers,
    ];
  }
  socket.close();
  if (JSON.stringify(refreshed) !== JSON.stringify(settled)) {
    throw new Error("the refresh answered something else than the config");
  }
  const recording = JSON.stringify({ first, settled, folderFiles, folders }, null, 1).split(root).join("<root>");
  fs.writeFileSync(path.join(here, "../fixtures/upstream-config.json"), `${recording}\n`);
  await writeData(settled);
}

/** What talia embeds: the other drivers as upstream lists them while they are
 * off, and the Claude Code versions upstream rates. */
async function writeData(settled) {
  const data = (name, value) =>
    fs.writeFileSync(path.join(here, "../../data", name), `${JSON.stringify(value, null, 2)}\n`);
  const drivers = {};
  for (const id of ["codex", "cursor", "fx", "opencode", "antigravity", "kiro", "pi", "muse", "agent"]) {
    const found = settled.find((provider) => provider.instanceId === id);
    // The instance, its home and the time are talia's to fill in; usage limits
    // are not built.
    const { instanceId, continuation, usageLimits, ...template } = found;
    delete template.checkedAt;
    if (template.versionAdvisory) delete template.versionAdvisory.checkedAt;
    delete template.driver;
    drivers[found.driver] = template;
  }
  data("disabled.json", drivers);

  const { satisfiesSemverRange } = await import(
    pathToFileURL(path.join(upstream, "packages/shared/src/semver.ts")).href
  );
  const read = (file) => JSON.parse(fs.readFileSync(path.join(upstream, file), "utf8"));
  const release = read("apps/server/package.json").version;
  const policy = read("apps/server/src/provider/model-manifest.json").compatibility.find(
    (entry) => entry.driver === "claudeAgent" && satisfiesSemverRange(release, entry.t3CodeRange),
  );
  const { recommendedRange, recommendedVersion, ranges } = policy;
  data("claude-policy.json", { recommendedVersion, recommendedRange, ranges });
}

try {
  await main();
} finally {
  // The group: the server and the scripted CLIs that never answer.
  try {
    process.kill(-server.pid, "SIGKILL");
  } catch {}
}
