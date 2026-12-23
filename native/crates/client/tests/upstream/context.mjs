// Writes expected/context.json: the rows the web app's details card lists under "Context window",
// and how it writes a number of tokens, from its own code, for made-up usage. Needs
// `. scripts/upstream-env.sh`, then `node context.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });
const part = (path, from, to) => {
  const text = read(path);
  const start = text.indexOf(from);
  const end = text.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`${from} is not in ${path}`);
  return text.slice(start, end);
};

const usage = (usedTokens, more = {}) => ({ usedTokens, ...more });
const kinds = (...pairs) => ({ breakdown: pairs.map(([kind, tokens]) => ({ kind, tokens })) });
const USAGES = [
  usage(61_000),
  usage(0),
  usage(61_000, { inputTokens: 50_000, cachedInputTokens: 40_000, outputTokens: 11_000, reasoningOutputTokens: 4_000 }),
  usage(61_000, { inputTokens: 50_000, cachedInputTokens: 40_000 }),
  usage(30_000, { inputTokens: 50_000, cachedInputTokens: 40_000, outputTokens: 11_000 }),
  usage(9_000, { cachedInputTokens: 4_000, reasoningOutputTokens: 2_000 }),
  usage(9_000, { inputTokens: 2_000, cachedInputTokens: 3_000, outputTokens: 1_000, reasoningOutputTokens: 1_500 }),
  usage(90_000, kinds(["messages", 40_000], ["system_tools", 12_000], ["system_prompt", 3_000], ["memory_files", 0])),
  usage(90_000, {
    inputTokens: 80_000,
    ...kinds(["skills", 500], ["other", 500], ["custom_agents", 500], ["mcp_tools", 900], ["t3_tools", 900]),
  }),
  usage(90_000, { outputTokens: 1_000, ...kinds(["messages", 0]) }),
];
const NUMBERS = [
  0, 1, 999, 1_000, 1_049, 1_050, 1_500, 9_949, 9_950, 9_999, 10_000, 10_499, 10_500, 61_000, 199_999, 999_499,
  999_500, 999_999, 1_000_000, 1_049_999, 1_050_000, 2_000_000, 12_345_678,
];

const dir = mkdtempSync(join(tmpdir(), "context-"));
try {
  const put = (name, text) => writeFileSync(join(dir, name), text);
  put(
    "segments.ts",
    `const msg = (first) => {
  if (Array.isArray(first)) return first.join("");
  return typeof first === "string" ? first : (strings) => strings.join("");
};
const mSource = (message) => message;
` +
      part("apps/web/src/components/chat/compaction.logic.ts", "const CONTEXT_BREAKDOWN_LABELS", "\n  return segments;\n}\n") +
      "\n  return segments;\n}\n",
  );
  const lib = read("apps/web/src/lib/contextWindow.ts");
  put("tokens.ts", lib.slice(lib.indexOf("const formats = new Map")));

  const { contextWindowSegments } = await import(join(dir, "segments.ts"));
  const { formatContextWindowTokens } = await import(join(dir, "tokens.ts"));
  const expected = {
    segments: USAGES.map((given) => ({
      usage: given,
      rows: contextWindowSegments(given).map(({ label, tokens }) => [label, tokens]),
    })),
    tokens: NUMBERS.map((value) => [value, formatContextWindowTokens(value, "en-US")]),
  };
  mkdirSync(new URL("expected", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/context.json", import.meta.url), `${JSON.stringify(expected, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
