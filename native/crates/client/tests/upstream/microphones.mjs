// Writes expected/microphones.json: what the web app's own order of microphones does with made-up
// rows and devices. Needs `. scripts/upstream-env.sh`, then `node microphones.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:apps/web/src/speech/microphoneOrder.ts`],
  { encoding: "utf8" },
);
const folder = mkdtempSync(join(tmpdir(), "talia-microphones-"));
writeFileSync(join(folder, "order.ts"), source);
const web = await import(join(folder, "order.ts"));

let state = 5;
const pick = (count) => {
  state = (Math.imul(state, 1_664_525) + 1_013_904_223) >>> 0;
  return (state >>> 8) % count;
};
const IDS = ["desk", "headset", "webcam", "default", "communications", ""];
const NAMES = ["Desk", "Headset", "Webcam", ""];
const many = (most, make) => Array.from({ length: pick(most + 1) }, make);
const row = () =>
  pick(4) === 0
    ? { kind: "default" }
    : { kind: "device", deviceId: IDS[pick(IDS.length)], label: NAMES[pick(NAMES.length)] };

const cases = Array.from({ length: 200 }, () => {
  const saved = many(4, row);
  const legacy = pick(2) === 0 ? IDS[pick(IDS.length)] : "";
  const devices = many(4, () => ({ deviceId: IDS[pick(IDS.length)], label: NAMES[pick(NAMES.length)] }));
  const order = web.microphoneOrder({ voiceMicrophones: saved, voiceMicrophone: legacy });
  const remembered = web.rememberMicrophones(order, devices);
  const key = pick(8) === 0 ? "device:gone" : web.microphoneEntryKey(order[pick(order.length)]);
  const steps = pick(9) - 4;
  return {
    saved,
    legacy,
    devices,
    order,
    remembered,
    preferred: web.preferredMicrophoneId(remembered, devices),
    key,
    steps,
    moved: web.moveMicrophone(order, key, steps),
    forgotten: web.forgetMicrophone(order, key),
  };
});

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/microphones.json", import.meta.url),
  `[\n${cases.map((one) => JSON.stringify(one)).join(",\n")}\n]\n`,
);
rmSync(folder, { recursive: true });
