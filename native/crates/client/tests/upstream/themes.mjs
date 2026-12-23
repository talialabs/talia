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
  for (const name of ["themePalettes", "themeColors", "themeFile", "vscodeThemeImport"]) {
    const text = read(`packages/shared/src/${name}.ts`)
      .replace('"@t3tools/contracts"', '"./contracts.ts"')
      .replaceAll('from "gt-i18n"', 'from "./i18n.ts"');
    writeFileSync(join(dir, `${name}.ts`), text);
  }
  const web = read("apps/web/src/themePalette.ts");
  writeFileSync(join(dir, "shell.ts"), `export ${constant(web, "STOCK_SHELL_COLORS")}`);

  const imports = await import(join(dir, "vscodeThemeImport.ts"));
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
    "lab(50 40 59.5)", "lab(50% 40% -30% / 0.4)", "lab(100 0 0)", "lab(0 0 0)", "lab(120 -200 200)", "lab(none none none)", "lab(50 0 0 / none)", "lab(50deg 0 0)", "lab(50 1deg 0)", "lab(62.5% 12 -40)",
    "lch(52.2 72.2 50)", "lch(52.2% 50% 1.5turn / 25%)", "lch(50 0 123)", "lch(50 -3 10)", "lch(70 60 none)", "lch(50 20deg 10)", "lch(50 20 10%)", "lch(10deg 20 10)", "LAB(50 1 1)",
    "color(srgb 1 0 0)", "color(srgb 0.5 0.5 0.5)", "color(srgb 50% 25% 10% / 0.5)", "color(srgb 1.2 -0.1 0.3)", "color(srgb none 0.5 none)",
    "color(srgb-linear 0.5 0.25 0.1)", "color(display-p3 1 0 0)", "color(display-p3 0.2 0.4 0.6 / 40%)", "color(a98-rgb 0.6 0.5 0.4)",
    "color(prophoto-rgb 0.6 0.5 0.01)", "color(rec2020 0.6 0.5 0.05)", "color(xyz 0.3 0.4 0.5)", "color(xyz-d65 0.3 0.4 0.5)", "color(xyz-d50 0.3 0.4 0.5)",
    "color( display-p3 0 1 0 )", "color(display-p3 0 1 0", "color(display-p3 0 1)", "color(display-p3 0 1 0 1)", "color(display-p3 0deg 1 0)", "color(oklab 0.5 0 0)", "color(Display-P3 1 0 0)", "COLOR(srgb 1 0 0)", "color(srgb, 1, 0, 0)", "color(srgb 1 0 0 / none)",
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
  // What `serializeThemeFile` writes.
  const written = (parsed) => {
    const one = colors.canonicalizeThemeDefinition(parsed);
    const object = {
      version: 1,
      id: one.id,
      name: one.label,
      appearance: one.appearance,
      colors: one.colors,
      ...(one.variants ? { variants: one.variants } : {}),
      ...(one.collection ? { collection: one.collection } : {}),
      ...(one.managed ? { managed: true } : {}),
      ...(one.css ? { css: one.css } : {}),
      ...(one.syntax ? { syntax: one.syntax } : {}),
    };
    return `${JSON.stringify(object, null, 2)}\n`;
  };
  texts.push(
    file({ css: "" }),
    file({ collection: { id: "Pack.one:2", label: " Pack ", more: 1 } }),
    file({ collection: { id: "no spaces", label: "Pack" } }),
    file({ collection: null }),
    file({ syntax: { light: { comment: { color: "#AABBCC", font_style: "italic", font_weight: 700 } } } }),
    file({ syntax: { dark: { a: { color: "red", font_weight: 500 }, b: { color: "#11223344", font_style: "bold" }, c: 4 }, dim: {} } }),
    file({ syntax: [] }),
  );
  out.files = texts.map((text) => {
    try {
      return [text, written(files.parseThemeFile(JSON.parse(text))), null];
    } catch (error) {
      return [text, null, error.message];
    }
  });

  // Several chosen at once, as the dialog takes them.
  const one = (name, appearance, more = {}) => file({ name, appearance, ...more });
  const batches = [
    [["a.json", one("Solar Light", "light")], ["b.json", one("Solar Dark", "dark")]],
    [["a.json", one("Solar (light)", "light")], ["b.json", one("Solar [Dark]", "dark")]],
    [["a.json", one("Night - Dark", "dark")], ["b.json", one("night light", "light")]],
    [["a.json", one("One Light", "light")], ["b.json", one("one Dark", "dark")], ["c.json", one("ONE dark", "dark")]],
    [["a.json", one("Lighthouse", "light")], ["b.json", one("Darkroom", "dark")]],
    [["a.json", one("Grove Light", "light")], ["b.json", one("Grove Dark", "dark")]],
    [["a.json", one("Dune Light", "light", { css: "a{}" })], ["b.json", one("Dune Dark", "dark", { css: "b{}" })]],
    [["a.json", one("Fern Light", "light", { css: "a{}", syntax: { light: { comment: { color: "#010203" } } } })], ["b.json", one("Fern Dark", "dark", { syntax: { dark: { string: { color: "#040506" } } } })]],
    [["a.json", one("Moss Light", "light")], ["b.json", one("Moss Dark", "dark")], ["c.json", one("Moss Dark", "dark")]],
    [["one.json", one("Same", "dark")], ["two_more.json", one("Same", "dark")], ["same.json", one("Same", "dark")], ["x.json", one("Same 2", "dark")]],
  ];
  out.batches = batches.map((batch) => {
    const parsed = batch.map(([sourceName, text]) => ({ sourceName, theme: imports.parseThemeImport(text) }));
    const paired = imports.pairVsCodeThemes(imports.resolveThemeLabelCollisions(parsed));
    const resolved = imports.resolveThemeLabelCollisions(paired.map((theme) => ({ theme })));
    return [batch, resolved.map(written)];
  });
  const numbered = ["Mine", "a".repeat(48), "東京の夜".repeat(12), `${"é".repeat(47)}x`, `${"a".repeat(45)}👩‍👩‍👧`, "Tokyo 東京 Night"];
  out.numbered = numbered.flatMap((label) => [" (1)", " 12"].map((suffix) => [label, suffix, imports.numberedThemeName(label, suffix)]));

  // VS Code theme files, read as the dialog reads them.
  const vs = (more) => JSON.stringify({ name: "Night", type: "dark", colors: { "editor.background": "#101418" }, ...more });
  const rich = {
    "editor.background": "#1e1e2e", "editor.foreground": "#cdd6f4", "foreground": "#cdd6f4", "descriptionForeground": "#a6adc8",
    "focusBorder": "#cba6f7", "button.background": "#cba6f7", "button.foreground": "#11111b", "sideBar.background": "#181825",
    "sideBar.foreground": "#cdd6f4", "sideBar.border": "#00000000", "terminal.background": "#1e1e2e", "terminal.foreground": "#cdd6f4",
    "terminalCursor.foreground": "#f5e0dc", "editor.selectionBackground": "#9399b240", "input.background": "#313244",
    "editorError.foreground": "#f38ba8", "editorWarning.foreground": "#fab387", "editorWidget.background": "#181825",
    "menu.background": "#1e1e2e", "panel.border": "#585b70", "list.activeSelectionBackground": "#313244",
    "list.hoverBackground": "#31324480", "textCodeBlock.background": "#181825", "editor.findMatchBackground": "#5e3f53",
    "editor.findMatchHighlightBackground": "#3e5767", "input.placeholderForeground": "#cdd6f473", "scrollbarSlider.background": "#585b7080",
  };
  const tokens = [
    { settings: { foreground: "#ffffff" } },
    { scope: "comment", settings: { foreground: "#6c7086", fontStyle: "italic" } },
    { scope: ["string", "constant.character.escape"], settings: { foreground: "#a6e3a1" } },
    { scope: "keyword, storage.type, meta.x > y", settings: { foreground: "#cba6f7", fontStyle: "bold italic" } },
    { scope: "keyword.control", settings: { fontStyle: "" } },
    { scope: "constant", settings: { foreground: "#fab38780" } },
    { scope: "constant.numeric", settings: { foreground: "color(display-p3 0.9 0.4 0.2 / 80%)" } },
    { scope: "entity.name.function", settings: { foreground: "color(srgb 0.5 0.6 0.9)" } },
    { scope: "markup.bold", settings: { fontStyle: "bold" } },
    { scope: "variable", settings: { foreground: "#f00" } },
    { scope: "variable.parameter", settings: { foreground: "nope" } },
    7, { scope: "tag" },
  ];
  const sources = [
    vs({}),
    vs({ type: undefined }),
    vs({ type: "light", colors: { "editor.background": "#ffffff" } }),
    vs({ type: "hcLight", colors: { "editor.background": "#fdf6e3", "editor.foreground": "#586e75", "focusBorder": "#b58900" } }),
    vs({ colors: rich, tokenColors: tokens }),
    vs({ name: undefined, displayName: "catppuccin-mocha", colors: rich }),
    vs({ name: "Dark", colors: rich }),
    vs({ colors: { "editor.background": "#000000", "button.background": "#000000", "focusBorder": "#010101", "editorError.foreground": "#000000" } }),
    vs({ colors: { "editorPane.background": "#777777", "foreground": "#787878", "editorWidget.background": "#346bf1" } }),
    vs({ colors: { "editor.background": "color(display-p3 0.1 0.1 0.12)", "focusBorder": "#ff880020" } }),
    vs({ colors: { "editor.foreground": "#ffffff" } }),
    vs({ colors: { "editor.background": "red" } }),
    vs({ include: "./base.json", colors: {} }),
    vs({ include: "../../../../etc/passwd" }),
    JSON.stringify({ tokenColors: [] }),
    JSON.stringify({ tokenColors: [], colors: { "editor.background": "#202020" } }),
    '// a comment\n{\n  /* another */ "name": "Loose // not one", "type": "dark",\n  "colors": { "editor.background": "#101010", },\n}\n',
    '{"colors": {"editor.background": "#101010"}} x',
    '{"colors": {"editor.background": "#101010",,}}',
    '{"colors": {"editor.background": "#101010"} /* open',
    '// only\n{"version": 1, "name": "Mine", "appearance": "dark", "colors": {"canvas": "#101010"}}',
    '{"version": 1, "name": "Mine", "appearance": "dark", "colors": {"canvas": "#101010"},}',
  ];
  out.vscode = sources.map((source) => {
    try {
      return [source, written(imports.parseThemeImport(source)), null];
    } catch (error) {
      return [source, null, error instanceof SyntaxError ? "That theme file is not valid JSON." : error.message];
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
