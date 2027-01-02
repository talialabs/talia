// The app with a server of its own and invented threads, without a window, until somebody stops it (Linux):
//   node run.mjs <folder that `get` filled> [--dark] [--size 1360x860] [--thread fog] [--slow <ms there and back>:<kB a second>] [--clock]
//   node run.mjs <folder> --stop      ends the app and the server of that folder and deletes both homes; also what a hard kill left
// Everything it writes is in that folder: a home for the app, one for the server, the socket for ask.mjs, `pid`. After 30 minutes it
// ends by itself. The first line it prints that begins with `ready` or `stops` says how the start went.
// The time stands still in the app; with --clock it goes on, so that what comes after a while does come.
// `kill -USR1 $(cat <folder>/pid)` cuts the line between the two, and the next one gives it back.
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, openSync, readFileSync, readdirSync, readlinkSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { connect, createServer } from "node:net";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const refuse = (why) => { console.log(`stops: ${why}`); process.exit(1); };
const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: { stop: { type: "boolean" }, dark: { type: "boolean" }, clock: { type: "boolean" }, size: { type: "string", default: "1360x860" }, thread: { type: "string", default: "fog" }, slow: { type: "string", default: "0:0" } },
});
if (positionals.length !== 1 || !existsSync(join(positionals[0], "talia-native")) || !existsSync(join(positionals[0], "talia"))) refuse("this needs one folder, which `get` has filled");
const folder = realpathSync(positionals[0]);
const temporary = join(folder, "temporary");
const [app, server] = ["talia-native", "talia"].map((name) => join(folder, name));

const read = (path) => { try { return readFileSync(path, "utf8"); } catch { return ""; } };
/** The run.mjs of this folder. The number in `pid` alone proves nothing: after a hard kill another process may have it. */
const running = () => {
  const pid = Number(read(join(folder, "pid")));
  const words = pid ? read(`/proc/${pid}/cmdline`).split("\0") : [];
  return words.some((word) => word.endsWith("run.mjs")) && words.some((word) => existsSync(word) && realpathSync(word) === folder) ? pid : undefined;
};
const tidy = () => { for (const name of ["temporary", "socket", "pid"]) rmSync(join(folder, name), { recursive: true, force: true, maxRetries: 3 }); };

if (values.stop) {
  const pid = running();
  if (pid) process.kill(pid, "SIGTERM");
  for (let i = 0; i < 600 && running(); i += 1) await delay(100);
  if (running()) refuse(`${pid} does not end. It is yours: look at it`);
  // What is left after a hard kill: only programs of this folder, and what its server started.
  for (const id of readdirSync("/proc").filter((name) => /^\d+$/.test(name))) {
    let program = "";
    try { program = readlinkSync(`/proc/${id}/exe`); } catch { continue; }
    if (program !== app && program !== server && !read(`/proc/${id}/environ`).includes(`PARITY_SANDBOX=${temporary}/`)) continue;
    try { process.kill(Number(id), "SIGKILL"); } catch { /* gone meanwhile */ }
  }
  await delay(200);
  tidy();
  process.exit(0);
}

const [wait, rate] = values.slow.split(":").map(Number);
if (!(wait >= 0 && rate >= 0)) refuse("--slow <ms there and back>:<kB a second, 0 for no limit>");
if (existsSync(join(folder, "pid"))) refuse("one runs in this folder, or was killed hard: run.mjs <folder> --stop");

/** The line between the app and the server, one for all connections: what comes in goes out later, and no faster than `rate`. */
const line = { cut: false, sockets: new Set() };
function between(port) {
  const pass = (way, from, to) => {
    let last = 0;
    // Timers of different lengths may come in another order than they were set.
    const waits = [];
    from.on("data", (bytes) => {
      const now = performance.now();
      way.free = Math.max(way.free, now) + (rate ? bytes.length / rate : 0);
      last = way.free + wait / 2;
      // No more than a quarter of a second is on its way: the sender has to feel that the line is slow.
      if (way.free - now > 250) from.pause();
      waits.push(bytes);
      setTimeout(() => { if (waits.length) to.write(waits.shift()); from.resume(); }, last - now);
    });
    // After the last bytes, which are still on their way.
    from.on("close", () => setTimeout(() => { for (const bytes of waits.splice(0)) to.write(bytes); to.end(); }, Math.max(last - performance.now(), 0) + wait / 2 + 1));
    from.on("error", () => {});
  };
  const [up, down] = [{ free: 0 }, { free: 0 }];
  return createServer((near) => {
    if (line.cut) return void near.destroy();
    const far = connect(port, "127.0.0.1");
    for (const socket of [near, far]) { line.sockets.add(socket); socket.on("close", () => line.sockets.delete(socket)); }
    pass(up, near, far);
    pass(down, far, near);
  });
}

let making, child;
let ending;
const end = (why) => (ending ??= (async () => {
  console.log(`stops: ${why}`);
  child?.kill();
  // Also in the middle of the start: the server is there before its threads are.
  await (await making?.catch(() => {}))?.stop();
  tidy();
  process.exit(why === "told to" ? 0 : 1);
})());
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) process.on(signal, () => end("told to"));
process.on("SIGUSR1", () => {
  line.cut = !line.cut;
  if (line.cut) for (const socket of line.sockets) socket.destroy();
  console.log(line.cut ? "the line is cut" : "the line is back");
});

try {
  mkdirSync(join(temporary, "web"), { recursive: true });
  writeFileSync(join(folder, "pid"), `${process.pid}\n`);
  process.env.TMPDIR = temporary; // where data.mjs makes the server's home
  const { makeWorld } = await import("../../../native/looks/data.mjs");
  const { NOW, THREADS } = await import("../../../native/looks/turns.mjs");
  making = makeWorld({ server, web: join(temporary, "web") });
  const world = await making;
  const door = between(Number(new URL(world.origin).port));
  await new Promise((done) => door.listen(0, "127.0.0.1", done));
  const home = join(temporary, "app");
  const kept = join(home, ".local/share/talia-desktop");
  mkdirSync(kept, { recursive: true });
  writeFileSync(join(kept, "session.json"), JSON.stringify({ ...(await world.session()), origin: `http://127.0.0.1:${door.address().port}` }), { mode: 0o600 });
  const log = openSync(join(folder, "app.log"), "w");
  if (!ending) {
    child = spawn(app, ["--scene", "live", "--realtime", "--inspect-socket", join(folder, "socket"), "--size", values.size, "--scale", "1", "--theme", values.dark ? "dark" : "light", "--max-duration", "1800"], {
      cwd: fileURLToPath(new URL("../../..", import.meta.url)), // a debug build reads the names of the server's calls from the sources
      stdio: ["ignore", log, log],
      // Nothing of this shell's, so nothing of the user's: no HOME, no XDG folders, no screen.
      env: { HOME: home, PATH: "/usr/bin:/bin", LANG: "C.UTF-8", TZ: "UTC", TALIA_LOOKS_NOW: String(NOW), TALIA_LOOKS_THREAD: values.thread, TALIA_AGENT_SCOPES: "", ...(values.clock && { TALIA_LOOKS_GOES_ON: "1" }) },
    });
    child.on("error", (error) => end(`the app does not start: ${error.message}`));
    child.on("exit", (code, signal) => end(`the app ended (${signal ?? code}), see ${folder}/app.log`));
    while (!ending && !existsSync(join(folder, "socket"))) await delay(100);
    if (!ending) console.log(`ready. Threads: ${THREADS.map(({ id, title }) => `${id} (${title})`).join(", ")}`);
  }
} catch (error) {
  if (!ending) console.error(error); // a start that was stopped fails, and rightly
  await end("it did not start");
}
