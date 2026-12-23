// Writes what a project's icon is drawn from, out of the web app's own code and its packages:
// the Lucide drawings (../../../app/src/project_setup_view/lucide.rs), the picker's categories, emojis
// and colours (../../src/project_setup/offered.rs) and what upstream's own functions answer for the
// automatic icon of a name and for the picker's search (expected/project_icons.json).
// Needs `. scripts/upstream-env.sh`, then `node project_icons.mjs` and `cargo fmt`.
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const here = (path) => new URL(path, import.meta.url);
const files = [
  "apps/web/src/projectIconOptions.ts",
  "apps/web/src/projectIconColors.ts",
  "apps/web/src/projectIdentity.ts",
  "apps/web/src/lib/lucideIconByName.ts",
  "packages/shared/src/projectMonogram.ts",
  "packages/client-runtime/src/iconSearch.ts",
];
const changed = execFileSync("git", ["-C", upstream, "diff", "--name-only", "HEAD", WEB, "--", ...files])
  .toString()
  .trim();
if (changed) throw new Error(`differs from the web commit: ${changed}`);
const source = (path) => readFileSync(join(upstream, path), "utf8");

// The drawings, as lucide-react draws them.
const web = createRequire(join(upstream, "apps/web/package.json"));
const Lucide = web("lucide-react");
const { createElement } = web("react");
const { renderToStaticMarkup } = web("react-dom/server");
const toKebab = (name) => (name.match(/[A-Z][a-z]*|[0-9]+[a-z]*/g) ?? []).join("-").toLowerCase();
const icons = new Set(Object.values(Lucide.icons));
const names = Object.keys(Lucide.icons).map(toKebab);
const canonical = new Map(Object.entries(Lucide.icons).map(([key, icon]) => [icon, toKebab(key)]));
const drawings = Object.entries(Lucide.icons).map(([key, icon]) => {
  const markup = renderToStaticMarkup(createElement(icon));
  const inner = markup.slice(markup.indexOf(">") + 1, markup.lastIndexOf("</svg>"));
  if (inner.includes('"#')) throw new Error(`cannot quote ${key}`);
  return [toKebab(key), inner];
});
// Names that were saved by older versions of the icons still find their drawing.
const aliases = [];
for (const [key, value] of Object.entries(Lucide)) {
  if (!icons.has(value) || Lucide.icons[key] !== undefined) continue;
  if (key.endsWith("Icon") && Lucide[key.slice(0, -4)] !== undefined) continue;
  if (key.startsWith("Lucide") && Lucide[key.slice(6)] !== undefined) continue;
  const alias = toKebab(key);
  if (!names.includes(alias)) aliases.push([alias, canonical.get(value)]);
}
aliases.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));

mkdirSync(here("../../../app/src/project_setup_view/"), { recursive: true });
writeFileSync(
  here("../../../app/src/project_setup_view/lucide.rs"),
  `//! Written by \`client/tests/upstream/project_icons.mjs\`; see \`NOTICE.md\`. Do not edit.

use rune::Icon;

macro_rules! lucide {
    ($($name:literal $body:literal)*) => {
        /// Every icon by its name, in the order of the web app's list.
        pub static ICONS: &[(&str, Icon)] = &[$((
            $name,
            Icon {
                name: concat!("talia-lucide-", $name),
                view: 24.0,
                body: concat!(
                    r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#,
                    $body,
                    "</g>"
                ),
            },
        )),*];
    };
}

lucide! {
${drawings.map(([name, inner]) => `    "${name}" r#"${inner}"#`).join("\n")}
}

/// Older names, and the icon each has now.
pub static ALIASES: &[(&str, &str)] = &[
${aliases.map(([from, to]) => `    ("${from}", "${to}"),`).join("\n")}
];
`,
);

// The picker's lists, read out of the source: its sentences go through `msg`.
const options = source("apps/web/src/projectIconOptions.ts");
const listOf = (name) => {
  const start = options.indexOf(`export const ${name}`);
  const open = options.indexOf("= [", start) + 2;
  const close = options.indexOf("\n];", open) + 2;
  const literal = options
    .slice(open, close)
    .replace(/msg\(\{[^}]*\}\)`([^`]*)`/g, (_, words) => JSON.stringify(words))
    .replace(/msg\(`([^`]*)`\)/g, (_, words) => JSON.stringify(words));
  return new Function(`return ${literal};`)();
};
const categories = listOf("PROJECT_ICON_CATEGORIES");
const emojiCategories = listOf("PROJECT_EMOJI_CATEGORIES");

// Tailwind's colours, which are written in OKLCH.
const theme = readFileSync(web.resolve("tailwindcss/theme.css"), "utf8");
const srgb = (name, step) => {
  const found = theme.match(new RegExp(`--color-${name}-${step}: oklch\\(([\\d.]+)% ([\\d.]+) ([\\d.]+)\\)`));
  if (!found) throw new Error(`no colour ${name}-${step}`);
  const [light, chroma, hue] = [found[1] / 100, Number(found[2]), (found[3] * Math.PI) / 180];
  const a = chroma * Math.cos(hue);
  const b = chroma * Math.sin(hue);
  const l = (light + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (light - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (light - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const linear = [
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  ];
  const byte = (value) => {
    const clipped = Math.min(1, Math.max(0, value));
    const gamma = clipped <= 0.0031308 ? 12.92 * clipped : 1.055 * clipped ** (1 / 2.4) - 0.055;
    return Math.round(gamma * 255);
  };
  return `0x${linear.map((value) => byte(value).toString(16).padStart(2, "0")).join("")}`;
};
const colorBlock = source("apps/web/src/projectIconColors.ts");
const colors = [...colorBlock.matchAll(/value: "(\w+)",\s*label: msg\(\{[^}]*\}\)`(\w+)`/g)].map(
  ([, value, label]) => [value, label],
);
if (colors.length !== 18) throw new Error(`${colors.length} colours`);

const rust = (words) => JSON.stringify(words);
mkdirSync(here("../../src/project_setup/"), { recursive: true });
writeFileSync(
  here("../../src/project_setup/offered.rs"),
  `//! Written by \`tests/upstream/project_icons.mjs\` from the web app's lists. Do not edit.

/// The sections of the icon picker.
pub const ICON_CATEGORIES: &[(&str, &[&str])] = &[
${categories.map((one) => `    (${rust(one.label)}, &[${one.icons.map(rust).join(", ")}]),`).join("\n")}
];

/// The sections of the emoji picker: each emoji with its name.
pub const EMOJI_CATEGORIES: &[(&str, &[(&str, &str)])] = &[
${emojiCategories
  .map((one) => `    (${rust(one.label)}, &[${one.emojis.map((e) => `(${rust(e.emoji)}, ${rust(e.label)})`).join(", ")}]),`)
  .join("\n")}
];

/// The colours of icons and monograms: its name on the wire, in words, and the values the web app
/// draws it with on light, in the picker and on dark.
pub const COLORS: &[(&str, &str, u32, u32, u32)] = &[
${colors
  .map(([value, label]) => `    (${rust(value)}, ${rust(label)}, ${srgb(value, 600)}, ${srgb(value, 500)}, ${srgb(value, 400)}),`)
  .join("\n")}
];
`,
);

// What upstream answers.
const { projectMonogram } = await import(join(upstream, "packages/shared/src/projectMonogram.ts"));
const { searchIconNames } = await import(join(upstream, "packages/client-runtime/src/iconSearch.ts"));
const identity = source("apps/web/src/projectIdentity.ts");
const colorOf = new Function(
  "PROJECT_ICON_COLORS",
  `const normalizeProjectName = (name) => name.normalize("NFKC").trim();
   ${identity.slice(identity.indexOf("function projectColor"), identity.indexOf("export function deriveProjectIdentity"))
     .replace("(projectName: string): ProjectIconColor", "(projectName)")}
   return projectColor;`,
)(colors.map(([value]) => ({ value })));
const projects = [
  "Lighthouse", "Harbour map", "talia", "t3code", "my-project", "web_app 2", "api.v2", "A", "ab",
  "No project", "Éclair été", "Straße", "日本語", "한국어", "Ünicode ømlaut", "99 bottles", "x y z",
  "  spaced  out  ", "---", "🚀", "lamp room keeper", "ß",
];
const queries = ["", "  ", "arrow", "Arrow Up", "folder-code", "house", "globe 2", "zzzz", "a", "git"];
writeFileSync(
  here("expected/project_icons.json"),
  `${JSON.stringify({
    identity: projects.map((name) => ({ name, monogram: projectMonogram(name), color: colorOf(name) })),
    names,
    search: queries.map((query) => ({ query, found: searchIconNames(names, query) ?? null })),
  })}\n`,
);
console.log(`${drawings.length} icons, ${aliases.length} older names`);
