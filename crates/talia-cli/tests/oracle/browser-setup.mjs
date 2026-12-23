// What upstream's `t3 browser setup` says and runs on made-up machines, for the
// tests of `talia browser setup`. Nothing on this machine is read or run: files
// and programs are upstream's own services, made up. Run from the repository:
//
//   . scripts/upstream-env.sh
//   node crates/talia-cli/tests/oracle/browser-setup.mjs
import fs from "node:fs";
import { fileURLToPath } from "node:url";

import { bare, load } from "../../../talia-claude/tests/oracle/upstream.mjs";

// A bare import of this script is asked through upstream.mjs, which resolves it
// as upstream's server would.
const [Effect, FileSystem, PlatformError, Sink, Stream, Layer, TestConsole, Cli, Process, Http] =
  await Promise.all(
    [
      "effect/Effect",
      "effect/FileSystem",
      "effect/PlatformError",
      "effect/Sink",
      "effect/Stream",
      "effect/Layer",
      "effect/testing/TestConsole",
      "effect/cli",
      "effect/process",
      "effect/http/FetchHttpClient",
    ].map(bare),
  );
const NodeServices = await bare("@effect/platform-node/NodeServices");
const NodeCrypto = await bare("@effect/platform-node/NodeCrypto");
const HostProcess = await bare("@t3tools/shared/HostProcess");
const NetService = await bare("@t3tools/shared/Net");
const { browserCommand } = await load("apps/server/src/cli/browser.ts");
const PreviewBrowserHost = await load("apps/server/src/preview/PreviewBrowserHost.ts");

const USERNS = "/proc/sys/kernel/apparmor_restrict_unprivileged_userns";
const PROFILE = PreviewBrowserHost.APPARMOR_PROFILE_PATH;
const LOADER = "error while loading shared libraries: libasound.so.2: cannot open shared object file\n";

/** talia's names for what upstream says. */
const ours = (text) =>
  text
    .replaceAll("t3-chrome-headless-shell", "talia-chrome-headless-shell")
    .replaceAll("lets T3 Code's", "lets talia's")
    .replaceAll("T3's", "talia's")
    .replaceAll("T3 server", "talia server")
    .replaceAll("Run T3 as", "Run talia as")
    .replaceAll("=0 t3 serve", "=0 talia serve")
    .replaceAll("`t3 browser setup`", "`talia browser setup`");

// A machine: uid 1000, restriction off, a font, apt, the browser installed and
// whole, and `--base-dir /data`. A scenario says what differs.
const usual = {
  platform: "linux",
  root: false,
  sudoUser: null,
  sandbox: null,
  userns: "0",
  profile: false,
  browser: true,
  ldd: null,
  font: true,
  fontsAfter: true,
  apt: true,
  offered: ["libasound2"],
  named: true,
  executable: "/opt/t3/t3",
  fails: null,
};
const noSound = { ldd: "\tlinux-vdso.so.1 (0x1)\n\tlibasound.so.2 => not found\n" };
const asRoot = { root: true, sudoUser: "me" };

const scenarios = {
  "not linux": { platform: "darwin" },
  "ready": {},
  "ready, no browser yet": { browser: false },
  "blocked": { userns: "1" },
  "blocked, the executable's name needs quotes": { userns: "1", executable: "/opt/it's here/t3" },
  "blocked, installed where root looks": { userns: "1", executable: "/usr/local/bin/t3" },
  "profile on disk": { userns: "1", profile: true },
  "profile on disk, no browser": { userns: "1", profile: true, browser: false },
  "a library and the fonts": { ...noSound, font: false },
  "the loader names it, ldd does not": { ldd: "" },
  "root writes and loads": { ...asRoot, userns: "1" },
  "root reloads": { ...asRoot, userns: "1", profile: true },
  "root installs": { ...asRoot, ...noSound, font: false },
  "root, everything": { ...asRoot, ...noSound, userns: "1", font: false, offered: [] },
  "root without apt": { ...asRoot, ...noSound, userns: "1", font: false, apt: false },
  "root without apt, fonts only": { ...asRoot, font: false, apt: false },
  "fonts are not found after": { ...asRoot, font: false, fontsAfter: false },
  "the lists do not refresh": { ...asRoot, font: false, fails: "apt-get update" },
  "the install fails": { ...asRoot, ...noSound, fails: "apt-get install" },
  "the profile does not load": { ...asRoot, userns: "1", fails: "apparmor_parser -r" },
  "root itself": { root: true },
  "root itself, sandbox off": { root: true, sandbox: "0" },
  "root itself, a library": { root: true, ...noSound },
  "sudo, no folder named": { ...asRoot, userns: "1", named: false },
  "sudo from root": { root: true, sudoUser: "root" },
};

const run = async (scenario) => {
  const base = scenario.named ? "/data" : "/home/me/.t3";
  const root = `${base}/tools/chrome-headless-shell`;
  const executable = `${root}/linux64/154/chrome-headless-shell`;
  const files = new Map([[USERNS, `${scenario.userns}\n`]]);
  if (scenario.profile) files.set(PROFILE, "an administrator's\n");
  if (scenario.apt) files.set("/usr/bin/apt-get", "");
  const directories = new Map();
  if (scenario.browser) {
    files.set(executable, "");
    directories.set(root, ["linux64"]);
    directories.set(`${root}/linux64`, ["154"]);
  }
  const missing = () => PlatformError.systemError({ _tag: "NotFound", module: "FileSystem", method: "x" });
  const lookup = (map, path, then) =>
    map.has(path) ? Effect.succeed(then(map.get(path))) : Effect.fail(missing());
  const fileSystem = FileSystem.makeNoop({
    exists: (path) => Effect.succeed(files.has(path)),
    readFileString: (path) => lookup(files, path, (content) => content),
    readDirectoryEntries: (path) =>
      lookup(directories, path, (names) => names.map((name) => ({ name, type: "Directory" }))),
    writeFileString: (path, content) => Effect.sync(() => void files.set(path, content)),
  });
  const commands = [];
  let font = scenario.font;
  const spawner = Process.ChildProcessSpawner.make((command) =>
    Effect.sync(() => {
      const { command: name, args, options } = command;
      const line = [name, ...args].join(" ");
      commands.push(line.replace(executable, "<browser>"));
      const failed = scenario.fails !== null && line.startsWith(scenario.fails);
      let output = "";
      if (name === "getent") output = "me:x:1000:1000::/home/me:/bin/sh\n";
      if (name === "fc-match" && font) output = "/usr/share/fonts/sans.ttf";
      if (name === executable) output = scenario.ldd === null ? "Chrome 154\n" : LOADER;
      if (name === "ldd") output = scenario.ldd ?? "";
      if (name === "apt-cache") {
        const field = (options.env?.LC_ALL ?? "fr") === "C" ? "Candidate:" : "Candidat :";
        output = args
          .slice(1)
          .map((pkg) => `${pkg}:\n  ${field} ${scenario.offered.includes(pkg) ? "1.0" : "(none)"}\n`)
          .join("");
      }
      if (line.includes("fonts-liberation") && !failed) font = scenario.fontsAfter;
      const code = Process.ChildProcessSpawner.ExitCode(failed ? 100 : 0);
      const bytes = Stream.make(new TextEncoder().encode(output));
      return Process.ChildProcessSpawner.makeHandle({
        pid: Process.ChildProcessSpawner.ProcessId(1),
        exitCode: Effect.succeed(code),
        exitStatus: Effect.succeed({ _tag: "Exited", code }),
        isRunning: Effect.succeed(false),
        kill: () => Effect.void,
        unref: Effect.succeed(Effect.void),
        stdin: Sink.drain,
        stdout: bytes,
        stderr: Stream.empty,
        all: bytes,
        getInputFd: () => Sink.drain,
        getOutputFd: () => Stream.empty,
      });
    }),
  );
  const environment = { PATH: "/usr/bin:/bin" };
  if (scenario.sudoUser !== null) environment.SUDO_USER = scenario.sudoUser;
  if (scenario.sandbox !== null) environment.T3CODE_SERVER_BROWSER_SANDBOX = scenario.sandbox;

  const program = Effect.gen(function* () {
    const failure = yield* Cli.Command.runWith(browserCommand, { version: "0.0.0" })([
      "setup",
      ...(scenario.named ? ["--base-dir", base] : []),
    ]).pipe(
      Effect.map(() => null),
      Effect.catch((error) => Effect.succeed(error.message)),
    );
    const said = (yield* TestConsole.logLines).map(String);
    return { said, failure };
  }).pipe(
    Effect.provideService(HostProcess.Platform, scenario.platform),
    Effect.provideService(HostProcess.UserId, scenario.root ? 0 : 1000),
    Effect.provideService(HostProcess.Environment, environment),
    Effect.provideService(HostProcess.HomeDirectory, "/home/me"),
    Effect.provideService(HostProcess.ExecutablePath, scenario.executable),
    Effect.provideService(HostProcess.Arguments, [scenario.executable]),
    Effect.provideService(HostProcess.IsExecutable, true),
    Effect.provideService(Process.ChildProcessSpawner.ChildProcessSpawner, spawner),
    Effect.provideService(FileSystem.FileSystem, fileSystem),
    Effect.provide(
      Layer.mergeAll(
        NodeServices.layer,
        NodeCrypto.layer,
        NetService.layer,
        Http.layer,
        Layer.fresh(TestConsole.layer),
      ),
    ),
  );
  const { said, failure } = await Effect.runPromise(program);
  const written = files.get(PROFILE);
  return {
    said: said.map(ours),
    failure: failure === null ? null : ours(failure),
    commands: commands.map(ours),
    profile: written === undefined ? null : ours(written),
  };
};

const cases = [];
for (const [name, differs] of Object.entries(scenarios)) {
  const scenario = { ...usual, ...differs };
  cases.push({ name, scenario, upstream: await run(scenario) });
}
const target = fileURLToPath(new URL("../fixtures/browser-setup.json", import.meta.url));
fs.writeFileSync(target, `${JSON.stringify(cases, null, 1)}\n`);
console.log(`${cases.length} cases in ${target}`);
