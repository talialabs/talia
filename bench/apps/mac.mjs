// The Mac's part of run.mjs: --app <name>=<app>[,<download>]
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, rmSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

import { environment, FOLDER, kill, onlyOnGitHub, sleep } from "./tools.mjs";

export function place({ given, out, here, tools, said }) {
  onlyOnGitHub("/Users/runner");
  // GitHub's Macs ask for reduced motion, which few people do: with it both apps leave out what moves, and what that costs.
  execFileSync("defaults", ["write", "com.apple.universalaccess", "reduceMotion", "-bool", "false"]);
  spawnSync("killall", ["cfprefsd"]);
  sleep(2000);
  const reduced = said("swift", ["-e", "import AppKit; print(NSWorkspace.shared.accessibilityDisplayShouldReduceMotion)"]);
  if (reduced !== "false") throw new Error(`the Mac still asks for reduced motion: ${reduced}`);
  const plist = (app, key) => said("defaults", ["read", join(app, "Contents/Info"), key]);
  const SUPPORT = { "T3 Code": "t3code-v2", talia: "talia desktop" };
  const apps = given.map(({ name, paths: [path, download] }) => {
    if (!existsSync(join(path, "Contents/Info.plist"))) throw new Error(`no app at ${path}`);
    const app = {
      name, path, bundle: plist(path, "CFBundleIdentifier"), version: plist(path, "CFBundleShortVersionString"),
      state: join(homedir(), FOLDER[name]), support: join(homedir(), "Library/Application Support", SUPPORT[name.startsWith("talia") ? "talia" : name]), kept: join(out, `.kept-${name.replaceAll(" ", "")}`),
      installed_mb: Math.round(Number(said("du", ["-sk", path]).split("\t")[0]) / 1000),
      ...(download && existsSync(download) && { download_mb: Math.round(statSync(download).size / 1e6) }),
    };
    for (const theirs of [app.state, app.support]) if (existsSync(theirs)) throw new Error(`${theirs} is there already, and not from here`);
    return app;
  });
  execFileSync("swiftc", ["-O", "-o", join(tools, "watch"), join(here, "watch.swift")], { stdio: ["ignore", "ignore", "inherit"] });
  execFileSync("swiftc", ["-o", join(tools, "ax"), join(here, "../../native/scripts/mac-dialogs.swift")], { stdio: ["ignore", "ignore", "inherit"] });
  const screen = said(join(tools, "watch"), ["screen"]);
  sleep(3000);

  const running = (app) =>
    said("ps", ["-axo", "pid=,command="]).split("\n").filter((line) => (line.includes(`${app.path}/`) || line.includes(`${app.state}/`)) && !line.includes("run.mjs")).map((line) => Number(line.trim().split(" ")[0]));
  const tell = (app, ...lines) =>
    said("osascript", ["-e", "with timeout of 20 seconds", "-e", `tell application "System Events" to tell (first process whose bundle identifier is "${app.bundle}")`, ...lines.flatMap((line) => ["-e", line]), "-e", "end tell", "-e", "end timeout"]);
  const empty = (app) => { for (const theirs of [app.state, app.support]) rmSync(theirs, { recursive: true, force: true }); };
  return {
    apps,
    counted: (app) => ({ programs: [`${app.path}/`, `${app.state}/`] }),
    launch: (app) => ({ launch: app.path, environment }),
    quit(app) {
      said("osascript", ["-e", "with timeout of 20 seconds", "-e", `tell application "${app.path}" to quit`, "-e", "end timeout"]);
      for (let i = 0; i < 30 && running(app).length; i++) sleep(500);
      kill(() => running(app));
    },
    first(app, userdata) {
      empty(app);
      mkdirSync(app.state, { recursive: true });
      said("cp", ["-cR", userdata, app.state]);
    },
    keep(app) {
      rmSync(app.kept, { recursive: true, force: true });
      mkdirSync(app.kept);
      said("cp", ["-cR", app.state, join(app.kept, "state")]);
      if (existsSync(app.support)) said("cp", ["-cR", app.support, join(app.kept, "support")]);
    },
    again(app) {
      empty(app);
      said("cp", ["-cR", join(app.kept, "state"), app.state]);
      if (existsSync(join(app.kept, "support"))) said("cp", ["-cR", join(app.kept, "support"), app.support]);
    },
    front: (app) => tell(app, "set frontmost to true"),
    size: (app) => tell(app, "set frontmost to true", "set position of window 1 to {20, 40}", "set size of window 1 to {1440, 900}"),
    /** macOS asks, in front of the window, whether an app may look for devices on the network. */
    allow() {
      for (const pid of said("pgrep", ["-x", "UserNotificationCenter"]).split("\n").filter(Boolean)) spawnSync(join(tools, "ax"), ["press", pid, "Allow"], { stdio: "ignore" });
    },
    snap: (file) => said("screencapture", ["-x", file]),
    purge: () => said("sudo", ["purge"]),
    machine: () => ({
      machine: said("sysctl", ["-n", "hw.model"]), chip: said("sysctl", ["-n", "machdep.cpu.brand_string"]), cores: Number(said("sysctl", ["-n", "hw.ncpu"])),
      memory_gb: Math.round(Number(said("sysctl", ["-n", "hw.memsize"])) / 2 ** 30), system: `macOS ${said("sw_vers", ["-productVersion"])}`, screen,
    }),
    end(app) { rmSync(app.kept, { recursive: true, force: true }); },
  };
}
