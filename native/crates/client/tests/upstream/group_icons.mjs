// Writes what a group's icon needs, from the web app's own code and the icon package it uses:
// src/group_icon/lucide.tsv (every icon it draws by name, and the old names of some), picker.json
// (the sections of its picker) and tests/upstream/expected/group_icons.json (what its picker makes of
// a draft, what a search finds, and the colour and letters it starts with). Needs
// `. scripts/upstream-env.sh`, then `node group_icons.mjs`.
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source, withPackages } from "./web.mjs";

const here = import.meta.dirname;
const store = join(process.env.TALIA_UPSTREAM, "node_modules/.pnpm");
const installed = (prefix, name) =>
  join(store, readdirSync(store).find((one) => one.startsWith(prefix)), "node_modules", name);
const lucide = createRequire(join(installed("lucide@0.564", "lucide"), "package.json"))("lucide");
const react = createRequire(join(installed("lucide-react@0.564", "lucide-react"), "package.json"))("lucide-react");

const kebab = (name) => (name.match(/[A-Z][a-z]*|[0-9]+[a-z]*/g) ?? []).join("-").toLowerCase();
const pascal = (name) => name.split("-").map((p) => p.charAt(0).toUpperCase() + p.slice(1)).join("");

const canonical = new Map(Object.entries(react.icons).map(([name, icon]) => [icon, kebab(name)]));
const names = [];
const lines = [];
for (const [name, icon] of Object.entries(react.icons)) {
  const nodes = lucide.icons[name];
  if (!nodes) throw new Error(`no drawing of ${name}`);
  const body = nodes
    .map(([tag, attrs]) => `<${tag} ${Object.entries(attrs).map(([k, v]) => `${k}="${v}"`).join(" ")}/>`)
    .join("");
  names.push(kebab(name));
  lines.push(
    `${kebab(name)}\t<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">${body}</g>`,
  );
  if (pascal(kebab(name)) !== name) throw new Error(`${name} is not found again by ${kebab(name)}`);
}
// The older names a saved icon may have.
for (const [name, icon] of Object.entries(react)) {
  const is = canonical.get(icon);
  if (!is || name === pascal(is) || name.startsWith("Lucide") || name.endsWith("Icon")) continue;
  lines.push(`=${name}\t${is}`);
}
writeFileSync(join(here, "../../src/group_icon/lucide.tsv"), `${lines.join("\n")}\n`);

await withPackages(async (dir) => {
  const options = source("apps/web/src/projectIconOptions.ts");
  const table = (name) => {
    const from = options.indexOf(`export const ${name}`);
    const start = options.indexOf("= [", from) + 2;
    return options.slice(start, options.indexOf("\n];", start) + 2);
  };
  const msg = () => (parts) => parts.join("");
  const sections = new Function("msg", `return ${table("PROJECT_ICON_CATEGORIES")};`)(msg);
  const emojis = new Function("msg", `return ${table("PROJECT_EMOJI_CATEGORIES")};`)(msg);
  const colors = new Function(
    "msg",
    `return ${(() => {
      const file = source("apps/web/src/projectIconColors.ts");
      const start = file.indexOf("= [", file.indexOf("export const PROJECT_ICON_COLORS")) + 2;
      return file.slice(start, file.indexOf("\n];", start) + 2);
    })()};`,
  )(msg).map(({ value, label }) => [value, label]);
  const theme = source("packages/shared/src/mobileTheme.ts");
  for (const color of colors) color.push(new RegExp(`\\b${color[0]}: "(#[0-9a-f]{6})"`).exec(theme)[1]);
  writeFileSync(
    join(here, "../../src/group_icon/picker.json"),
    `${JSON.stringify({ colors, sections, emojis }, null, 1)}\n`,
  );

  const load = (path) => import(pathToFileURL(join(dir, "packages", path)).href);
  const { searchIconNames } = await load("client-runtime/src/iconSearch.ts");
  const { projectMonogram, countProjectMonogramGraphemes } = await load("shared/src/projectMonogram.ts");

  const searches = ["", "  ", "git", "Git Branch", "bug", "arrow up", "zzz", "2", "a", "circle"].map(
    (query) => ({ query, found: searchIconNames(names, query) ?? null }),
  );

  // `projectColor` and `firstEmoji`, cut out of the web app's files and run.
  const cut = (text, name) => {
    const start = text.indexOf(`function ${name}(`);
    return text.slice(start, text.indexOf("\n}\n", start) + 2);
  };
  const identity = source("apps/web/src/projectIdentity.ts");
  const strip = (text) =>
    text.replace(/\((\w+): string\): [\w| ]+ \{/, "($1) {");
  const projectColor = new Function(
    "PROJECT_ICON_COLORS",
    "normalizeProjectName",
    `${strip(cut(identity, "projectColor"))}\nreturn projectColor;`,
  )(colors.map(([value]) => ({ value })), (name) => name.normalize("NFKC").trim());
  const firstEmoji = new Function(`${strip(cut(options, "firstEmoji"))}\nreturn firstEmoji;`)();

  const starts = ["Lamps", "Harbour", "release notes", "  ", "x", "Ünder wäy", "2 fast", "東京", "api-v2"].map(
    (name) => ({ name, color: projectColor(name), letters: projectMonogram(name) }),
  );
  const emoji = ["💻", " 🚀 go", "👩‍💻", "👍🏽", "🇫🇮", "1️⃣", "⚡", "🖼️", "a", "1", "", "  ", "x🚀", "🏳️‍🌈", "©"].map(
    (typed) => ({ typed, first: firstEmoji(typed) }),
  );
  const contracts = source("packages/contracts/src/project.ts");
  const pattern = /isPattern\((\/\^\[\\p\{L\}.*?\/u)\)/.exec(contracts)[1];
  const valid = new RegExp(pattern.slice(1, -2), "u");
  const letters = ["a", "ab", "abc", " q ", "7", "-a", "a b", "", "ｆｇ", "é", "क्ष", "ß", "東京"].map((typed) => {
    const text = typed.normalize("NFKC").trim().toUpperCase();
    const ok = text.length <= 32 && valid.test(text) && countProjectMonogramGraphemes(text) <= 2;
    return { typed, saved: ok ? text : null };
  });
  writeFileSync(
    join(here, "expected/group_icons.json"),
    `${JSON.stringify({ searches, starts, emoji, letters })}\n`,
  );
});
