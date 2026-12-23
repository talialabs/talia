// Writes tests/fixtures/service2.json: what upstream does to the registered
// background service of OpenCode after an update. Each case runs upstream's
// `replaceOutdatedService`, with the client it pins, on real processes: a
// `sleep` as the old service, fixtures/service2-opencode.sh as `opencode`, and
// an HTTP server here as the services' API. Everything is in a temporary folder.
import { execFileSync, spawn } from "node:child_process";
import * as fs from "node:fs";
import { createServer } from "node:http";
import * as os from "node:os";
import * as path from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Cause = await bare("effect/Cause");
const Exit = await bare("effect/Exit");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const base = "packages/provider-opencode/src/server/";
const { replaceOutdatedService } = await load(`${base}v2/OpenCode2Service.ts`);
const Runtime = await load(`${base}OpenCodeRuntime.ts`);

const NEW = "2.3.4";
const OLD = "2.0.0";
const authorization = `Basic ${Buffer.from("opencode:made-up").toString("base64")}`;

/** Each differs from the plain replacement in what it names. */
const cases = {
  replaced: {},
  "kept-terminals-none": { handoff: "none" },
  "terminals-cannot-move-and-sigterm-ignored": { handoff: 503, old: "stubborn" },
  "program-is-1": { version: "1.18.32" },
  "configured-elsewhere": { configured: "http://localhost:{port}" },
  "already-current": { old_version: NEW },
  "another-process-answers": { info: "other-pid" },
  "not-ready": { info: 503 },
  "no-health-protocol": { info: 404 },
  "nothing-registered": { old: "none" },
  "stop-fails": { old: "unreaped" },
  "start-fails": { fails: true },
  "new-service-hangs-once": { info: "first-hangs" },
};

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const read = (file) => {
  try {
    return fs.readFileSync(file, "utf8");
  } catch {
    return undefined;
  }
};
/** The state `ps` shows, empty once it is gone. */
const state = (pid) => {
  try {
    return execFileSync("ps", ["-o", "stat=", "-p", String(pid)], { encoding: "utf8" }).trim();
  } catch {
    return "";
  }
};

async function run(name, spec) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "service2-"));
  const file = path.join(dir, "state", "opencode", "service.json");
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.mkdirSync(path.join(dir, "config", "opencode"), { recursive: true });
  fs.writeFileSync(
    path.join(dir, "config", "opencode", "service.json"),
    JSON.stringify({ env: { FROM_CONFIG: "1", XDG_STATE_HOME: "/elsewhere" } }),
  );
  const program = path.join(dir, "opencode");
  fs.copyFileSync(path.join(crate, "tests/fixtures/service2-opencode.sh"), program);
  fs.chmodSync(program, 0o755);
  fs.writeFileSync(path.join(dir, "version"), spec.version ?? NEW);
  if (spec.fails) fs.writeFileSync(path.join(dir, "fails"), "");

  const posts = [];
  let asked = false;
  const starts = () => (read(path.join(dir, "started")) ?? "").trim().split("\n").filter(Boolean);
  const server = createServer((request, response) => {
    const answer = (status, body) => {
      response.writeHead(status, { "content-type": "application/json" });
      response.end(body === undefined ? "" : JSON.stringify(body));
    };
    const authorized = request.headers.authorization === authorization;
    if (request.method === "GET" && request.url === "/api/info") {
      asked = true;
      if (!authorized) return answer(401, {});
      const info = JSON.parse(read(file) ?? "null");
      if (info === null) return answer(503, {});
      if (spec.info === 404) return answer(404);
      if (spec.info === "first-hangs" && String(info.pid) === starts()[0]?.split(" ")[0]) return;
      const pid = spec.info === "other-pid" ? info.pid + 1 : info.pid;
      return answer(spec.info === 503 ? 503 : 200, { version: info.version, pid });
    }
    posts.push(`${request.method} ${request.url}${authorized ? "" : " without the password"}`);
    if (request.url === "/api/experimental/persistent-pty/shutdown") return answer(204);
    if (spec.handoff === 503) return answer(503, {});
    const ticket = { directory: "/work", instanceID: "i1", ticket: "t1", expiresAt: 4102444800000 };
    return answer(200, { handoff: spec.handoff === "none" ? null : ticket });
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  const { port } = server.address();
  const url = `http://127.0.0.1:${port}`;

  // The old service: ours to reap, or a child of one that never reaps it.
  let old;
  let ended;
  let holder;
  if (spec.old === "unreaped") {
    const written = path.join(dir, "old");
    holder = spawn("sh", ["-c", `sleep 60 & echo $! >"${written}"; exec sleep 60`], {
      stdio: "ignore",
    });
    while (!read(written)?.endsWith("\n")) await sleep(5);
    old = Number(read(written));
  } else if (spec.old !== "none") {
    const ready = path.join(dir, "ready");
    const trap = spec.old === "stubborn" ? "trap '' TERM; " : "";
    const child = spawn("sh", ["-c", `${trap}: >"${ready}"; exec sleep 60`], { stdio: "ignore" });
    child.on("exit", (_, signal) => (ended = signal));
    while (!fs.existsSync(ready)) await sleep(5);
    old = child.pid;
  }
  if (old !== undefined) {
    const info = { url, pid: old, version: spec.old_version ?? OLD, password: "made-up" };
    fs.writeFileSync(file, JSON.stringify(info));
  }

  const environment = {
    HOME: dir,
    PATH: "/usr/bin:/bin",
    XDG_STATE_HOME: path.join(dir, "state"),
    XDG_CONFIG_HOME: path.join(dir, "config"),
    ELECTRON_RUN_AS_NODE: "1",
    PARITY: dir,
    SERVICE_URL: url,
  };
  const exit = await Effect.runPromiseExit(
    replaceOutdatedService({
      binaryPath: program,
      serverUrl: (spec.configured ?? "http://127.0.0.1:{port}").replace("{port}", port),
      environment,
    }).pipe(
      Effect.provideService(Runtime.OpenCodeRuntime, {
        runOpenCodeCommand: () =>
          Effect.succeed({ stdout: `opencode v${spec.version ?? NEW}`, stderr: "", code: 0 }),
      }),
      Effect.provide(NodeServices.layer),
    ),
  );
  await sleep(100);

  const started = starts().map((line) => line.split(" "));
  const registered = JSON.parse(read(file) ?? "null");
  const record = JSON.parse(read(`${file}.pty-handoff`) ?? "null");
  const env = Object.fromEntries(
    (read(path.join(dir, "env")) ?? "")
      .split("\n")
      .map((line) => [line.slice(0, line.indexOf("=")), line.slice(line.indexOf("=") + 1)]),
  );
  const seen = {
    asked,
    posts,
    old:
      old === undefined
        ? null
        : spec.old === "unreaped"
          ? state(old).startsWith("Z")
            ? "ended, not reaped"
            : "alive"
          : (ended ?? "alive"),
    started: started.map(([pid, ...args]) => ({ args: args.join(" "), alive: state(pid) !== "" })),
    registered:
      registered === null ? null : registered.pid === old ? "the old one" : registered.version,
    env:
      started.length === 0
        ? null
        : {
            handoff: env.OPENCODE_PTY_HANDOFF ? JSON.parse(env.OPENCODE_PTY_HANDOFF) : null,
            from_config: env.FROM_CONFIG ?? null,
            state_home: path.relative(dir, env.XDG_STATE_HOME),
            electron: env.ELECTRON_RUN_AS_NODE ?? null,
          },
    record: record === null ? null : record.handoff,
    error: Exit.isSuccess(exit)
      ? null
      : String(Cause.squash(exit.cause).message).replace(/\d+ is still/, "<pid> is still"),
  };

  for (const [pid] of started) if (state(pid) !== "") process.kill(Number(pid), "SIGKILL");
  if (holder !== undefined) holder.kill("SIGKILL");
  if (old !== undefined && spec.old !== "unreaped" && ended === undefined) {
    process.kill(old, "SIGKILL");
  }
  server.closeAllConnections();
  server.close();
  fs.rmSync(dir, { recursive: true, force: true });
  return { name, spec, seen };
}

const out = [];
for (const [name, spec] of Object.entries(cases)) {
  out.push(await run(name, spec));
  console.error(name, JSON.stringify(out.at(-1).seen));
}
const fixture = path.join(crate, "tests/fixtures/service2.json");
fs.writeFileSync(fixture, `${JSON.stringify(out, null, 2)}\n`);
