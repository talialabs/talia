// Writes expected/code_colours.json: the palettes the web app colours code with where the theme
// has no colours of code of its own (`t3-light`, which readableSyntaxTheme.ts makes of
// pierre-light, and pierre-dark), by the names of the highlighter's tokens.
// Needs `. scripts/upstream-env.sh`, then `node code_colours.mjs`.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const web = join(process.env.TALIA_UPSTREAM, "apps/web");
const at = (path) => pathToFileURL(join(web, path)).href;
const { getResolvedOrResolveTheme } = await import(at("node_modules/@pierre/diffs/dist/index.js"));
await import(at("src/lib/readableSyntaxTheme.ts"));

const palette = async (name) => {
  const { zed } = await getResolvedOrResolveTheme(name, "highlights");
  return { foreground: zed.style["editor.foreground"], syntax: zed.style.syntax };
};
const out = { light: await palette("t3-light"), dark: await palette("pierre-dark") };

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/code_colours.json", import.meta.url), `${JSON.stringify(out, null, 2)}\n`);
