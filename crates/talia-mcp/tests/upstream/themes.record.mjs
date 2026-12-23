// The colours `html_preview` and `html_render` draw a page with, from
// upstream's own `htmlRender.ts`.
//
// Usage: node themes.record.mjs <upstream-checkout> <data-dir> <fixtures-dir>
//
// Writes <data-dir>/render_themes.json (what the server draws with) and
// <fixtures-dir>/render_fragments.json (what `cargo test` compares with). It
// only reads the checkout.
import { writeFileSync } from "node:fs";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

const [upstream, data, fixtures] = process.argv.slice(2);
const load = (file) => import(pathToFileURL(path.resolve(upstream, "packages/shared/src", file)).href);
const render = await load("htmlRender.ts");
const palettes = await load("themePalettes.ts");

const base = (appearance) =>
  render.htmlRenderTheme(
    appearance === "light" ? palettes.T3_CODE_LIGHT_THEME_COLORS : palettes.T3_CODE_DARK_THEME_COLORS,
    appearance,
    render.HTML_RENDER_MEASURE_FONTS,
  );

writeFileSync(
  path.join(data, "render_themes.json"),
  `${JSON.stringify(
    {
      widths: render.HTML_RENDER_MEASURE_WIDTHS,
      columnWidth: render.HTML_RENDER_COLUMN_WIDTH,
      dark: base("dark"),
      light: base("light"),
    },
    null,
    1,
  )}\n`,
);

// `HtmlRender.preview`: the viewer's colours, where their mode is the one drawn.
const chosen = (appearance, viewer) => {
  const theme = base(appearance);
  if (viewer?.appearance !== appearance) return theme;
  return {
    appearance,
    variables: Object.fromEntries(
      Object.entries(theme.variables).map(([key, value]) => [
        key,
        key === "--radius" || key.startsWith("--font-") ? value : (viewer.colors[key] ?? value),
      ]),
    ),
  };
};

const colors = {
  "--background": "#102030",
  "--primary": "oklch(62% 0.2 30)",
  "--radius": "9px",
  "--font-sans": "serif",
  "--unknown": "red",
  "--chart-6": "rgba(1, 2, 3 / 0.5)",
};
const cases = [
  ["dark", null],
  ["light", null],
  ["dark", { appearance: "dark", colors }],
  ["light", { appearance: "dark", colors }],
  ["light", { appearance: "light", colors: {} }],
].map(([appearance, viewer]) => ({
  appearance,
  viewer,
  fragment: render.htmlRenderThemeFragment(chosen(appearance, viewer)),
}));

writeFileSync(path.join(fixtures, "render_fragments.json"), `${JSON.stringify(cases, null, 1)}\n`);
