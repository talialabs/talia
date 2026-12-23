// Writes expected/device_keys.json: which HID usage the web app's `hidUsageForCode` gives a key by
// its place on the keyboard, and which Android keycode its name has, from the web app's own code.
// Needs `. scripts/upstream-env.sh`, then `node device_keys.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:packages/client-runtime/src/device/stream.ts`],
  { encoding: "utf8", maxBuffer: 1 << 26 },
);
const pick = (pattern) => {
  const found = source.match(pattern);
  if (!found) throw new Error(`upstream has no ${pattern}`);
  return found[0];
};

// Every `KeyboardEvent.code` of a keyboard, whether the web app knows it or not.
const codes = [
  ..."ABCDEFGHIJKLMNOPQRSTUVWXYZ".split("").map((letter) => `Key${letter}`),
  ..."0123456789".split("").flatMap((digit) => [`Digit${digit}`, `Numpad${digit}`]),
  ..."Enter Escape Backspace Tab Space Minus Equal BracketLeft BracketRight Backslash".split(" "),
  ..."Semicolon Quote Backquote Comma Period Slash Delete Insert Home End PageUp".split(" "),
  ..."PageDown ArrowRight ArrowLeft ArrowDown ArrowUp CapsLock F1 F5 F12 IntlBackslash".split(" "),
  ..."NumpadDivide NumpadMultiply NumpadSubtract NumpadAdd NumpadEnter NumpadDecimal".split(" "),
  ..."NumpadEqual ControlLeft ShiftLeft AltLeft MetaLeft ControlRight ShiftRight".split(" "),
  ..."AltRight MetaRight".split(" "),
];

const program = [
  pick(/^const HID_USAGE_BY_CODE[\s\S]*?\n};\n/m),
  pick(/^function hidUsageForCode[\s\S]*?\n}\n/m),
  pick(/^const ANDROID_KEYCODE_BY_KEY[\s\S]*?\n};\n/m),
  `
const codes = ${JSON.stringify(codes)};
const hid = codes.map((code) => [code, hidUsageForCode(code)]);
process.stdout.write(JSON.stringify({ hid, android: ANDROID_KEYCODE_BY_KEY }) + "\\n");
`,
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "talia-device-keys-"));
try {
  writeFileSync(join(folder, "run.ts"), program);
  const out = execFileSync("node", [join(folder, "run.ts")], { encoding: "utf8" });
  writeFileSync(new URL("expected/device_keys.json", import.meta.url), out);
} finally {
  rmSync(folder, { recursive: true });
}
