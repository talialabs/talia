// The throwaway state one server runs on: its own HOME, state directory,
// project repository and PATH. Nothing of the machine's own state is visible
// through the environment: no real agent CLIs, no runtime directory, no
// network.
import { execFileSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { PARITY } from "../table.mjs";

// The dates of the project's commit, so that both sides have the same hash.
const DATE = "2026-01-01T00:00:00Z";

/** What `settings.json` says before the server's first start. */
const SETTINGS = {
  // Titles and branch names come from the fake `claude` too.
  textGenerationModelSelection: { instanceId: "claudeAgent", model: "claude-haiku-4-5" },
  enableProviderUpdateChecks: false,
};

export function createRoot() {
  return realpathSync(mkdtempSync(join(tmpdir(), "parity-")));
}

export function removeRoot(root) {
  // What a server installs for itself it also makes read-only.
  execFileSync("chmod", ["-R", "u+w", root]);
  rmSync(root, { recursive: true, force: true, maxRetries: 3 });
}

/** Puts the scripted stand-in of an agent on the PATH of a sandbox. */
export function addAgent({ bin }, name) {
  const path = join(bin, name);
  const script = join(PARITY, `fake-${name}`, `${name}.mjs`);
  writeFileSync(path, `#!/bin/sh\nexec '${process.execPath}' '${script}' "$@"\n`);
  chmodSync(path, 0o755);
}

export const addCodex = (sandbox) => addAgent(sandbox, "codex");

/**
 * No test takes the machine's own sleep lock: this `systemd-inhibit` notes what it was asked in
 * `inhibit.log` of the sandbox and runs the command.
 */
function addInhibitor({ bin, dir }) {
  const path = join(bin, "systemd-inhibit");
  const script = `echo "$*" >> '${join(dir, "inhibit.log")}'\nwhile [ "\${1#--}" != "$1" ]; do shift; done\nexec "$@"`;
  writeFileSync(path, `#!/bin/sh\n${script}\n`);
  chmodSync(path, 0o755);
}

/**
 * A fresh sandbox at `<root>/<side>`; sides of one root have paths of equal
 * length. A scenario may add to the first `settings`, and have a scripted
 * `codex` or another `agent` beside the `claude`.
 */
export function createSandbox(root, side, { settings = {}, agent, codex = false } = {}) {
  const dir = join(root, side);
  const paths = {
    dir,
    home: join(dir, "home"),
    base: join(dir, "base"),
    project: join(dir, "project"),
    bin: join(dir, "bin"),
    tmp: join(dir, "tmp"),
    claudeLog: join(dir, "claude.log"),
    codexLog: join(dir, "codex.log"),
    serverLog: join(dir, "server.log"),
  };
  for (const path of [paths.home, paths.base, paths.project, paths.bin, paths.tmp, join(paths.base, "userdata")]) {
    mkdirSync(path, { recursive: true });
  }
  writeFileSync(join(paths.base, "userdata", "settings.json"), JSON.stringify({ ...SETTINGS, ...settings }));

  symlinkSync(process.execPath, join(paths.bin, "node"));
  // Both servers look for tailscale; the machine's own is never asked.
  writeFileSync(join(paths.bin, "tailscale"), "#!/bin/sh\nexit 1\n", { mode: 0o755 });
  addAgent(paths, "claude");
  addInhibitor(paths);
  if (codex) addCodex(paths);
  if (agent) addAgent(paths, agent);

  const gitconfig = join(paths.home, ".gitconfig");
  writeFileSync(
    gitconfig,
    "[user]\n\tname = Parity\n\temail = parity@localhost\n[init]\n\tdefaultBranch = main\n[commit]\n\tgpgsign = false\n",
  );

  const env = {
    HOME: paths.home,
    PATH: `${paths.bin}:/usr/bin:/bin`,
    SHELL: "/bin/bash",
    USER: "parity",
    LOGNAME: "parity",
    LANG: "C.UTF-8",
    TERM: "xterm-256color",
    TMPDIR: paths.tmp,
    TZ: "UTC",
    GIT_CONFIG_GLOBAL: gitconfig,
    GIT_CONFIG_NOSYSTEM: "1",
    GIT_AUTHOR_DATE: DATE,
    GIT_COMMITTER_DATE: DATE,
    T3CODE_TELEMETRY_ENABLED: "false",
    // A proxy that refuses: nothing a server fetches may change between runs.
    HTTP_PROXY: "http://127.0.0.1:9",
    HTTPS_PROXY: "http://127.0.0.1:9",
    http_proxy: "http://127.0.0.1:9",
    https_proxy: "http://127.0.0.1:9",
    NO_PROXY: "127.0.0.1,localhost",
    no_proxy: "127.0.0.1,localhost",
    NODE_USE_ENV_PROXY: "1",
    // talia does not read the proxy: its one fetch a page asks for on its own
    // is sent to a port nothing answers on.
    TALIA_ACP_REGISTRY_URL: "http://127.0.0.1:9/registry.json",
    PARITY_CLAUDE_LOG: paths.claudeLog,
    PARITY_CODEX_LOG: paths.codexLog,
    // How stragglers of this sandbox are found when it is stopped.
    PARITY_SANDBOX: dir,
  };

  writeFileSync(join(paths.project, "README.md"), "# parity\n\nA project for the parity scenarios.\n");
  writeFileSync(
    join(paths.project, "logo.svg"),
    '<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8"/></svg>\n',
  );
  const git = (...args) => execFileSync("git", args, { cwd: paths.project, env, encoding: "utf8" });
  git("init", "--quiet");
  git("add", "-A");
  git("commit", "--quiet", "-m", "Initial commit");
  const head = git("rev-parse", "HEAD").trim();

  return { ...paths, env, head };
}
