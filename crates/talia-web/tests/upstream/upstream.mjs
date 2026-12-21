// Boots upstream's real server on a throwaway home and talks to it, for the
// recorders of talia-web, talia-config and talia-placeholders.
//
// Run through a record.sh, which sources scripts/upstream-env.sh. Everything
// recorded goes through `scrub`: the repository is public, so no host name,
// user name or path of the machine that recorded may end up in it.
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { hostname, tmpdir, userInfo } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

export const UPSTREAM = process.env.TALIA_UPSTREAM;
if (!UPSTREAM) throw new Error("run this through record.sh");

const freePort = () =>
  new Promise((resolve, reject) => {
    const server = createServer();
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });

/** Its own home, state, project folder and a PATH with only node, git and sh. */
function sandbox(settings) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "talia-record-")));
  const dirs = Object.fromEntries(
    ["home", "base", "project", "bin", "tmp"].map((name) => [name, join(root, name)]),
  );
  for (const dir of Object.values(dirs)) mkdirSync(dir, { recursive: true });
  mkdirSync(join(dirs.base, "userdata"));
  writeFileSync(join(dirs.base, "userdata", "settings.json"), JSON.stringify(settings));
  symlinkSync(process.execPath, join(dirs.bin, "node"));
  for (const tool of ["git", "sh", "bash"]) symlinkSync(`/usr/bin/${tool}`, join(dirs.bin, tool));
  const env = {
    HOME: dirs.home,
    PATH: dirs.bin,
    SHELL: "/bin/bash",
    USER: "tester",
    LOGNAME: "tester",
    LANG: "C.UTF-8",
    TMPDIR: dirs.tmp,
    TZ: "UTC",
    T3CODE_TELEMETRY_ENABLED: "false",
    // The names upstream would otherwise read from the machine.
    T3CODE_ENVIRONMENT_LABEL: "test-host",
    T3CODE_ENVIRONMENT_MACHINE_KIND: "server",
    // A proxy that refuses: the recorder reaches nothing outside.
    HTTP_PROXY: "http://127.0.0.1:9",
    HTTPS_PROXY: "http://127.0.0.1:9",
    NO_PROXY: "127.0.0.1,localhost",
    NODE_USE_ENV_PROXY: "1",
  };
  return { root, dirs, env };
}

/** Runs `body` against a fresh upstream server and always stops it. */
export async function withUpstream(body, { settings = { enableProviderUpdateChecks: false } } = {}) {
  const box = sandbox(settings);
  const port = await freePort();
  const child = spawn(
    process.execPath,
    [
      join(UPSTREAM, "apps/server/src/bin.ts"),
      "serve",
      "--port",
      String(port),
      "--host",
      "127.0.0.1",
      "--base-dir",
      box.dirs.base,
      box.dirs.project,
    ],
    { cwd: box.dirs.project, env: box.env, detached: true, stdio: ["ignore", "pipe", "pipe"] },
  );
  let log = "";
  child.stdout.on("data", (chunk) => (log += chunk));
  child.stderr.on("data", (chunk) => (log += chunk));
  const exited = new Promise((resolve) => child.on("exit", resolve));
  const kill = (signal) => {
    try {
      process.kill(-child.pid, signal);
    } catch {
      // Already gone.
    }
  };
  const onExit = () => kill("SIGKILL");
  process.on("exit", onExit);

  const origin = `http://127.0.0.1:${port}`;
  const clients = [];
  try {
    let token;
    for (let i = 0; !token; i++) {
      if (i > 1200 || child.exitCode !== null) throw new Error(`upstream did not start:\n${log}`);
      await delay(100);
      const found = /#token=([\w-]+)/.exec(log)?.[1] ?? /^Token:\s*([\w-]+)/m.exec(log)?.[1];
      if (found && (await fetch(`${origin}/.well-known/t3/environment`).catch(() => null))?.ok) {
        token = found;
      }
    }
    const signedIn = await fetch(`${origin}/api/auth/browser-session`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ credential: token }),
    });
    const cookie = signedIn.headers.getSetCookie()[0]?.split(";")[0];
    if (!cookie) throw new Error(`sign-in failed: ${signedIn.status}`);
    const connect = async (query) => {
      const client = await rpc(origin, cookie, query);
      clients.push(client);
      return client;
    };
    return await body({ origin, port, cookie, connect, sandbox: box, scrub: scrubber(box, port) });
  } finally {
    for (const client of clients) client.close();
    kill("SIGTERM");
    await Promise.race([exited, delay(15_000)]);
    kill("SIGKILL");
    process.off("exit", onExit);
    rmSync(box.root, { recursive: true, force: true, maxRetries: 3 });
  }
}

/** Effect RPC's JSON frames over one socket, acknowledging every chunk. */
async function rpc(origin, cookie, query = "") {
  const url = `${origin.replace(/^http/, "ws")}/ws?orchestrationProtocol=2${query}`;
  const socket = new WebSocket(url, { headers: { cookie } });
  const requests = new Map();
  let next = 1;
  let parts = "";
  socket.addEventListener("message", (event) => {
    let text = String(event.data);
    if (text.startsWith("\u001e")) {
      parts += text.slice(1);
      return;
    }
    text = parts + text;
    parts = "";
    for (const message of [JSON.parse(text)].flat()) {
      const request = requests.get(String(message.requestId));
      if (!request) continue;
      if (message._tag === "Chunk") {
        request.items.push(...message.values);
        socket.send(JSON.stringify({ _tag: "Ack", requestId: message.requestId }));
      }
      if (message._tag === "Exit") request.exit = message.exit;
      request.wake?.();
    }
  });
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve, { once: true });
    socket.addEventListener("error", () => reject(new Error("socket failed")), { once: true });
  });

  const send = (tag, payload) => {
    const id = String(next++);
    const request = { items: [], exit: undefined, wake: undefined };
    requests.set(id, request);
    socket.send(JSON.stringify({ _tag: "Request", id, tag, payload, headers: [] }));
    const until = async (done, ms) => {
      const deadline = Date.now() + ms;
      while (!done(request) && Date.now() < deadline) {
        await new Promise((resolve) => {
          const timer = setTimeout(resolve, Math.max(0, deadline - Date.now()));
          request.wake = () => {
            clearTimeout(timer);
            resolve();
          };
        });
      }
      return request;
    };
    const interrupt = () => socket.send(JSON.stringify({ _tag: "Interrupt", requestId: id }));
    return { request, until, interrupt };
  };

  return {
    /** The wire exit of a one-shot method. */
    async call(tag, payload = {}) {
      const { until } = send(tag, payload);
      const request = await until((r) => r.exit !== undefined, 30_000);
      if (!request.exit) throw new Error(`${tag}: no answer`);
      return request.exit;
    },
    /** The items a stream sends until it is quiet for `quiet` ms or ends. */
    async stream(tag, payload = {}, { quiet = 1500 } = {}) {
      const { request, until, interrupt } = send(tag, payload);
      await until((r) => r.items.length > 0 || r.exit !== undefined, 30_000);
      let seen = -1;
      while (request.exit === undefined && request.items.length !== seen) {
        seen = request.items.length;
        await delay(quiet);
      }
      const answer = { items: [...request.items] };
      if (request.exit) answer.exit = request.exit;
      else interrupt();
      return answer;
    },
    close: () => socket.close(),
  };
}

const escape = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** Replaces what differs between runs and machines by stable names. */
export function scrubber(box, port) {
  const uuids = new Map();
  const host = hostname();
  const user = userInfo().username;
  const home = userInfo().homedir;
  const rules = [
    [new RegExp(escape(box.root), "g"), "<root>"],
    [new RegExp(escape(home), "g"), "<home>"],
    [new RegExp(escape(host), "gi"), "test-host"],
    [new RegExp(`\\b${escape(user)}\\b`, "g"), "tester"],
    [new RegExp(`127\\.0\\.0\\.1:${port}`, "g"), "127.0.0.1:<port>"],
    [new RegExp(`(t3_session_)${port}(_[0-9a-f]+)?`, "g"), "$1<port>"],
    [/\b\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z\b/g, "<time>"],
  ];
  return (value) => {
    let text = JSON.stringify(value, null, 1);
    for (const [pattern, replacement] of rules) text = text.replace(pattern, replacement);
    text = text.replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, (uuid) => {
      if (!uuids.has(uuid)) uuids.set(uuid, `<uuid-${uuids.size + 1}>`);
      return uuids.get(uuid);
    });
    return JSON.parse(text);
  };
}
