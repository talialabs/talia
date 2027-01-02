// Linux's part of run.mjs: --app <name>=<app's program>[,<download>[,<server's program>,<its download>]]
// With a server given, that one runs as if on another machine: in a network of its own, which is reached with a delay,
// and with its own home folder. The app has no projects of its own then, and is paired with that server once.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, openSync, readFileSync, rmSync, statSync } from "node:fs";
import { cpus, totalmem } from "node:os";
import { dirname, join } from "node:path";

import { environment, FOLDER, kill, onlyOnGitHub, sleep, TALIAS } from "./tools.mjs";

/** The way to the other machine: there and back takes twice the delay. */
const WAY = { delay: "10ms", rate: "100mbit" };
const words = ({ delay, rate }) => ["root", "netem", "delay", delay, "rate", rate, "limit", "20000"];
const [NEAR, THERE, PORT] = ["10.77.0.1", "10.77.0.2", "4773"];
/** Where the system counts the bytes that came from there. */
const RECEIVED = "/sys/class/net/near/statistics/rx_bytes";
const slug = (name) => name.toLowerCase().replaceAll(" ", "-");
const kind = (name) => (name.startsWith("talia") ? "talia" : name);
const SCHEME = { "T3 Code": "t3code", talia: "talia" };
/** How the server that the app has with it is told apart from the app. */
const OWN_SERVER = { "T3 Code": () => "apps/server/dist/bin.mjs", talia: (path) => `${dirname(path)}/talia ` };

export function place({ given, out, here, tools, said, project }) {
  onlyOnGitHub("/home/runner");
  const megabytes = (file) => Math.round(statSync(file).size / 1e6);
  const folderSize = (folder) => Math.round(Number(said("du", ["-sk", folder]).split("\t")[0]) / 1000);
  const homes = join(project, "homes");
  const apps = given.map(({ name, version, paths: [path, download, server, serverDownload] }) => {
    for (const file of [path, download, ...(server ? [server, serverDownload] : [])]) if (!existsSync(file)) throw new Error(`nothing at ${file}`);
    const home = join(homes, slug(name));
    return {
      name, path, version, server, home, kept: `${home}-kept`, app: join(home, "app"), there: join(home, "there"),
      download_mb: megabytes(download), installed_mb: folderSize(dirname(path)),
      ...(server && { server_download_mb: megabytes(serverDownload), server_installed_mb: folderSize(dirname(server)) }),
    };
  });
  const remote = apps.every(({ server }) => server);

  // A desktop as small as it can be: a screen that is none, a window manager, and a place for passwords.
  const ground = (command, words) => spawn(command, words, { detached: true, stdio: "ignore" }).unref();
  process.env.DISPLAY = ":77";
  process.env.XDG_CURRENT_DESKTOP = "XFCE";
  ground("Xvfb", [":77", "-screen", "0", "1920x1080x24", "-dpi", "96", "-nolisten", "tcp"]);
  sleep(2000);
  process.env.DBUS_SESSION_BUS_ADDRESS = said("dbus-daemon", ["--session", "--fork", "--print-address"]);
  spawnSync("gnome-keyring-daemon", ["--unlock", "--components=secrets"], { input: "bench", stdio: ["pipe", "ignore", "ignore"], timeout: 10_000 });
  ground("openbox", []);
  sleep(1000);
  // Neither a dark nor a light window may look like the empty screen.
  said("xsetroot", ["-solid", "#808080"]);
  execFileSync("g++", ["-O3", "-std=c++20", "-o", join(tools, "watch"), join(here, "watch.cpp"), "-lX11", "-lXext", "-lXdamage", "-lXtst", "-lpthread"], { stdio: ["ignore", "ignore", "inherit"] });
  // Chromium's own processes let nobody read how much memory they have. And the wheel has to turn in time on a busy machine.
  said("sudo", ["setcap", "cap_sys_ptrace,cap_dac_read_search,cap_sys_nice+ep", join(tools, "watch")]);

  if (remote) {
    const root = (...words) => said("sudo", words);
    root("ip", "netns", "add", "there");
    root("ip", "link", "add", "near", "type", "veth", "peer", "name", "far", "netns", "there");
    root("ip", "addr", "add", `${NEAR}/24`, "dev", "near");
    root("ip", "link", "set", "near", "up");
    for (const words of [["addr", "add", `${THERE}/24`, "dev", "far"], ["link", "set", "far", "up"], ["link", "set", "lo", "up"], ["route", "add", "default", "via", NEAR]]) root("ip", "-n", "there", ...words);
    root("tc", "qdisc", "add", "dev", "near", ...words(WAY));
    root("ip", "netns", "exec", "there", "tc", "qdisc", "add", "dev", "far", ...words(WAY));
    console.log(said("ping", ["-c", "5", "-i", "0.2", THERE]).split("\n").at(-1));
  }

  // GitHub's machine names folders of its own for these, outside the home that each round puts back.
  const owned = (home) => ({ ...environment, HOME: home, XDG_CONFIG_HOME: join(home, ".config"), XDG_CACHE_HOME: join(home, ".cache"), XDG_DATA_HOME: join(home, ".local/share"), XDG_STATE_HOME: join(home, ".local/state") });
  const own = (app) => ({ ...owned(app.app), XDG_RUNTIME_DIR: join(app.home, "run") });
  const running = (parts) => said("sh", ["-c", "for p in /proc/[0-9]*; do e=$(readlink $p/exe 2>/dev/null) && echo \"${p#/proc/} $e\"; done; true"]).split("\n")
    .filter((line) => parts.some((part) => line.includes(part))).map((line) => Number(line.split(" ")[0]));
  const ofApp = (app) => running([`${dirname(app.path)}/`, `${app.app}/`]);
  const ofServer = (app) => (app.server ? running([`${dirname(app.server)}/`, `${app.there}/`]) : []);
  const onServer = (app, words) => ["ip", "netns", "exec", "there", "sudo", "-u", "runner", "env", `PATH=${process.env.PATH}`, ...Object.entries({ ...owned(app.there), XDG_RUNTIME_DIR: "" }).map(([key, value]) => `${key}=${value}`), app.server, ...words];
  const answers = () => spawnSync("curl", ["-fsS", "-m", "2", "-o", "/dev/null", `http://${THERE}:${PORT}/.well-known/t3/environment`], { stdio: "ignore" }).status === 0;
  /** Starts the server and says how many ms it took until it answered over the slow way. */
  function serve(app) {
    if (answers()) throw new Error("another server is still there");
    const log = openSync(join(out, `server-${slug(app.name)}.log`), "a", 0o600);
    const start = performance.now();
    spawn("sudo", onServer(app, ["serve", "--host", THERE, "--port", PORT]), { cwd: app.there, detached: true, stdio: ["ignore", log, log] }).unref();
    while (!answers()) { if (performance.now() - start > 60_000) throw new Error(`${app.name}'s server does not answer`); sleep(5); }
    return performance.now() - start;
  }
  const window = (app, size) => {
    for (const line of said("wmctrl", ["-l"]).split("\n").filter(Boolean)) {
      const id = line.split(" ")[0];
      if (size) said("wmctrl", ["-i", "-r", id, "-e", "0,20,40,1440,900"]);
      said("wmctrl", ["-i", "-a", id]);
    }
  };
  const launch = (app, ...words) => ({ launch: [app.path, ...words], environment: own(app), log: join(out, `app-${slug(app.name)}.log`) });
  const quitApp = (app) => {
    for (const line of said("wmctrl", ["-l"]).split("\n").filter(Boolean)) said("wmctrl", ["-i", "-c", line.split(" ")[0]]);
    for (let i = 0; i < 16 && ofApp(app).length; i++) sleep(500);
    kill(() => ofApp(app));
  };
  const copy = (from, to) => { rmSync(to, { recursive: true, force: true }); execFileSync("cp", ["-a", "--reflink=auto", from, to]); };
  const purge = () => said("sudo", ["sh", "-c", "sync; echo 3 > /proc/sys/vm/drop_caches"]);
  return {
    apps, remote,
    /** Where the first line of the terminal stands in both windows: bash prints nothing before its prompt. */
    prompt: { look: [0.2, 0.63, 0.5, 0.1], expect: ["bench-home/project"] },
    /** What stands before the words that `find` marks: tesseract does not read them on their mark. */
    unmarked: "The thread of 30000",
    counted: (app) => (remote
      ? { programs: [`${dirname(app.path)}/`, `${app.app}/`, `${dirname(app.server)}/`, `${app.there}/`], server: [`${dirname(app.server)}/`] }
      : { programs: [`${dirname(app.path)}/`, `${app.app}/`], server: [OWN_SERVER[kind(app.name)](app.path)] }),
    launch,
    quit: quitApp,
    first(app, userdata) {
      rmSync(app.home, { recursive: true, force: true });
      for (const folder of [app.app, app.there, join(app.home, "run")]) mkdirSync(folder, { recursive: true, mode: 0o700 });
      const state = join(remote ? app.there : app.app, FOLDER[app.name]);
      mkdirSync(state);
      cpSync(userdata, join(state, "userdata"), { recursive: true });
      if (remote) serve(app);
    },
    /** What the server of the other machine prints for a new device, as the link that opens the app. */
    pairing(app) {
      const printed = said("sudo", onServer(app, ["pair"]));
      const link = /https?:\/\/\S*token=[A-Za-z0-9_-]+/.exec(printed)?.[0];
      if (!link) throw new Error(`${app.name} printed no link for pairing: ${printed.slice(0, 400)}`);
      return `${SCHEME[kind(app.name)]}://pair?${new URLSearchParams([["pairingUrl", link]])}`;
    },
    /** Where the person presses to add that server, in the window of 1440 x 900, and then to be done with the first pages. */
    pairs: { "T3 Code": [[0.632, 0.542], [0.5, 0.636], [0.73, 0.771]], ...Object.fromEntries(TALIAS.map((name) => [name, [[0.5, 0.593]]])) },
    stop(app) { quitApp(app); kill(() => ofServer(app)); },
    keep: (app) => copy(app.home, app.kept),
    again: (app) => { copy(app.kept, app.home); if (remote) purge(); return remote ? { ready_ms: Math.round(serve(app)) } : undefined; },
    front: (app) => window(app, false),
    size: (app) => window(app, true),
    allow() {},
    snap: (file) => said("import", ["-window", "root", file]),
    purge,
    /** Another way to the other machine for a while; without one the usual. */
    way(one = WAY) {
      if (!remote) return;
      said("sudo", ["tc", "qdisc", "change", "dev", "near", ...words(one)]);
      said("sudo", ["ip", "netns", "exec", "there", "tc", "qdisc", "change", "dev", "far", ...words(one)]);
    },
    /** How many bytes came from the other machine until now. */
    received: () => (remote ? Number(readFileSync(RECEIVED, "utf8")) : undefined),
    /** The same as a file, for the times between. */
    ...(remote && { counter: RECEIVED }),
    machine: () => ({
      machine: "a virtual machine of GitHub's", chip: cpus()[0].model.trim(), cores: cpus().length, memory_gb: Math.round(totalmem() / 2 ** 30),
      system: /PRETTY_NAME="(.*)"/.exec(readFileSync("/etc/os-release", "utf8"))[1], screen: "1920x1080",
      ...(remote && { way: `${Number.parseInt(WAY.delay) * 2} ms there and back, ${Number.parseInt(WAY.rate)} Mbit/s` }),
    }),
    end(app) { rmSync(app.kept, { recursive: true, force: true }); },
  };
}
