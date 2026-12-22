// Writes src/command_output/tables.rs: the Unicode classes upstream's terminal
// screen (`@t3tools/shared/terminalOutput`) asks of the pinned Node and of
// `get-east-asian-width`.
//
//   . scripts/upstream-env.sh
//   node crates/talia-thread-stream/upstream/make-unicode-tables.mjs
import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const shared = NodePath.join(process.env.TALIA_UPSTREAM, "packages/shared");
const resolve = createRequire(NodePath.join(shared, "package.json")).resolve;
const { eastAsianWidth } = await import(NodeURL.pathToFileURL(resolve("get-east-asian-width")).href);

const tables = [
  ["ZERO_WIDTH", /[\p{Mark}\p{Default_Ignorable_Code_Point}]/u, "Marks and default ignorables: no column of their own."],
  ["WIDE", null, "East Asian wide and fullwidth: two columns."],
  ["MODIFIER_BASE", /\p{Emoji_Modifier_Base}/u, "What a skin tone attaches to."],
  ["VARIATION_SELECTOR", /\p{Variation_Selector}/u, "Selectors between an emoji and its skin tone."],
];

let text = "//! Written by `upstream/make-unicode-tables.mjs`. Do not edit.\n";
for (const [name, pattern, about] of tables) {
  const ranges = [];
  for (let code = 0x80; code <= 0x10ffff; code += 1) {
    if (code >= 0xd800 && code <= 0xdfff) continue;
    const has = pattern === null
      ? eastAsianWidth(code) === 2
      : pattern.test(String.fromCodePoint(code));
    if (!has) continue;
    const last = ranges.at(-1);
    if (last && last[1] === code - 1) last[1] = code;
    else ranges.push([code, code]);
  }
  const hex = (code) => `0x${code.toString(16).padStart(4, "0")}`;
  text += `\n/// ${about}\npub(super) const ${name}: &[(u32, u32)] = &[\n`;
  text += ranges.map(([from, to]) => `    (${hex(from)}, ${hex(to)}),\n`).join("");
  text += "];\n";
}
NodeFS.writeFileSync(NodePath.join(here, "../src/command_output/tables.rs"), text);
