// Writes expected/updater.json: upstream's own steps between the states of an update and the words
// of each state, along made-up ways through them. Needs `. scripts/upstream-env.sh`, then
// `node updater.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const machinePath = "apps/desktop/src/updates/updateMachine.ts";
const logicPath = "apps/web/src/components/desktopUpdate.logic.ts";
const show = (path) => execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { encoding: "utf8" });

const folder = mkdtempSync(join(tmpdir(), "talia-updater-"));
// The web app's words without its translations: a message is its English text.
writeFileSync(join(folder, "stand-ins.ts"), `
const value = (part) => (part !== null && typeof part === "object" ? Object.values(part)[0] : part);
export const msg = (strings, ...parts) =>
  typeof strings === "string" ? strings : strings.reduce((all, next, at) => all + value(parts[at - 1]) + next);
export const mSource = (text) => text;
export const desktopTrackMismatchText = () => "";
export const channelSwitchLabel = (channel) => channel;
export const desktopUpdateChannelOf = () => "latest";
`);
writeFileSync(join(folder, "machine.ts"), show(machinePath));
writeFileSync(join(folder, "logic.ts"), show(logicPath)
  .replace(/^import .*MessageResolver.*$/gm, "type MessageResolver = any;")
  .replaceAll(/from "(?!@t3tools\/contracts")[^"]+"/g, 'from "./stand-ins.ts"')
  .replaceAll("import.meta.env.T3CODE_DESKTOP_UPDATE_REPOSITORY", "undefined"));
const machine = await import(pathToFileURL(join(folder, "machine.ts")));
const logic = await import(pathToFileURL(join(folder, "logic.ts")));
rmSync(folder, { recursive: true });

let seed = 7;
const random = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
const one = (values) => values[Math.floor(random() * values.length)];
const versions = ["0.2.0", "0.3.0"];
const at = "2026-12-23T00:00:00.000Z";
const steps = {
  check_started: (state) => [machine.reduceDesktopUpdateStateOnCheckStart(state, at)],
  check_failed: (state) => [machine.reduceDesktopUpdateStateOnCheckFailure(state, "No answer.", at), "No answer."],
  found: (state) => { const it = one(versions); return [machine.reduceDesktopUpdateStateOnUpdateAvailable(state, it, at), it]; },
  found_none: (state) => [machine.reduceDesktopUpdateStateOnNoUpdate(state, at)],
  download_started: (state) => [machine.reduceDesktopUpdateStateOnDownloadStart(state)],
  received: (state) => { const it = one([3.5, 41, 99.9]); return [machine.reduceDesktopUpdateStateOnDownloadProgress(state, it), it]; },
  download_failed: (state) => [machine.reduceDesktopUpdateStateOnDownloadFailure(state, "It broke."), "It broke."],
  download_done: (state) => { const it = one(versions); return [machine.reduceDesktopUpdateStateOnDownloadComplete(state, it), it]; },
  download_lost: (state) => [machine.reduceDesktopUpdateStateOnDownloadLost(state)],
  install_failed: (state) => [machine.reduceDesktopUpdateStateOnInstallFailure(state, "No room."), "No room."],
};
const seen = (state) => ({
  status: state.status, available: state.availableVersion, downloaded: state.downloadedVersion,
  percent: state.downloadPercent, message: state.message, failed: state.errorContext, retry: state.canRetry,
  action: logic.resolveDesktopUpdateButtonAction(state), check: logic.canCheckForUpdate(state),
  words: logic.getDesktopUpdateButtonTooltip(state),
  question: logic.getDesktopUpdateInstallConfirmationMessage(state).replaceAll("T3 Code", "talia"),
});
const ways = Array.from({ length: 30 }, (_, way) => {
  let state = { ...machine.createInitialDesktopUpdateState("0.1.0", {}, "latest"), enabled: true, status: "idle" };
  const notApplied = way % 4 === 0 ? "0.2.0" : null;
  if (notApplied) state.notAppliedVersion = notApplied;
  return {
    notApplied,
    steps: Array.from({ length: 12 }, () => {
      const step = one(Object.keys(steps));
      const [next, given = null] = steps[step](state);
      state = next;
      return { step, given, ...seen(state) };
    }),
  };
});
const expected = join(import.meta.dirname, "expected");
mkdirSync(expected, { recursive: true });
writeFileSync(join(expected, "updater.json"), `{"ways":[\n${ways.map((way) => JSON.stringify(way)).join(",\n")}\n]}\n`);
