// Writes expected/subagent-words.json: the title and the one line the redesigned web app gives a
// subagent's row (`formatSubagentDisplayTitle` and `subagentCardDetail` of
// `client-runtime/src/state/subagentDisplay.ts`, its own code), for made-up texts.
// Needs `. scripts/upstream-env.sh`, then `node subagent-words.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = execFileSync(
  "git",
  [
    "-C",
    process.env.TALIA_UPSTREAM,
    "show",
    `${WEB}:packages/client-runtime/src/state/subagentDisplay.ts`,
  ],
  { encoding: "utf8" },
);
// The two functions and what they call stand on their own; the rest of the module imports the app.
const piece = (from, to) => {
  const start = source.indexOf(from);
  const end = to === undefined ? source.length : source.indexOf(to);
  if (start < 0 || end < start) throw new Error(`no ${from}`);
  return source.slice(start, end);
};
const code = [
  piece("export function formatSubagentDisplayTitle", "export function resolveSubagentMetadata"),
  piece("const CHILD_TASK_ENDED", "/** The one-line preview"),
].join("\n");
const { formatSubagentDisplayTitle, subagentCardDetail } = await import(
  `data:text/javascript,${encodeURIComponent(stripTypeScriptTypes(code))}`
);

const INPUTS = [
  "Look at the lamp",
  "Subagent: Trim the wick",
  "subagent:fill the oil",
  "/root/check_the_lamp",
  "/root/keeper/night__watch/",
  "/home/keeper/lamp",
  "Child task ended with status completed.",
  "child task ended with statuses",
  "# Report\n\n- the lamp is **lit**\n- the wick is *short*\n  * the oil is ***low***",
  "See [the log](./log.md) and ![the picture](a(1).png).",
  "Run `cargo test -p lamp_oil` now, then `a*b*c`.",
  "A **glob** like src/**/*.rs and 2*3*4 stays; snake_case_name too.",
  "__init__ is called, _quietly_ and *loudly*.",
  "  ### Heading\n#not a heading\n    ## too far in",
  "an odd ` backtick and **unclosed",
  "(*in brackets*) \"_quoted_\"",
  "trailing *space * and * space*",
  "1. one - two\n-three",
  "path\\*kept* and /*slash*/",
  "**a** **b**, ** c **",
  "[empty]() [](none) [a](b) [c](d(e(f)))",
  "*über* _élan_ *1*",
  "x **a*b** y",
  "   \n  ",
];
const cases = INPUTS.map((input) => ({
  input,
  title: formatSubagentDisplayTitle(input),
  detail: subagentCardDetail(input),
}));
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/subagent-words.json", import.meta.url),
  `${JSON.stringify(cases, null, 1)}\n`,
);
