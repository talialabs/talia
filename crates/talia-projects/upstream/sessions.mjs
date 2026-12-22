// What `agentSessions.scan` of upstream's real server finds in a made-up home
// with sessions of Claude, Codex and Pi. Writes tests/fixtures/sessions.json;
// src/history/mod.rs plants the same folders and compares.
//
//   crates/talia-projects/upstream/sessions.sh
//
// In paths and texts `{root}` stands for the temporary folder, `{20 kB}` and
// `{2 MB}` for that much text.
import { execFileSync, spawn } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { zstdCompressSync } from "node:zlib";

const upstream = process.env.TALIA_UPSTREAM;
const [root, port] = process.argv.slice(2);
if (!upstream || !root || !port) {
  console.error("usage: TALIA_UPSTREAM=… node sessions.mjs <empty folder> <port>");
  process.exit(2);
}

const lines = (...records) =>
  records.map((record) => `${typeof record === "string" ? record : JSON.stringify(record)}\n`).join("");
const claude = (cwd, more = {}) => lines({ type: "user", cwd, message: { role: "user", content: "Hello" }, ...more });
const codex = (cwd, more = {}) =>
  lines(
    { timestamp: "2026-12-01T10:00:00.000Z", type: "session_meta", payload: { id: "x", cwd, ...more } },
    { type: "response_item", payload: { type: "message", role: "user", content: [] } },
  );
const pi = (cwd) => lines({ type: "session", version: 3, id: "s", cwd }, { type: "message", id: "m" });
const id = (n) => `019a0000-0000-7000-8000-${String(n).padStart(12, "0")}`;
const rollout = (day, n, more = "") => `home/.codex/sessions/2026/12/${day}/rollout-2026-12-${day}T10-00-00-${id(n)}${more}.jsonl`;
const config = (...rest) => `[core]\n\tbare = false\n${rest.join("\n")}\n`;
const remote = (name, url) => `[remote "${name}"]\n\turl = ${url}\n\tfetch = +refs/heads/*:refs/remotes/${name}/*`;

const files = {
  // Claude: the folder's name says nothing, the records do.
  "home/.claude/projects/app/one.jsonl": lines({ type: "summary", summary: "x" }, "", { type: "user", cwd: "" }) + claude("{root}/work/app"),
  "home/.claude/projects/app/two.jsonl": claude("{root}/work/app/"),
  "home/.claude/projects/app/notes.txt": claude("{root}/work/plain"),
  "home/.claude/projects/app/empty.jsonl": "",
  "home/.claude/projects/app/deep/three.jsonl": claude("{root}/work/plain"),
  "home/.claude/projects/image/one.jsonl": claude("{root}/work/image", { message: { content: "{2 MB}" } }),
  "home/.claude/projects/image/two.jsonl": lines({ type: "user", message: "{20 kB}", cwd: "{root}/work/image" }),
  "home/.claude/projects/broken/one.jsonl": lines("not json", '{"cwd": 3}', "[1,2]", '{"type":"user","cwd":"{root}/work/bro') + claude("{root}/work/broken"),
  "home/.claude/projects/broken/two.jsonl": '{"type":"user","cwd":"{root}/work/broken"}',
  "home/.claude/projects/broken/three.jsonl": '{"type":"user","cwd":"{root}/work/broken","message":"cut',
  "home/.claude/projects/broken/four.jsonl": '{"type":"user","cwd":"{root}/work/bro',
  "home/.claude/projects/payload/one.jsonl": lines({ type: "x", payload: 3 }, { type: "x", payload: { text: "é", cwd: "{root}/work/payload" } }),
  "home/.claude/projects/linked/one.jsonl": claude("{root}/work/alias"),
  "home/.claude/projects/tree/one.jsonl": claude("{root}/work/app-tree"),
  "home/.claude/projects/tree/two.jsonl": claude("{root}/work/bare-tree"),
  "home/.claude/projects/tree/three.jsonl": claude("{root}/work/lost-tree"),
  "home/.claude/projects/sub/one.jsonl": claude("{root}/work/app/sub"),
  "home/.claude/projects/below/one.jsonl": claude("{root}/work/app/packages/ui"),
  "home/.claude/projects/tilde/one.jsonl": claude("~/tilde"),
  "home/.claude/projects/never/home.jsonl": claude("{root}/home"),
  "home/.claude/projects/never/tmp.jsonl": claude("{root}/tmp"),
  "home/.claude/projects/never/downloads.jsonl": claude("{root}/home/Downloads/thing"),
  "home/.claude/projects/never/own.jsonl": claude("{root}/base/worktrees/x"),
  "home/.claude/projects/never/hidden.jsonl": claude("{root}/work/hidden"),
  "home/.claude/projects/never/other.jsonl": claude("{root}/else/.t3/worktrees/y"),
  "home/.claude/projects/never/gone.jsonl": claude("{root}/work/gone"),
  "home/.claude/projects/never/file.jsonl": claude("{root}/work/file"),
  "home/.claude/projects/never/relative.jsonl": claude("work/app"),
  "home/.claude/projects/never/space.jsonl": claude("{root}/work/space "),
  // Other accounts of Claude.
  "home/second/projects/a/one.jsonl": claude("{root}/work/second") + claude("{root}/work/app"),
  "home/second/projects/a/two.jsonl": claude("{root}/work/app"),
  "home/off/projects/a/one.jsonl": claude("{root}/work/off"),
  "home/named/projects/a/one.jsonl": claude("{root}/work/named"),
  // Codex.
  [rollout("01", 1)]: codex("{root}/work/app"),
  [rollout("01", 2)]: codex("{root}/work/codex", { source: "cli", base_instructions: "{20 kB}" }),
  [rollout("02", 2, `_${id(3)}`)]: codex("{root}/work/codex"),
  [rollout("02", 4)]: codex("{root}/work/codex", { source: { subagent: "review" } }),
  [rollout("02", 5)]: codex("{root}/home/Documents/Codex/chat"),
  [rollout("03", 6)]: codex("{root}/home/Documents/Codex/loose"),
  [rollout("03", 7)]: codex("{root}/base/scratch"),
  "home/.codex/sessions/2026/12/03/other.jsonl": codex("{root}/work/plain"),
  // Pi, which is on in the settings.
  "home/.pi/agent/sessions/--work--/one.jsonl": pi("{root}/work/pi"),
  "home/.pi/agent/sessions/--work--/two.jsonl": lines({ type: "message", cwd: "{root}/work/plain" }) + pi("{root}/work/pi"),
  "home/.pi/agent/sessions/flat.jsonl": '{"type":"session","cwd":"{root}/work/app"',
  "home/flat/one.jsonl": pi("{root}/work/pi-flat"),
  // The folders.
  "work/file": "",
  "work/app/.git/config": config(remote("fork", "https://github.com/someone/app.git"), remote("origin", "git@github.com:Example/App.git")),
  "work/app/.git/worktrees/app-tree/commondir": "../..\n",
  "work/app-tree/.git": "gitdir: {root}/work/app/.git/worktrees/app-tree\n",
  "work/app/sub/.git": "gitdir: ../.git/modules/sub\n",
  "work/app/.git/modules/sub/config": config('[remote "origin"]', '\turl = "https://gitlab.com/group/part/sub.git" ; comment'),
  "work/store.git/config": `[core]\n\tbare\n${remote("origin", "https://user:secret@example.test/team/store")}\n`,
  "work/store.git/worktrees/bare-tree/commondir": "../..",
  "work/bare-tree/.git": "gitdir: ../store.git/worktrees/bare-tree",
  "work/lost-tree/.git": "gitdir: {root}/work/nowhere/.git/worktrees/lost-tree\n",
  "work/image/.git/config": config(remote("upstream", "ssh://git@ssh.dev.azure.com/v3/org/project/repo")),
  "work/broken/.git/config": config(),
  "work/codex/.git/config": config('[remote "origin"] url = /srv/git/codex.git'),
  "work/pi/.git": "nothing",
};
const folders = [
  "home/tilde", "home/Downloads/thing", "home/Documents/Codex/chat", "home/Documents/Codex/loose", "tmp",
  "base/worktrees/x", "base/scratch", "else/.t3/worktrees/y", "work/plain", "work/payload", "work/space ",
  "work/app/packages/ui", "work/second", "work/off", "work/named", "work/moved", "work/pi-flat", "work/packed",
  "home/.claude/projects/app/folder.jsonl",
];
const links = {
  "work/alias": "app",
  "work/hidden": "../base/worktrees/x",
  "work/project-alias": "broken",
  "home/again": ".claude",
};
const databases = {
  "home/.codex/state_5.sqlite": `
    CREATE TABLE threads (id TEXT PRIMARY KEY, project_id TEXT);
    CREATE TABLE project_roots (project_id TEXT, path TEXT, position INTEGER);
    INSERT INTO threads VALUES ('${id(5)}', 'p'), ('${id(7)}', 'p'), ('${id(1)}', 'p');
    INSERT INTO project_roots VALUES ('p', '{root}/work/plain', 1), ('p', '{root}/work/moved', 0);`,
};
const compressed = { [`${rollout("04", 8)}.zst`]: codex("{root}/work/packed") };
/** Every session was written at another time; two folders share one. */
const start = Date.parse("2026-12-10T08:00:00.000Z");
const times = Object.fromEntries(
  [...Object.keys(files), ...Object.keys(compressed)]
    .filter((name) => name.endsWith(".jsonl") || name.endsWith(".zst"))
    .map((name, index) => [name, start + index * 61_007]),
);
times["home/.pi/agent/sessions/--work--/one.jsonl"] = start;
times["home/.pi/agent/sessions/--work--/two.jsonl"] = start;
times["home/flat/one.jsonl"] = start;

const steps = [
  { name: "a used home", tree: { folders: Object.fromEntries(folders.map((name) => [name, true])), files, compressed, links, databases, times } },
  {
    name: "a session whose folder comes too late",
    tree: { files: { "home/.claude/projects/late/one.jsonl": lines({ type: "x", text: "{2 MB}" }) + claude("{root}/work/plain") } },
  },
];
const accounts = {
  second: { driver: "claudeAgent", config: { homePath: "~/second" } },
  again: { driver: "claudeAgent", config: { homePath: "{root}/home/again" } },
  off: { driver: "claudeAgent", enabled: false, config: { homePath: "~/off" } },
  named: { driver: "claudeAgent", environment: [{ name: "CLAUDE_CONFIG_DIR", value: "~/named", sensitive: false }] },
  pi: { driver: "pi", enabled: true },
  flat: { driver: "pi", enabled: true, environment: [{ name: "PI_CODING_AGENT_SESSION_DIR", value: "~/flat", sensitive: false }] },
};
const projects = { "p-app": "{root}/work/app", "p-broken": "{root}/work/project-alias", "p-other": "{root}/work/moved/none" };

const fill = (value) =>
  JSON.parse(
    JSON.stringify(value)
      .replaceAll("{root}", root)
      .replaceAll("{20 kB}", "x".repeat(20_000))
      .replaceAll("{2 MB}", "x".repeat(2_000_000)),
  );
const blank = (value) => JSON.parse(JSON.stringify(value).replaceAll(root, "{root}"));

function plant(tree) {
  const at = (name) => path.join(root, name);
  for (const name of Object.keys(tree.folders ?? {})) fs.mkdirSync(at(name), { recursive: true });
  const write = (name, bytes) => {
    fs.mkdirSync(path.dirname(at(name)), { recursive: true });
    fs.writeFileSync(at(name), bytes);
  };
  for (const [name, text] of Object.entries(tree.files ?? {})) write(name, text);
  for (const [name, text] of Object.entries(tree.compressed ?? {})) write(name, zstdCompressSync(Buffer.from(text)));
  for (const [name, target] of Object.entries(tree.links ?? {})) fs.symlinkSync(target, at(name));
  for (const [name, script] of Object.entries(tree.databases ?? {})) {
    const database = new DatabaseSync(at(name));
    database.exec(script);
    database.close();
  }
  // Half a millisecond on: a double holds the seconds, and Node cuts off what is less than one.
  for (const [name, millis] of Object.entries(tree.times ?? {})) {
    fs.utimesSync(at(name), (millis + 0.5) / 1000, (millis + 0.5) / 1000);
  }
}

const base = path.join(root, "base");
const cwd = path.join(root, "cwd");
for (const folder of [base, cwd, path.join(root, "home"), path.join(root, "tmp"), path.join(root, "work/moved/none")]) {
  fs.mkdirSync(folder, { recursive: true });
}
fs.mkdirSync(path.join(base, "userdata"));
fs.writeFileSync(
  path.join(base, "userdata/settings.json"),
  JSON.stringify({ enableProviderUpdateChecks: false, providerInstances: fill(accounts) }),
);
const env = {
  PATH: `${path.dirname(process.execPath)}:/usr/bin:/bin`,
  HOME: path.join(root, "home"),
  TMPDIR: path.join(root, "tmp"),
};
const bin = path.join(upstream, "apps/server/src/bin.ts");
const log = fs.openSync(path.join(root, "server.log"), "w");
const server = spawn(process.execPath, [bin, "serve", "--port", port, "--host", "127.0.0.1", "--base-dir", base], {
  cwd,
  env,
  stdio: ["ignore", log, log],
});
const sleep = (millis) => new Promise((resolve) => setTimeout(resolve, millis));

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

  const recorded = { accounts, projects, steps: [] };
  for (const step of steps) {
    plant(fill(step.tree));
    if (recorded.steps.length === 0) {
      for (const [projectId, workspaceRoot] of Object.entries(fill(projects))) {
        await call("projects.mutate", { type: "project.create", commandId: `c-${projectId}`, projectId, title: projectId, workspaceRoot });
      }
    }
    const answer = await call("agentSessions.scan", {});
    recorded.steps.push({ ...step, answer: { ...blank(answer), scannedAt: "now" } });
  }
  socket.close();
  const out = path.join(import.meta.dirname, "../tests/fixtures/sessions.json");
  fs.writeFileSync(out, `${JSON.stringify(recorded, null, 1)}\n`);
}

let code = 0;
try {
  await main();
} catch (error) {
  console.error(error);
  code = 1;
}
server.kill("SIGINT");
await Promise.race([new Promise((resolve) => server.once("exit", resolve)), sleep(10_000)]);
if (server.exitCode === null) server.kill("SIGKILL");
process.exit(code);
