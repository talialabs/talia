// The app with a server of its own and invented threads, without a window, until somebody stops it:
//   node run.mjs <folder that `get` filled> [--dark] [--size 1360x860] [--thread fog] [--slow <ms there and back>:<kB a second>]
// Everything it writes is in that folder: a home for the app, one for the server, the socket for ask.mjs, `pid`.
// `kill $(cat <folder>/pid)` ends the app and the server and deletes both homes; after 30 minutes it does so by itself.
// `kill -USR1 $(cat <folder>/pid)` cuts the line between the two, and the next one gives it back.
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, openSync, rmSync, writeFileSync } from "node:fs";
import { connect, createServer } from "node:net";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: { dark: { type: "boolean" }, size: { type: "string", default: "1360x860" }, thread: { type: "string", default: "fog" }, slow: { type: "string", default: "0:0" } },
});
const folder = resolve(positionals[0] ?? "");
const [app, server] = ["talia-native", "talia"].map((name) => join(folder, name));
if (positionals.length !== 1 || !existsSync(app) || !existsSync(server)) throw new Error("run.mjs <folder that `get` filled>");
const [wait, rate] = values.slow.split(":").map(Number);
if (!(wait >= 0 && rate >= 0)) throw new Error("--slow <ms there and back>:<kB a second, 0 for no limit>");
if (existsSync(join(folder, "pid"))) throw new Error(`${folder}/pid is there: one runs already, or was killed hard. Look, stop it, delete the file`);

const root = fileURLToPath(new URL("../../..", import.meta.url));
const temporary = join(folder, "temporary");
mkdirSync(join(temporary, "web"), { recursive: true });
writeFileSync(join(folder, "pid"), `${process.pid}\n`);
process.env.TMPDIR = temporary; // where data.mjs makes the server's home
const { makeWorld } = await import("../../../native/looks/data.mjs");
const { NOW, THREADS } = await import("../../../native/looks/turns.mjs");

/** The line between the app and the server: what comes in goes out later, and no faster than `rate`. */
const line = { cut: false, sockets: new Set() };
function between(port) {
  const pass = (from, to) => {
    let free = 0;
    from.on("data", (bytes) => {
      const now = performance.now();
      free = Math.max(free, now) + (rate ? bytes.length / rate : 0);
      // No more than a quarter of a second is on its way: the sender has to feel that the line is slow.
      if (free - now > 250) from.pause();
      setTimeout(() => { to.write(bytes); from.resume(); }, free - now + wait / 2);
    });
    from.on("close", () => setTimeout(() => to.destroy(), wait / 2));
    from.on("error", () => {});
  };
  return createServer((near) => {
    if (line.cut) return void near.destroy();
    const far = connect(port, "127.0.0.1");
    for (const socket of [near, far]) { line.sockets.add(socket); socket.on("close", () => line.sockets.delete(socket)); }
    pass(near, far);
    pass(far, near);
  });
}

let world, child;
let ending;
const end = (why) => (ending ??= (async () => {
  console.log(`stops: ${why}`);
  child?.kill();
  await world?.stop();
  for (const name of ["temporary", "socket", "pid"]) rmSync(join(folder, name), { recursive: true, force: true });
  process.exit(why === "told to" ? 0 : 1);
})());
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) process.on(signal, () => end("told to"));
process.on("SIGUSR1", () => {
  line.cut = !line.cut;
  if (line.cut) for (const socket of line.sockets) socket.destroy();
  console.log(line.cut ? "the line is cut" : "the line is back");
});

try {
  world = await makeWorld({ server, web: join(temporary, "web") });
  const door = between(Number(new URL(world.origin).port));
  await new Promise((done) => door.listen(0, "127.0.0.1", done));
  const home = join(temporary, "app");
  const kept = join(home, ".local/share/talia-desktop");
  mkdirSync(kept, { recursive: true });
  writeFileSync(join(kept, "session.json"), JSON.stringify({ ...(await world.session()), origin: `http://127.0.0.1:${door.address().port}` }), { mode: 0o600 });
  const log = openSync(join(folder, "app.log"), "w");
  child = spawn(app, ["--scene", "live", "--realtime", "--inspect-socket", join(folder, "socket"), "--size", values.size, "--scale", "1", "--theme", values.dark ? "dark" : "light", "--max-duration", "1800"], {
    cwd: root, // a debug build reads the names of the server's calls from the sources
    stdio: ["ignore", log, log],
    // Nothing of this shell's, so nothing of the user's: no HOME, no XDG folders, no screen.
    env: { HOME: home, PATH: "/usr/bin:/bin", LANG: "C.UTF-8", TZ: "UTC", TALIA_LOOKS_NOW: String(NOW), TALIA_LOOKS_THREAD: values.thread, TALIA_AGENT_SCOPES: "" },
  });
  child.on("exit", (code, signal) => end(`the app ended (${signal ?? code}), see ${folder}/app.log`));
  while (!existsSync(join(folder, "socket"))) await delay(100);
  console.log(`ready. Threads: ${THREADS.map(({ id, title }) => `${id} (${title})`).join(", ")}`);
} catch (error) {
  console.error(error);
  await end("it did not start");
}
