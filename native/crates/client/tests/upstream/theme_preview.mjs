// Writes `expected/theme_preview.json`: what the web app's `themePreview.ts` makes of the grounds
// of the built-in themes and of some other colours. Needs `. scripts/upstream-env.sh`, then
// `node theme_preview.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const source = execFileSync("git", ["-C", upstream, "show", `${WEB}:packages/shared/src/themePreview.ts`]).toString("utf8");

const dir = mkdtempSync(join(tmpdir(), "theme-preview-"));
try {
  writeFileSync(join(dir, "themePreview.mts"), source.replace(/^import type .*\n/m, "type ThemeAppearance = string;\n"));
  const preview = await import(join(dir, "themePreview.mts"));
  const builtin = JSON.parse(readFileSync(new URL("../../src/themes/builtin.json", import.meta.url)));
  const canvas = builtin.roles.indexOf("canvas");
  const inputs = [
    ...["#000000", "#ffffff", "#ff0000", "#00ff00", "#123456", "#fcfcfc", "#0a0a0a", "oklch(0.7 0.4 150)", "oklch(1 0 0)", "nonsense"].flatMap((one) => [["light", one], ["dark", one]]),
    ...builtin.themes.flatMap((theme) => [
      [theme.appearance, theme.colors[canvas]],
      ...Object.entries(theme.variants ?? {}).map(([mode, colors]) => [mode, colors[canvas]]),
    ]),
  ];
  // A function of the settings page, taken as it is written there.
  const settings = execFileSync("git", ["-C", upstream, "show", `${WEB}:apps/web/src/components/settings/ThemeSettings.tsx`]).toString("utf8");
  const named = settings.match(/^function collectionVariantLabels[\s\S]*?^}\n/m)[0].replace(/themes: ReadonlyArray<ThemeDefinition>/, "themes: any").replace(/\): ReadonlyArray<string>/, ")");
  writeFileSync(join(dir, "variants.mts"), `export ${named}`);
  const { collectionVariantLabels } = await import(join(dir, "variants.mts"));
  const packages = [
    ["Night Owl", "Night Owl Light"],
    ["Ayu Light", "Ayu Mirage", "Ayu Dark"],
    ["One", "One"],
    ["Solo"],
    ["GitHub Light Default", "GitHub Light High Contrast", "GitHub Dark"],
    ["Alpha", "Beta"],
    ["  Mono   Pro ", "mono pro Classic"],
    ["Tokyo Night", "Tokyo Night Storm", "Tokyo Night Light"],
    ["Zed Blue", "Zed"],
  ];
  const variants = packages.map((labels) => [labels, collectionVariantLabels(labels.map((label) => ({ label })))]);
  const out = {
    variants,
    specs: preview.THEME_PREVIEW_RENDER_SPECS,
    standard: preview.STANDARD_THEME_PREVIEW_COLORS,
    mixed: inputs.map(([mode, one]) => ({ mode, canvas: one, base: preview.mixThemePreviewBase({ canvas: one, accent: one, messageAction: one }, mode) })),
  };
  writeFileSync(new URL("expected/theme_preview.json", import.meta.url), `${JSON.stringify(out)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
