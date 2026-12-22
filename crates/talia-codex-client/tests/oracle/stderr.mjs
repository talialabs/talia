// What upstream's `stderrExcerpt` and `appendStderrTail` make of what a dying
// process wrote. Run by regenerate.sh with upstream's Node.
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const { appendStderrTail, stderrExcerpt } = await import(
  pathToFileURL(`${upstream}/packages/effect-codex-app-server/src/_internal/stdio.ts`)
);
const long = "x".repeat(600);
const inputs = [
  "",
  "\n  \n",
  "one line",
  "node:internal\n\nTypeError: cannot read\n    at foo (bar.js:1:2)\n    at baz\n",
  "Error [ERR_MODULE_NOT_FOUND]: Cannot find module\n    at x\nNode.js v24",
  "\u001b[31mERROR: \u001b[0mconfig is  bad\u001b[2K\nbye",
  "thread 'main' panicked at src/main.rs:1:1:\nboom\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n",
  "note: only a note",
  "first\nsecond\nwrapper failed: exit status 3",
  "error: real cause\nmore\nexited with code 1.",
  "error: real cause\nmore\nexited with code 1. \r\n",
  `error: ${long}`,
  `${long}\n${long}\nexit code 4`,
  `error: ${"😀".repeat(300)}`,
  `a${"😀".repeat(300)}\nb\nexit code 4`,
  "\u001b]0;title\u0007fatal: not a git repository",
];
const tails = [
  ["abc", "def"],
  ["a".repeat(8190), "bcd"],
  ["a" + "😀".repeat(4096), ""],
  ["😀".repeat(4096), "b"],
];
process.stdout.write(
  `${JSON.stringify(
    {
      excerpts: inputs.map((input) => ({ input, excerpt: stderrExcerpt(input) ?? null })),
      tails: tails.map(([current, chunk]) => ({
        current,
        chunk,
        tail: appendStderrTail(current, chunk),
      })),
    },
    null,
    1,
  )}\n`,
);
