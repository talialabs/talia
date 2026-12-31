// Starting and, always, stopping a server under test.
//
// A server is a command line with placeholders: {port}, {base_dir}, {project}
// and {upstream}. It must listen on 127.0.0.1:{port}, keep its state under
// {base_dir}, and print a pairing credential as upstream's does: a line
// `Token: <credential>` or a URL ending `#token=<credential>`.
import { spawn } from "node:child_process";
import { randomInt } from "node:crypto";
import { createWriteStream, readdirSync, readFileSync } from "node:fs";
import { createServer } from "node:net";
import { setTimeout as delay } from "node:timers/promises";

const running = new Set();
const sandboxes = new Set();

const isFree = (port) =>
  new Promise((resolve, reject) => {
    const server = createServer();
    server.on("error", (error) => (error.code === "EADDRINUSE" ? resolve(false) : reject(error)));
    server.listen(port, "127.0.0.1", () => server.close(() => resolve(true)));
  });

/**
 * A port nobody has. It is below those that the system gives to connections and to whoever takes any
 * port (from 32768 on Linux, 49152 on macOS): one of those may be somebody else's before the server listens.
 */
export async function freePort() {
  for (;;) {
    const port = randomInt(15_000, 32_000);
    if (await isFree(port)) return port;
  }
}

const signalGroup = (pid, signal) => {
  try {
    process.kill(-pid, signal);
  } catch {
    // Already gone.
  }
};

/** Whether every process of the group has ended within `ms`. */
async function groupEnds(pid, ms) {
  const deadline = Date.now() + ms;
  for (;;) {
    try {
      process.kill(-pid, 0);
    } catch {
      return true;
    }
    if (Date.now() > deadline) return false;
    await delay(25);
  }
}

/** Kills every process that inherited one of the sandboxes' environments. */
function killStragglers(dirs) {
  if (dirs.size === 0) return;
  const markers = [...dirs].map((dir) => `PARITY_SANDBOX=${dir}`);
  for (const entry of readdirSync("/proc")) {
    if (!/^\d+$/.test(entry) || Number(entry) === process.pid) continue;
    try {
      const environment = readFileSync(`/proc/${entry}/environ`, "utf8").split("\0");
      if (markers.some((marker) => environment.includes(marker))) process.kill(Number(entry), "SIGKILL");
    } catch {
      // Not ours to read, or gone meanwhile.
    }
  }
}

/** The last resort, for when the runner itself is dying. */
export function killEverything() {
  for (const pid of running) signalGroup(pid, "SIGKILL");
  killStragglers(sandboxes);
}

/** `onDeath` hears of a server that ends without `stop` having been called. */
export async function startServer({ command, upstream, sandbox, port, readyTimeoutMs = 120_000, onDeath }) {
  const line = command
    .replaceAll("{port}", String(port))
    .replaceAll("{base_dir}", sandbox.base)
    .replaceAll("{project}", sandbox.project)
    .replaceAll("{upstream}", upstream);
  const child = spawn("/bin/sh", ["-c", line], {
    cwd: sandbox.project,
    env: sandbox.env,
    detached: true,
    stdio: ["ignore", "pipe", "pipe"],
  });
  running.add(child.pid);
  sandboxes.add(sandbox.dir);

  const log = createWriteStream(sandbox.serverLog, { flags: "a" });
  let output = "";
  const collect = (chunk) => {
    log.write(chunk);
    if (output.length < 1_000_000) output += chunk;
  };
  child.stdout.on("data", collect);
  child.stderr.on("data", collect);
  let exit;
  let stopping = false;
  /** How it ended: `signal SIGKILL`, `code 101`, or nothing while it runs. */
  const ended = () =>
    exit === undefined ? undefined : typeof exit === "number" ? `code ${exit}` : `signal ${exit}`;
  const tail = () => output.split("\n").slice(-30).join("\n");
  const exited = new Promise((resolve) => {
    const gone = (how) => {
      exit = how;
      if (!stopping) onDeath?.({ ended, tail });
      resolve(how);
    };
    child.on("exit", (code, signal) => gone(signal ?? code));
    child.on("error", (error) => gone(error.message));
  });

  const stop = async () => {
    stopping = true;
    // The whole group, not only the shell: the server is still writing its
    // database after the shell that started it has gone.
    signalGroup(child.pid, "SIGTERM");
    if (!(await groupEnds(child.pid, 15_000))) {
      signalGroup(child.pid, "SIGKILL");
      await groupEnds(child.pid, 5_000);
    }
    await exited;
    killStragglers(new Set([sandbox.dir]));
    running.delete(child.pid);
    log.end();
  };

  const origin = `http://127.0.0.1:${port}`;
  const deadline = Date.now() + readyTimeoutMs;
  for (;;) {
    // eslint-disable-next-line no-control-regex
    const plain = output.replace(/\u001b\[[0-9;]*m/g, "");
    const token = /^Token:[ \t]*([\w-]+)[ \t]*$/m.exec(plain)?.[1] ?? /#token=([\w-]+)/.exec(plain)?.[1];
    if (token) {
      const answer = await fetch(`${origin}/.well-known/t3/environment`).catch(() => undefined);
      if (answer?.ok) return { origin, port, token, stop, output: () => output, ended, tail };
    }
    if (exit !== undefined || Date.now() > deadline) {
      await stop();
      const what = exit !== undefined ? `exited (${exit})` : `was not ready in ${readyTimeoutMs / 1000}s`;
      throw new Error(`the server ${what}: ${line}\n${tail()}`);
    }
    await delay(50);
  }
}
