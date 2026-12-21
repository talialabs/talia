// Drives upstream's server for record.sh: see there.
//
//   node record.mjs <bin.ts> <work dir> <output>
import { execFileSync, spawn } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const [bin, work, output] = process.argv.slice(2);
const base = join(work, "base");
const state = join(base, "userdata");
const QUIET_MS = 400;

const freePort = () =>
  new Promise((resolve) => {
    const server = createServer().listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });

const start = (port) => {
  const child = spawn(
    process.execPath,
    [bin, "serve", "--port", String(port), "--host", "127.0.0.1", "--base-dir", base],
    { cwd: join(work, "cwd"), stdio: ["ignore", "pipe", "pipe"] },
  );
  const server = { child, port, output: "" };
  child.stdout.on("data", (data) => (server.output += data));
  child.stderr.on("data", (data) => (server.output += data));
  server.exit = new Promise((resolve) =>
    child.on("exit", (code, signal) => resolve({ code, signal })),
  );
  return server;
};

const ready = async (server) => {
  const url = `http://127.0.0.1:${server.port}/.well-known/t3/environment`;
  for (let attempt = 0; attempt < 600; attempt += 1) {
    if (server.child.exitCode !== null) break;
    const response = await fetch(url).catch(() => undefined);
    await response?.arrayBuffer();
    if (response?.status === 200) return;
    await sleep(200);
  }
  throw new Error(`upstream's server did not come up:\n${server.output.slice(-4000)}`);
};

const open = async (port, token) => {
  const socket = new WebSocket(`ws://127.0.0.1:${port}/ws?orchestrationProtocol=2`, {
    headers: { authorization: `Bearer ${token}` },
  });
  const client = { socket, received: [], last: Date.now() };
  socket.addEventListener("message", (event) => {
    client.received.push(JSON.parse(event.data));
    client.last = Date.now();
  });
  client.closed = new Promise((resolve) =>
    socket.addEventListener("close", (event) =>
      resolve({ code: event.code, reason: event.reason }),
    ),
  );
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve);
    socket.addEventListener("error", () => reject(new Error("the socket did not open")));
  });
  return client;
};

/** Sends each message and records what comes back until it is quiet. */
const converse = async (client, messages) => {
  const steps = [];
  for (const send of messages) {
    client.socket.send(JSON.stringify(send));
    client.last = Date.now();
    while (Date.now() - client.last < QUIET_MS) await sleep(20);
    steps.push({ send, receive: client.received.splice(0) });
  }
  return steps;
};

const request = (id, tag, payload) => ({ _tag: "Request", id, tag, payload, headers: [] });

const folders = (root, prefix = "") =>
  readdirSync(root, { withFileTypes: true })
    // Atomic writes in progress leave folders with random names.
    .filter((entry) => entry.isDirectory() && !entry.name.startsWith("t3-write-"))
    .flatMap((entry) => {
      const path = join(prefix, entry.name);
      return [path, ...folders(join(root, entry.name), path)];
    })
    .sort();

const recorded = {};
const first = start(await freePort());
await ready(first);

recorded.folders = folders(base);
recorded.stateMode = (statSync(state).mode & 0o777).toString(8);
const runtime = JSON.parse(readFileSync(join(state, "server-runtime.json"), "utf8"));
recorded.runtimeState = {
  keys: Object.keys(runtime),
  mode: (statSync(join(state, "server-runtime.json")).mode & 0o777).toString(8),
  origin: runtime.origin.replace(String(first.port), "<port>"),
};

const second = start(await freePort());
recorded.secondInstance = { ...(await second.exit), message: second.output.includes("already owns") };

const { token } = JSON.parse(
  execFileSync(process.execPath, [bin, "auth", "session", "issue", "--base-dir", base, "--json"], {
    encoding: "utf8",
  }),
);
const client = await open(first.port, token);
recorded.conversation = await converse(client, [
  { _tag: "Ping" },
  request("1", "nobody.knowsThis", {}),
  // Its payload cannot be decoded: a one-shot method that ends as a defect.
  request("2", "orchestration.getThreadTitles", {}),
  // Stays open after its first item.
  request("3", "orchestration.subscribePromptSuggestion", { threadId: "thread:none" }),
  { _tag: "Interrupt", requestId: "3", interruptors: [] },
]);

first.child.kill("SIGTERM");
recorded.stop = { socket: await client.closed, exit: await first.exit };
recorded.stop.runtimeStateRemoved = !existsSync(join(state, "server-runtime.json"));

const again = start(await freePort());
await ready(again);
again.child.kill("SIGINT");
recorded.again = { exit: await again.exit };

writeFileSync(output, `${JSON.stringify(recorded, null, 2)}\n`);
