// Writes the built-in themes the app ships (`../../src/themes/builtin.json`) and
// `expected/themes.json`: what the web app's own code makes of colours, theme files, the two
// colours of a guided theme and one changed colour of an advanced one. Needs
// `. scripts/upstream-env.sh`, then `node themes.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const read = (path) => execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { maxBuffer: 1 << 28 }).toString("utf8");
const constant = (text, name) => text.match(new RegExp(`^(export )?const ${name}\\b[\\s\\S]*?;\\n`, "m"))[0].replace(/^export /, "");

const dir = mkdtempSync(join(tmpdir(), "themes-"));
const out = {};
try {
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  symlinkSync(join(upstream, "packages/shared/node_modules"), join(dir, "node_modules"));
  const limit = constant(read("packages/contracts/src/server.ts"), "THEME_CSS_MAX_LENGTH");
  writeFileSync(join(dir, "contracts.ts"), `export ${limit}`);
  // The messages as written, in the source's language.
  writeFileSync(
    join(dir, "i18n.ts"),
    `export const mSource = (text: unknown) => text;
export function msg(first: any, ...values: Array<Record<string, unknown>>): any {
  if (typeof first === "string") return first;
  if (!Array.isArray(first)) return (strings: any, ...more: any[]) => msg(strings, ...more);
  return first.reduce((all, part, at) => all + part + (at < values.length ? Object.values(values[at])[0] : ""), "");
}
`,
  );
  for (const name of ["themePalettes", "themeColors", "themeFile"]) {
    const text = read(`packages/shared/src/${name}.ts`)
      .replace('"@t3tools/contracts"', '"./contracts.ts"')
      .replaceAll('from "gt-i18n"', 'from "./i18n.ts"');
    writeFileSync(join(dir, `${name}.ts`), text);
  }
  const web = read("apps/web/src/themePalette.ts");
  writeFileSync(join(dir, "shell.ts"), `export ${constant(web, "STOCK_SHELL_COLORS")}`);

  const palettes = await import(join(dir, "themePalettes.ts"));
  const colors = await import(join(dir, "themeColors.ts"));
  const files = await import(join(dir, "themeFile.ts"));
  const { STOCK_SHELL_COLORS } = await import(join(dir, "shell.ts"));

  const { THEME_COLOR_ROLES, BUILT_IN_THEMES, RESERVED_THEME_IDS } = palettes;
  const roles = [...THEME_COLOR_ROLES];
  const list = (map) => roles.map((role) => map[role]);
  const theme = (one) => ({
    id: one.id,
    label: one.label,
    appearance: one.appearance,
    colors: list(one.colors),
    ...(one.variants ? { variants: Object.fromEntries(Object.entries(one.variants).map(([mode, map]) => [mode, list(map)])) } : {}),
  });
  const builtin = {
    roles,
    reserved: [...RESERVED_THEME_IDS],
    themes: BUILT_IN_THEMES.map((one) => theme(colors.canonicalizeThemeDefinition(one))),
    stock: Object.fromEntries(
      ["light", "dark"].map((mode) => [
        mode,
        list(Object.fromEntries(Object.entries({ ...colors.getStandardThemeColors(mode), ...STOCK_SHELL_COLORS[mode] }).map(([role, value]) => [role, colors.toCanonicalThemeColor(value)]))),
      ]),
    ),
  };

  const inputs = [
    "#fff", "#FFF", "fff", "#f5f5f5", "#15151580", "#abcd", "#123456", "#000", "#808080", "rebeccapurple", "Tomato", "transparent",
    "rgb(255, 0, 0)", "rgb(255 0 0 / 50%)", "rgba(12, 34, 56, 0.5)", "rgb(10% 20% 30%)", "rgb(none 10 20)", "rgb(300 -10 20)",
    "hsl(210, 50%, 40%)", "hsl(210 50% 40% / 0.25)", "hsl(1turn 100% 50%)", "hsla(120deg, 100%, 25%, 40%)", "hsl(none 0% 50%)",
    "hwb(90 20% 30%)", "hwb(0 80% 80%)", "hwb(400 0% 0% / 10%)",
    "oklab(0.5 0.1 -0.1)", "oklab(60% 20% -30% / 0.3)", "oklab(2 0 0)",
    "oklch(0.62 0.2 280)", "oklch(62% 50% 280deg / 40%)", "oklch(0.7 0.4 150)", "oklch(0.5 -1 20)", "oklch(0.5 0.1 -90)", "oklch(0.5 0.1 784.0625)",
    "oklch(0.982446 0.010114 325.653)", "oklch(0.5 0.1 200 / none)", "oklch(none none none)", "oklch(1.2 0 0)",
    "  oklch(0.5 0.1 200)  ", "OKLCH(0.5 0.1 200)", "oklch(0.5, 0.1, 200)", "red blue", "", "url(x)", "var(--x)",
    "color-mix(in oklab, red, blue)", "#12345", "rgb(1 2)", "hsl(10 10 10)", "oklch(0.5 0.1)", "#ff0000ff", "rgb(.5 1e2 +3)",
  ];
  out.colors = inputs.map((input) => [input, colors.toCanonicalThemeColor(input), colors.themeColorToHex(input)]);

  const seeds = [
    ["light", "#faf5fa", "#a84370"], ["dark", "#180f1b", "#a84370"], ["light", "#ffffff", "#000000"],
    ["dark", "#000000", "#ffffff"], ["dark", "#101418", "#3b82f6"], ["light", "#f0f4e8", "#2f6b2f"],
    ["light", "#777777", "#ff8800"], ["dark", "oklch(0.3 0.1 40)", "#00ffcc"], ["light", "#222222", "#eeee00"],
  ];
  out.vivid = seeds.map(([mode, canvas, accent]) => [mode, canvas, accent, list(colors.createVividThemeColors(mode, canvas, accent))]);

  const base = {
    light: colors.createVividThemeColors("light", "#faf5fa", "#a84370"),
    dark: colors.createVividThemeColors("dark", "#101418", "#3b82f6"),
  };
  const values = ["#336699", "#f4e9d8", "#10131a", "oklch(0.7 0.2 140 / 60%)"];
  const changed = ["canvas", "surface", "text", "mutedForeground", "border", "input", "sidebar", "sidebarControlSurface", "sidebarRowSelected", "accent", "secondary", "accentSurface", "messageAction", "messageSurface", "codeBackground", "terminalBackground", "searchMatchBackground", "searchMatchActiveBackground", "error", "warning", "chrome"];
  out.family = [];
  for (const mode of ["light", "dark"]) {
    for (const role of changed) {
      for (const value of values) {
        const next = colors.updateThemeColorFamily(mode, base[mode], role, value);
        const moved = roles.flatMap((one) => (next[one] === base[mode][one] ? [] : [[one, next[one]]]));
        out.family.push([mode, role, value, moved]);
      }
    }
  }
  out.base = { light: list(base.light), dark: list(base.dark) };

  const names = ["My Theme", "  Night Owl  ", "a".repeat(80), "Ünïcode Name", "日本語", "Tokyo 東京 Night", "!!!", "Dark", "T3 Chat", "Grove", "é"];
  out.ids = names.map((name) => [name, files.themeIdFromName(name)]);

  const file = (more) => JSON.stringify({ version: 1, name: "Mine", appearance: "dark", colors: { canvas: "#101010" }, ...more });
  const texts = [
    file({}),
    file({ appearance: "light", colors: { canvas: "#fafafa", accent: "rgb(10 20 200)" }, id: "mine-2" }),
    file({ canvas: "#101418", accent: "#3b82f6", colors: { text: "#eeeeee" } }),
    file({ variants: { light: { canvas: "#ffffff" } } }),
    file({ variants: { dark: { canvas: "#ffffff" } } }),
    file({ variants: { blue: {} } }),
    file({ variants: [] }),
    file({ variants: { light: {} } }),
    file({ colors: {} }),
    file({ colors: { canvas: "url(x)" } }),
    file({ colors: { canvas: 5 } }),
    file({ colors: { paint: "#000000" } }),
    file({ colors: [] }),
    file({ id: "dark" }),
    file({ id: "ocean" }),
    file({ id: "No Spaces" }),
    file({ name: "" }),
    file({ name: "x".repeat(49) }),
    file({ name: "Ocean" }),
    file({ name: "  Padded  " }),
    file({ version: 2 }),
    file({ appearance: "blue" }),
    file({ canvas: "nope", accent: "#000000" }),
    file({ canvas: "#000000" }),
    file({ collection: { id: "a", label: "" } }),
    file({ css: 4 }),
    file({ css: "body{}", syntax: { dark: {} }, managed: true }),
    "[]",
    "7",
    "null",
  ];
  out.files = texts.map((text) => {
    try {
      const parsed = files.parseThemeFile(JSON.parse(text));
      // What `serializeThemeFile` writes, without what is not a colour.
      const canonical = colors.canonicalizeThemeDefinition(parsed);
      const written = {
        version: 1,
        id: canonical.id,
        name: canonical.label,
        appearance: canonical.appearance,
        colors: canonical.colors,
        ...(canonical.variants ? { variants: canonical.variants } : {}),
        ...(canonical.managed ? { managed: true } : {}),
      };
      return [text, `${JSON.stringify(written, null, 2)}\n`, null];
    } catch (error) {
      return [text, null, error.message];
    }
  });

  const target = new URL("../../src/themes/", import.meta.url).pathname;
  mkdirSync(target, { recursive: true });
  writeFileSync(join(target, "builtin.json"), `${JSON.stringify(builtin)}\n`);
  mkdirSync(new URL("expected/", import.meta.url).pathname, { recursive: true });
  writeFileSync(new URL("expected/themes.json", import.meta.url).pathname, `${JSON.stringify(out)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
