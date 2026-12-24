// Draws the logo of each agent and text generator from the web app's own artwork (MIT):
// `apps/web/src/components/Icons.tsx` for the bundled ones and `packages/provider-*/src/client.ts`
// for those a provider package brings (`ProviderInstanceIcon`). A logo of one colour is written in
// `currentColor`: the app paints it. Needs `. scripts/upstream-env.sh`, then `node make.mjs`.
import { createRequire } from "node:module";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const here = import.meta.dirname;

const svg = (viewBox, inner) =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${viewBox}">${inner}</svg>\n`;
const path = (d, fill, rule) =>
  `<path d="${d}" fill="${fill}"${rule ? ` fill-rule="${rule}"` : ""}/>`;

const bundled = readFileSync(join(upstream, "apps/web/src/components/Icons.tsx"), "utf8");
function component(name) {
  const start = bundled.indexOf(`export const ${name}: Icon`);
  if (start < 0) throw new Error(`no ${name}`);
  const body = bundled.slice(start, bundled.indexOf("</svg>", start));
  const viewBox = /viewBox="([^"]+)"/.exec(body)[1];
  const paths = [...body.matchAll(/<path\b([^>]*?)\sd="([^"]+)"/g)].map(([, before, d]) =>
    path(d, "currentColor", /fillRule="evenodd"/.test(before) ? "evenodd" : undefined));
  if (paths.length === 0) throw new Error(`no path in ${name}`);
  return svg(viewBox, paths.join(""));
}
for (const [file, name] of [
  ["claude", "ClaudeAI"],
  ["openai", "OpenAI"],
  ["anthropic", "AnthropicIcon"],
  ["openrouter", "OpenRouterIcon"],
  ["ollama", "OllamaIcon"],
]) {
  writeFileSync(join(here, `${file}.svg`), component(name));
}

// Antigravity's is a picture.
const url = /ANTIGRAVITY_ICON_DATA_URL\s*=\s*"data:image\/png;base64,([^"]+)"/.exec(bundled)[1];
const store = join(upstream, "node_modules/.pnpm");
const sharpAt = readdirSync(store).find((name) => name.startsWith("sharp@"));
const sharp = createRequire(join(store, sharpAt, "node_modules/sharp/package.json"))("sharp");
await sharp(Buffer.from(url, "base64")).resize(64, 64).ensureAlpha().png()
  .toFile(join(here, "antigravity.png"));

// A package's logo. One colour in both looks is `currentColor`; one with colours of its own keeps
// them, in a drawing for each look where the two differ.
for (const name of ["cursor", "fx", "kiro", "muse", "opencode", "pi"]) {
  const at = join(upstream, `packages/provider-${name}/src/client.ts`);
  const module = await import(pathToFileURL(at));
  const client = Object.values(module).find((value) => value?.icon !== undefined);
  const { icon } = client;
  const plain = icon.paths.every((p) => p.fill === undefined && p.gradient === undefined);
  const themed = icon.paths.some((p) => p.fill !== undefined && p.fill.light !== p.fill.dark);
  const drawn = (look) => {
    const gradients = icon.paths.map((p, index) => p.gradient === undefined ? "" :
      `<linearGradient id="g${index}" x1="${p.gradient.x1}" y1="${p.gradient.y1}" ` +
      `x2="${p.gradient.x2}" y2="${p.gradient.y2}" gradientUnits="userSpaceOnUse">` +
      p.gradient.stops.map((s) => `<stop offset="${s.offset}" stop-color="${s.color}"/>`).join("") +
      `</linearGradient>`).join("");
    const paths = icon.paths.map((p, index) => path(
      p.d,
      plain ? "currentColor" : p.gradient ? `url(#g${index})` : (p.fill ?? icon.fill)[look],
      p.fillRule,
    )).join("");
    return svg(icon.viewBox, (gradients ? `<defs>${gradients}</defs>` : "") + paths);
  };
  if (themed) {
    writeFileSync(join(here, `${name}-light.svg`), drawn("light"));
    writeFileSync(join(here, `${name}-dark.svg`), drawn("dark"));
  } else {
    writeFileSync(join(here, `${name}.svg`), drawn("light"));
  }
  console.log(name, icon.fill.light, icon.fill.dark, plain ? "one colour" : "its own colours");
}
