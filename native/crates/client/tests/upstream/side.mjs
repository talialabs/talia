// Writes expected/side.json: what the redesigned web app's own code takes for `/side` and `/btw`
// typed as a whole message, and what it sends of it.
// Needs `. scripts/upstream-env.sh`, then `node side.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });
const read = (path) => git("show", `${WEB}:${path}`).toString("utf8");

const TEXTS = [
  "", "/", "/side", "/SIDE", "/Side why", "/side why is it", "/side  two   spaces  ", "  /side lead",
  "\n\n/side after lines", "/sidebar", "/side-by", "/side:", "side why", "say /side", "//side",
  "/btw", "/btw why", "/BtW x", "/btw /btw twice", "/btw /BTW /btw three", "/btw /btwx no", "/btw\n/btw line",
  "/side /side again", "/side /btw mixed", "/btw /side mixed", "/btwx", "/side\tTab", "/side\u00a0nbsp",
  "/side\ufeffmark", "/side\u0085next", "/side\n", "/side\nsecond line", "/side first\nsecond",
  "/side    indented\nmore", "/side \n\n    code\nrest  \n", "/side \n \n  /compact\nx", "/side \n  /usr/bin\nx",
  "/side \n  //\nx", "/side /model", "/side é ü", "/sidé", "/ side", "/side\r\nwindows\r\n", "\ufeff/side bom",
  "/side \u2028\u2028x\ny", "/btw   /btw   spaced", "/side \n\t\n\tkept\ttab\nz", "/s\u0131de",
];

const source = read("packages/shared/src/composerTrigger.ts");
const model = read("packages/shared/src/model.ts");
const piece = (from, start) => from.match(new RegExp(`^${start}[\\s\\S]*?\\n}\\n`, "m"))[0];

const dir = mkdtempSync(join(tmpdir(), "talia-side-"));
try {
  const file = join(dir, "side.ts");
  writeFileSync(
    file,
    [
      model.match(/^export const SLASH_COMMAND_PATTERN = .*;$/m)[0],
      piece(model, "export function trimMessageText"),
      piece(source, "export function parseSideChatCommand"),
    ].join("\n"),
  );
  const { parseSideChatCommand } = await import(file);
  const out = TEXTS.map((text) => ({ text, prompt: parseSideChatCommand(text)?.prompt ?? null }));
  writeFileSync(new URL("expected/side.json", import.meta.url), `${JSON.stringify(out, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
