// A talia server in a temporary home with the invented projects and threads of turns.mjs, made over
// its socket as a client would make them, with a clock that says what turns.mjs says.
import { execFileSync } from "node:child_process";
import { chmodSync, closeSync, cpSync, mkdirSync, mkdtempSync, openSync, readFileSync, realpathSync, rmSync, writeFileSync, writeSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

import { freePort, startServer } from "../../parity/lib/run/server.mjs";
import { BOARD, MEDIA, NOW, PROJECTS, THREADS as ALWAYS } from "./turns.mjs";

const THREADS = process.env.LOOKS_MEDIA ? [BOARD, MEDIA, ...ALWAYS] : ALWAYS;
const HERE = fileURLToPath(new URL(".", import.meta.url));

/** The clock is moved by a shim that only Linux can load: elsewhere the server has the real time. */
const MOVES_CLOCK = process.platform === "linux";

/** The server's clock: the two numbers clock.c reads, in a file both sides open. */
function makeClock(path) {
  writeFileSync(path, Buffer.alloc(16));
  const write = (at, seconds) => {
    const bytes = Buffer.alloc(8);
    bytes.writeBigInt64LE(BigInt(seconds));
    const file = openSync(path, "r+");
    writeSync(file, bytes, 0, 8, at);
    closeSync(file);
  };
  return {
    path,
    /** From now on the server is at `time` (milliseconds). */
    set(time) {
      write(0, Math.round((time - Date.now()) / 1000));
    },
    /** From now on the server stays at `time`: the web app measures ages against its clock. */
    stop(time) {
      write(8, Math.round(time / 1000));
    },
    /** The agent moves it too (claude.mjs), so it is read from the file. */
    now: () => Date.now() + (MOVES_CLOCK ? Number(readFileSync(path).readBigInt64LE()) * 1000 : 0),
  };
}

/** One socket: `call` for an answer, `first` for the first item of a stream. */
export async function connect(origin, token) {
  const url = `${origin.replace(/^http/, "ws")}/ws?orchestrationProtocol=2`;
  const socket = new WebSocket(url, { headers: { authorization: `Bearer ${token}` } });
  const waiting = new Map();
  let next = 0;
  socket.addEventListener("message", ({ data }) => {
    for (const message of [JSON.parse(data)].flat()) {
      const call = waiting.get(String(message.requestId));
      if (!call) continue;
      if (message._tag === "Chunk") {
        call.item(message.values[0]);
        socket.send(JSON.stringify({ _tag: "Ack", requestId: message.requestId }));
      } else if (message._tag === "Exit") {
        waiting.delete(String(message.requestId));
        call.exit(message.exit);
      }
    }
  });
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve, { once: true });
    socket.addEventListener("error", () => reject(new Error("the server refused the socket")), { once: true });
  });
  const request = (tag, payload, handlers) => {
    const id = String((next += 1));
    waiting.set(id, handlers);
    socket.send(JSON.stringify({ _tag: "Request", id, tag, payload, headers: [] }));
    return id;
  };
  return {
    call: (tag, payload) =>
      new Promise((resolve, reject) => {
        request(tag, payload, {
          item: () => {},
          exit: (exit) => (exit._tag === "Success" ? resolve(exit.value) : reject(new Error(`${tag}: ${JSON.stringify(exit.cause)}`))),
        });
      }),
    first: (tag, payload) =>
      new Promise((resolve, reject) => {
        const id = request(tag, payload, {
          item: (item) => {
            waiting.delete(id);
            socket.send(JSON.stringify({ _tag: "Interrupt", requestId: id, interruptors: [] }));
            resolve(item);
          },
          exit: (exit) => reject(new Error(`${tag} ended: ${JSON.stringify(exit.cause)}`)),
        });
      }),
    close: () => socket.close(),
  };
}

async function pairingToken(origin, bearer) {
  const response = await fetch(`${origin}/api/auth/pairing-token`, {
    method: "POST",
    headers: { authorization: `Bearer ${bearer}`, "content-type": "application/json" },
    body: "{}",
  });
  if (!response.ok) throw new Error(`no pairing token: ${response.status}`);
  return (await response.json()).credential;
}

async function bearerFor(origin, code) {
  const body = new URLSearchParams({
    grant_type: "urn:ietf:params:oauth:grant-type:token-exchange",
    subject_token: code,
    subject_token_type: "urn:t3:params:oauth:token-type:environment-bootstrap",
    requested_token_type: "urn:ietf:params:oauth:token-type:access_token",
    client_label: "looks",
    client_device_type: "desktop",
  });
  const response = await fetch(`${origin}/oauth/token`, { method: "POST", body });
  if (!response.ok) throw new Error(`no session: ${response.status}`);
  return (await response.json()).access_token;
}

/** Its own HOME, state, projects and PATH: nothing of this machine's is in it. */
function makeSandbox() {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "looks-")));
  const home = join(dir, "home");
  const base = join(dir, "base");
  const bin = join(dir, "bin");
  for (const path of [home, join(base, "userdata"), bin, join(dir, "tmp")]) mkdirSync(path, { recursive: true });
  const claude = join(bin, "claude");
  writeFileSync(claude, `#!/bin/sh\nexec '${process.execPath}' '${join(HERE, "claude.mjs")}' "$@"\n`);
  chmodSync(claude, 0o755);
  const settings = {
    // The machine's own name would be in the pictures.
    environmentName: "Workshop",
    textGenerationModelSelection: { instanceId: "claudeAgent", model: "claude-haiku-4-5" },
    enableProviderUpdateChecks: false,
    providerInstances: { claudeAgent: { driver: "claudeAgent", enabled: true, config: { binaryPath: claude } } },
  };
  writeFileSync(join(base, "userdata", "settings.json"), JSON.stringify(settings));
  writeFileSync(join(home, ".gitconfig"), "[user]\n\tname = Keeper\n\temail = keeper@example.com\n[init]\n\tdefaultBranch = main\n");

  const clock = makeClock(join(dir, "clock"));
  const shim = join(dir, "clock.so");
  if (MOVES_CLOCK) execFileSync("cc", ["-shared", "-fPIC", "-O2", "-o", shim, join(HERE, "clock.c"), "-ldl"]);
  const env = {
    HOME: home,
    PATH: `${bin}:/usr/bin:/bin`,
    SHELL: "/bin/bash",
    USER: "keeper",
    LANG: "C.UTF-8",
    TZ: "UTC",
    TMPDIR: join(dir, "tmp"),
    GIT_CONFIG_GLOBAL: join(home, ".gitconfig"),
    GIT_CONFIG_NOSYSTEM: "1",
    T3CODE_TELEMETRY_ENABLED: "false",
    TALIA_AGENT_SCOPES: "",
    // A proxy that refuses: nothing is fetched.
    HTTP_PROXY: "http://127.0.0.1:9",
    HTTPS_PROXY: "http://127.0.0.1:9",
    NO_PROXY: "127.0.0.1,localhost",
    ...(MOVES_CLOCK && { LD_PRELOAD: shim, LOOKS_CLOCK: clock.path }),
    // How `startServer` finds what is left over.
    PARITY_SANDBOX: dir,
    // Where the scripted agent says how it reaches the server's tools (agent.mjs).
    ...(process.env.LOOKS_AGENT && { LOOKS_AGENT: process.env.LOOKS_AGENT }),
  };
  const projects = new Map();
  for (const project of PROJECTS) {
    const path = join(dir, "projects", project.id);
    mkdirSync(path, { recursive: true });
    writeFileSync(join(path, "README.md"), `# ${project.title}\n`);
    if (process.env.LOOKS_MEDIA && project.id === MEDIA.project) cpSync(join(HERE, "media"), join(path, "media"), { recursive: true });
    const git = (...args) => execFileSync("git", args, { cwd: path, env: { ...env, LD_PRELOAD: "" } });
    git("init", "--quiet");
    git("add", "-A");
    git("commit", "--quiet", "-m", "Initial commit");
    if (project.branch !== "main") git("checkout", "--quiet", "-b", project.branch);
    projects.set(project.id, { ...project, path });
  }
  return { dir, env, base, project: projects.values().next().value.path, serverLog: join(dir, "server.log"), clock, projects };
}

/**
 * Starts the server and fills it. `server` is its program, `web` the built web app it serves.
 * The clock ends at `NOW`.
 */
export async function makeWorld({ server: program, web }) {
  const sandbox = makeSandbox();
  let server;
  const stop = async () => {
    // What the server's processes left over is found in /proc, which only Linux has.
    await server?.stop().catch((error) => {
      if (error.code !== "ENOENT") throw error;
    });
    rmSync(sandbox.dir, { recursive: true, force: true, maxRetries: 3 });
  };
  try {
    sandbox.clock.set(NOW - THREADS[0].at - 60_000);
    const port = await freePort();
    const command = `'${program}' serve --static-dir '${web}' --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}`;
    server = await startServer({ command, sandbox, port });
    const { origin } = server;
    const bearer = await bearerFor(origin, server.token);
    const rpc = await connect(origin, bearer);
    const environment = await (await fetch(`${origin}/.well-known/t3/environment`)).json();

    for (const project of sandbox.projects.values()) {
      await rpc.call("projects.mutate", { type: "project.create", commandId: `command-${project.id}`, projectId: project.id, title: project.title, workspaceRoot: project.path });
    }

    const shell = async () => (await rpc.first("orchestration.subscribeShell", {})).snapshot;
    const reached = (thread, until) => {
      if (!thread) return false;
      if (until === "approval") return Boolean(thread.pendingRuntimeRequest);
      if (until === "running") return thread.status === "running";
      return thread.status === until;
    };
    const dispatch = (body) => rpc.call("orchestration.dispatchCommand", body);
    for (const thread of THREADS) {
      sandbox.clock.set(NOW - thread.at);
      const project = sandbox.projects.get(thread.project);
      await dispatch({
        type: "thread.create", createdBy: "user", creationSource: "web", commandId: `command-${thread.id}`,
        threadId: thread.id, projectId: project.id, title: thread.title,
        modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
        runtimeMode: thread.mode ?? "full-access", interactionMode: "default",
        branch: project.branch, worktreePath: null,
      });
      await dispatch({
        type: "message.dispatch", commandId: `message-${thread.id}`, createdBy: "user", creationSource: "web",
        threadId: thread.id, messageId: `message-${thread.id}`, text: thread.prompt, attachments: [],
        deliveryIntent: "auto", dispatchMode: { type: "start_immediately" },
      });
      const deadline = Date.now() + 30_000;
      for (;;) {
        const found = (await shell()).threads.find((t) => t.id === thread.id);
        if (reached(found, thread.until)) break;
        if (Date.now() > deadline) throw new Error(`${thread.id} did not reach ${thread.until}: ${JSON.stringify(found)}`);
        await delay(100);
      }
      // A turn that waits or runs says the last of its words a moment later.
      if (thread.until !== "completed" && thread.until !== "failed") await delay(1_500);
      for (const step of thread.after) {
        if (step === "settle") await dispatch({ type: "thread.settle", commandId: `settle-${thread.id}`, threadId: thread.id });
        if (step === "visit") {
          await dispatch({ type: "thread.visit", commandId: `visit-${thread.id}`, threadId: thread.id, visitedAt: new Date(sandbox.clock.now() + 1_000).toISOString() });
        }
      }
    }
    sandbox.clock.stop(NOW);
    const snapshot = await shell();
    rpc.close();
    return {
      origin,
      environment,
      sandbox,
      /** A way in for one more client. */
      pairingToken: () => pairingToken(origin, bearer),
      /** What the native app reads at its start. */
      session: async () => {
        const token = await bearerFor(origin, await pairingToken(origin, bearer));
        return { origin, environmentId: environment.environmentId, label: environment.label, token };
      },
      snapshot,
      stop,
    };
  } catch (error) {
    if (server) console.error(server.output().split("\n").slice(-20).join("\n"));
    await stop();
    throw error;
  }
}
