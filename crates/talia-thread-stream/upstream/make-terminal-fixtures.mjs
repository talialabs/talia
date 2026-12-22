// Writes tests/terminal/cases.json: chunks of command output and what
// upstream's own terminal screen (`@t3tools/shared/terminalOutput`) makes of
// them, chunk by chunk. tests/it/terminal.rs feeds talia the same chunks.
//
//   . scripts/upstream-env.sh
//   node crates/talia-thread-stream/upstream/make-terminal-fixtures.mjs
//
// `TERMINAL_CASES=200000 TERMINAL_SEED=7 TERMINAL_OUT=/some/file` writes a
// larger run elsewhere, which the test reads with `TERMINAL_CASES_FILE`.
//
// A chunk is a list of [text, times]. A long result is kept as its length and
// hash. Lone surrogates cannot reach talia, so chunks never split a pair.
import { createHash } from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const upstream = await import(
  NodeURL.pathToFileURL(
    NodePath.join(process.env.TALIA_UPSTREAM, "packages/shared/src/terminalOutput.ts"),
  ).href
);
const out = process.env.TERMINAL_OUT ?? NodePath.join(here, "../tests/terminal/cases.json");
const count = Number(process.env.TERMINAL_CASES ?? 400);

let seed = Number(process.env.TERMINAL_SEED ?? 1);
const random = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const below = (n) => Math.floor(random() * n);
const pick = (list) => list[below(list.length)];

const E = "\u001b";
const words = ["a", "b", "xy", "hello world", " ", "  ", "0123456789", "%", "m", "[", ";", "\\"];
const wide = [
  "中", "한글", "Ａ", "é", "e\u0301", "\u0301", "\u200d", "\ufe0f", "😀", "👍", "👍🏽", "🏽",
  "🇫🇷", "🇫", "👨\u200d👩\u200d👧", "☝\ufe0f🏽", "☝🏽", "a\u{e0100}", "\u00a0", "─", "█", "\u3000",
];
const controls = [
  "\n", "\n", "\n", "\r", "\r", "\r\n", "\t", "\t", "\b", "\u000b", "\u000c", "\u0007", "\u0000",
  "\u007f", "\u0001", "\u0085", "\u0084", "\u008d", "\u0080", "\u009c",
];
const colours = [
  "31", "32", "0", "", "1;2;3;4;7;9", "22;23;24;27;29", "39;49", "90;107", "38;5;120", "48;2;1;2;3",
  "48:2::255:0:0", "38:5:3", "38:2:9:8:7", "4:3", "4:0", "58;5;1", "58:2::1:2:3", "38;5;999",
  "38;2;300;1;1", "38;2:1:2:3", "38", "38;9;1", "38;5", "38;2;1", "99999999999999999999", ";;;",
  "38;2;99999999999;1;1", "1:0", "38:2", "38:9:1:2",
];
const finals = ["A", "B", "C", "D", "E", "F", "G", "I", "Z", "d", "e", "a", "`", "b", "X", "K", "J", "S", "T", "L", "M", "@", "s", "u"];
const numbers = ["", "", "0", "1", "2", "3", "7", "64", "200", "99999999", "1;5", "3;9", "1;2;3;4;5", "?25", ">4;2", "1:2", "2 ", "!"];
const escapes = [
  `${E}7`, `${E}8`, `${E}M`, `${E}E`, `${E}D`, `${E}c`, `${E}=`, `${E}>`, `${E}(B`, `${E}#8`,
  `${E}( \u0000B`, `${E}${E}[31m`, `${E}\n[31m`, `${E}\r\t7`, `${E}😀`, `${E}(😀`, `${E}[3😀x`,
  `${E}[3é`, `${E}[3\u0018x`, `${E}[3${E}[32m`, `${E}[3\n1m`, `${E}[\u000038\u0000;5;1m`, `${E}( \n`,
  `${E}]0;title\u0007`, `${E}]8;;http://x${E}\\`, `${E}Pq#0${E}\\`, `${E}_apc\u0018`, `${E}^pm\n`,
  `${E}Xsos\u001a`, `${E}]a${E}[1m`, `${E}P1\u0007 2\u009c`, "\u009d0;t\u009c", "\u009b31m",
  "\u009b2A", "\u0090x\u009c", "\u0098y\n", "\u009ez\u0007", "\u009f_${E}\\",
];
const partial = [
  E, `${E}[`, `${E}[3`, `${E}[38;5;`, `${E}]`, `${E}]0;x`, `${E}(`, "\u009b", "\u009d",
  `${E}]${"z".repeat(80)}`, `${E}[${"1;".repeat(40)}`, `${E}]${"q".repeat(70)}${E}`,
  `${E}P${"r".repeat(90)}`, "m", "5;1m", "\\", "\u0007",
];

const token = () => {
  const kind = below(100);
  if (kind < 24) return pick(words);
  if (kind < 36) return pick(wide);
  if (kind < 54) return pick(controls);
  if (kind < 64) return `${E}[${pick(colours)}m`;
  if (kind < 82) return `${E}[${pick(numbers)}${pick(finals)}`;
  if (kind < 85) return `${E}[${pick(numbers)};${pick(numbers)}${pick(["H", "f"])}`;
  if (kind < 92) return pick(escapes);
  if (kind < 96) return pick(partial);
  if (kind < 97) return "\n".repeat(pick([10, 63, 64, 70, 140]));
  if (kind < 99) return pick(["y", "中", "ab ", "👍🏽", "e\u0301"]).repeat(pick([20, 90, 300]));
  return pick(["\t".repeat(30), "a\tbb\t\tccc\t", "\r\tx\ty\tz", "50%\r75%\r100%"]);
};

/** Cuts `text` into pieces without splitting a code point. */
const pieces = (text) => {
  const characters = Array.from(text);
  const chunks = [];
  let at = 0;
  while (at < characters.length) {
    const size = random() < 0.2 ? 1 + below(3) : 1 + below(120);
    chunks.push([[characters.slice(at, at + size).join(""), 1]]);
    at += size;
  }
  return chunks;
};

const kept = (text) =>
  text.length <= 500
    ? text
    : { units: text.length, sha256: createHash("sha256").update(text).digest("hex") };

const run = (name, max, chunks) => {
  let state = upstream.EMPTY_TERMINAL_OUTPUT_SCREEN;
  const steps = chunks.map((chunk) => {
    const text = chunk.map(([part, times]) => part.repeat(times)).join("");
    state = upstream.appendTerminalOutputScreen(state, text, max);
    const formatted = upstream.formatTerminalOutput(state, max);
    return {
      chunk,
      text: kept(formatted.text),
      truncated: formatted.truncated,
      dropped: state.truncated,
      resume: kept(upstream.terminalOutputResumeText(state)),
    };
  });
  return { name, max, steps };
};

const cases = [];
for (let index = 0; index < count; index += 1) {
  const max = pick([8, 17, 40, 100, 300, 65536, 65536, 65536]);
  const length = 1 + below(index % 5 === 0 ? 200 : 40);
  let text = "";
  for (let i = 0; i < length; i += 1) text += token();
  const chunks = pieces(text);
  // Many single-character chunks say nothing new.
  cases.push(run(`random ${index}`, max, chunks.slice(0, 40)));
}

const TAIL = upstream.TERMINAL_OUTPUT_TAIL_CHARS;
const colourful = [[`${E}[31ma${E}[32mb`, 1200]];
cases.push(run("more runs than a line keeps", TAIL, [
  colourful,
  [["\r", 1], ["zz", 1], [`${E}[10C`, 1], ["q", 1]],
  [["\r", 1], [`${E}[1mw\t`, 30]],
  colourful,
]));
cases.push(run("more runs than the budget", 3000, [colourful, [["\ry", 1]], colourful]));
cases.push(run("many lines", TAIL, [
  [["line of output\n", 3000]],
  [["another\r\n", 9000]],
  [["x", 1]],
]));
cases.push(run("one long line", TAIL, [[["x", 70000]], [["\r", 1], ["new", 1]], [["é", 40000]]]));
cases.push(run("long wide line", TAIL, [[["中👍🏽", 20000]], [[`${E}[31m`, 1], ["z", 10]]]));
cases.push(run("scrollback past twice the budget", 100, [[["0123456789\n", 120]], [["ab\n", 5]]]));
cases.push(run("cursor above long lines", 100, [
  [["a".repeat(40), 1], ["\n", 1], ["b".repeat(80), 1], ["\n", 1], ["c".repeat(80), 1]],
  [[`${E}[9A`, 1], [`${E}7`, 1], ["d".repeat(50), 1]],
  [[`${E}[2B`, 1], [`${E}[s`, 1], [`${E}[2A`, 1], ["e", 90]],
]));
cases.push(run("plain tabbed lines", TAIL, [[["a\tbb\tccc\t\n\t\tend\n", 200]]]));
cases.push(run("far columns", TAIL, [[[`${E}[999999999Cx`, 1]], [[`\r${E}[Zy`, 1]]]));
cases.push(run("repeat a cell many times", 300, [[["中", 1], [`${E}[999999b`, 1]], [["e\u0301", 1], [`${E}[500b`, 1]]]));

NodeFS.mkdirSync(NodePath.dirname(out), { recursive: true });
NodeFS.writeFileSync(out, `${cases.map((one) => JSON.stringify(one)).join("\n")}\n`);
console.log(`${cases.length} cases, ${NodeFS.statSync(out).size} bytes`);
