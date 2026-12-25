// Every part in every state, drawn by the gallery and compared with the approved pictures.
//
//   node pictures.mjs --gallery <parts-gallery program> [--only <name's start>] [--out <directory>]
//     [--update]
//
// Red (exit 1): a picture that looks otherwise than the approved one, one without an approved one,
// an approved one that is no longer drawn, or a part that still asks for frames at rest.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { decode, encode } from "./png.mjs";

const { values } = parseArgs({
  options: {
    gallery: { type: "string" },
    only: { type: "string" },
    out: { type: "string" },
    approved: { type: "string", default: fileURLToPath(new URL("../../crates/parts/pictures", import.meta.url)) },
    update: { type: "boolean", default: false },
  },
});
if (!values.gallery) throw new Error("--gallery is needed");
/** A channel may differ by this much, for rounding of the graphics. */
const SLACK = 2;

const work = mkdtempSync(join(tmpdir(), "parts-pictures-"));
const red = [];
try {
  // The gallery is given a home of its own: nothing of the person's is read or written.
  const home = join(work, "home");
  mkdirSync(home);
  const drawn = join(work, "drawn");
  execFileSync(resolve(values.gallery), ["states", drawn, ...(values.only ? [values.only] : [])], {
    stdio: "inherit",
    env: { ...process.env, HOME: home, XDG_RUNTIME_DIR: "" },
  });
  const files = new Map(
    readdirSync(drawn).flatMap((file) => {
      const found = /^(.+)-(\d+)x(\d+)\.rgba$/.exec(file);
      return found ? [[found[1], { file, width: Number(found[2]), height: Number(found[3]) }]] : [];
    }),
  );
  const states = JSON.parse(readFileSync(join(drawn, "states.json"), "utf8"));
  mkdirSync(values.approved, { recursive: true });
  if (values.out) mkdirSync(values.out, { recursive: true });
  const busy = new Set();
  for (const { picture, asked, turns } of states) {
    if (asked !== 0 && !turns) busy.add(`${picture}: ${asked} frames asked for at rest`);
    const { file, width, height } = files.get(picture);
    const rgba = readFileSync(join(drawn, file));
    const png = encode(width, height, rgba);
    if (values.out) writeFileSync(join(values.out, `${picture}.png`), png);
    const path = join(values.approved, `${picture}.png`);
    if (values.update) {
      if (!existsSync(path) || differs(decode(readFileSync(path)), width, height, rgba)) writeFileSync(path, png);
      continue;
    }
    if (!existsSync(path)) {
      red.push(`${picture}: no approved picture`);
      continue;
    }
    const how = differs(decode(readFileSync(path)), width, height, rgba);
    if (how) red.push(`${picture}: ${how}`);
  }
  if (!values.only) {
    const names = new Set(states.map((one) => `${one.picture}.png`));
    for (const file of readdirSync(values.approved).filter((one) => one.endsWith(".png") && !names.has(one))) {
      if (values.update) rmSync(join(values.approved, file));
      else red.push(`${file}: approved, but no longer drawn`);
    }
  }
  red.push(...busy);
  console.log(`${states.length} pictures, ${red.length} red`);
} finally {
  rmSync(work, { recursive: true, force: true });
}
for (const line of red) console.log(line);
process.exitCode = red.length === 0 ? 0 : 1;

function differs(approved, width, height, rgba) {
  if (approved.width !== width || approved.height !== height) {
    return `is ${width}x${height}, approved ${approved.width}x${approved.height}`;
  }
  let pixels = 0;
  let most = 0;
  for (let at = 0; at < rgba.length; at += 4) {
    let by = 0;
    for (let channel = 0; channel < 4; channel++) {
      by = Math.max(by, Math.abs(rgba[at + channel] - approved.rgba[at + channel]));
    }
    if (by > SLACK) pixels++;
    most = Math.max(most, by);
  }
  return pixels === 0 ? "" : `${pixels} pixels differ, by up to ${most}`;
}
