// What mac.mjs, linux.mjs and run.mjs share.
import { spawnSync } from "node:child_process";
import { appendFileSync, existsSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

export const sleep = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
/** What the command prints. What it complains of goes to errors.log. */
export const saying = (out) => (command, words, options) => {
  const { stdout, stderr } = spawnSync(command, words, { encoding: "utf8", maxBuffer: 1 << 28, ...options });
  // Reading text on a virtual Mac complains of a missing scaler each time.
  if (stderr?.trim() && !stderr.includes("ScalerParavirtDriver")) appendFileSync(join(out, "errors.log"), `${command} ${String(words[0]).slice(0, 80)}: ${stderr.trim()}\n`);
  return (stdout ?? "").trim();
};
/** CI=true is easily set by hand, so also the runner's own account has to be there. */
export function onlyOnGitHub(home) {
  const { GITHUB_ACTIONS, HOME, RUNNER_TEMP } = process.env;
  if (GITHUB_ACTIONS !== "true" || HOME !== home || homedir() !== HOME || !RUNNER_TEMP || !existsSync(RUNNER_TEMP))
    throw new Error("Only on a machine of GitHub's: it presses keys for the whole system and replaces the apps' data.");
}
export function kill(running) {
  for (const signal of ["SIGTERM", "SIGKILL"]) {
    for (const pid of running()) try { process.kill(pid, signal); } catch {}
    if (running().length) sleep(3000);
  }
}
/** Where the apps keep what is theirs, and the environment that both get. */
export const TALIAS = ["talia main", "talia bound"];
export const FOLDER = { "T3 Code": ".t3", ...Object.fromEntries(TALIAS.map((name) => [name, ".talia"])) };
export const environment = { T3CODE_DISABLE_AUTO_UPDATE: "1", TALIA_DISABLE_AUTO_UPDATE: "1", T3CODE_TELEMETRY_ENABLED: "false", TALIA_AGENT_SCOPES: "" };
