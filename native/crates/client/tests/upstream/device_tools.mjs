// Writes expected/device-tools.json: the lists of the redesigned web app's device tools and which
// typed coordinates it sends, from its own code. Needs `. scripts/upstream-env.sh`, then
// `node device_tools.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const PANEL = "apps/web/src/components/device/DeviceToolsPanel.tsx";
const source = execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${PANEL}`], {
  encoding: "utf8",
});

const between = (from, to) => {
  const start = source.indexOf(from);
  const end = source.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`no ${from} in ${PANEL}`);
  return source.slice(start, end);
};

// The lists as they stand, without their types and with messages as their words.
const lists = between("const TEXT_SIZES", "export function DeviceToolsPanel")
  .replace(/: ReadonlyArray<\{[^}]*\}>/g, "")
  .replace(/ as const/g, "");
const msg = (words) => (typeof words === "string" ? words : (parts) => parts[0]);
const names = ["TEXT_SIZES", "COLOR_FILTERS", "IOS_PERMISSIONS", "ANDROID_PERMISSIONS", "ORIENTATIONS"];
const all = [...names, "LOCATION_PRESETS"];
const read = new Function("msg", `${lists}\nreturn { ${all.join(", ")} };`)(msg);

const valid = new Function(
  "latitude",
  "longitude",
  `const parsed = { latitude: Number(latitude), longitude: Number(longitude) };
   ${between("const valid =", ";")};
   return valid ? [parsed.latitude, parsed.longitude] : null;`,
);
const typed = [
  "", " ", "0", "-0", "12", " 12 ", "\t12\n", "90", "-90", "90.0001", "91", "180", "-180", "180.5",
  "59.3293", "+5", ".5", "5.", ".", "1e1", "1E+1", "1e-2", "1e", "e1", "--1", "+-1", "1 2", "12a",
  "1,5", "0x10", "0X1f", "0b11", "0o17", "-0x10", "0x", "0b2", "Infinity", "-Infinity", "inf",
  "NaN", "nan", "1_0", "\u00a012\u2003", "\ufeff7", "\u00857",
];
const coordinates = [];
for (const one of typed) {
  coordinates.push([one, "1", valid(one, "1")]);
  coordinates.push(["1", one, valid("1", one)]);
}

mkdirSync(new URL("./expected", import.meta.url), { recursive: true });
writeFileSync(
  new URL("./expected/device-tools.json", import.meta.url),
  `${JSON.stringify({ ...read, coordinates }, null, 1)}\n`,
);
