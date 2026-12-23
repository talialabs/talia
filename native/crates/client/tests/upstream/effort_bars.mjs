// Writes expected/effort_bars.json: how many bars the redesigned web app draws for a reasoning
// level and how many are filled (its own `resolveEffortGlyph`), or that it says the name, for
// made-up lists of levels. Needs `. scripts/upstream-env.sh`, then `node effort_bars.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
  });

const glyph = source("apps/web/src/components/chat/EffortGlyph.tsx");
const from = glyph.indexOf("// Older servers offer");
const to = glyph.indexOf("/** Bar heights");
if (from < 0 || to < 0) throw new Error("the glyph's rules moved");
const rules = glyph.slice(from, to).replace("export function", "function");
const code = `const DEFAULT_VARIANT_CHOICE_ID = "t3:default";\n${rules}`;
const resolve = new Function(`${stripTypeScriptTypes(code)}\nreturn resolveEffortGlyph;`)();

const lists = [
  { ids: ["low", "medium", "high"] },
  { ids: ["low", "medium", "high", "xhigh", "max"] },
  { ids: ["off", "low", "high"] },
  { ids: ["high", "low", "none"] },
  { ids: ["off", "high"] },
  { ids: ["low", "high", "ultrathink"], injected: ["ultrathink"] },
  { ids: ["default", "low", "high", "ultra", "ultracode"] },
  { ids: ["auto", "persistent", "t3:default", "low"] },
  { ids: ["a", "b", "c", "d", "e", "f", "g"] },
  { ids: ["a", "b", "c", "d", "e", "f", "g", "h"] },
  { ids: ["low"] },
];
const cases = lists.flatMap(({ ids, injected = [] }) =>
  [...ids, "gone"].map((current) => {
    const options = ids.map((id) => ({ id, label: id }));
    const found = resolve({ options, promptInjectedValues: injected }, current);
    // A level with a name of its own is said, not drawn.
    const bars = found && !found.special ? [found.count, found.filled] : null;
    return { ids, injected, current, bars };
  }),
);

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/effort_bars.json", import.meta.url), `${JSON.stringify(cases)}\n`);
