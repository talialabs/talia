// Writes `expected/environment_themes.json`: what the web app's own code shows of the themes a
// server publishes, and when it applies a server's default theme. Needs
// `. scripts/upstream-env.sh`, then `node environment_themes.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const read = (path) => execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { maxBuffer: 1 << 28 }).toString("utf8");
const fn = (text, name) => text.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"))[0].replace(/^export /, "");

const dir = mkdtempSync(join(tmpdir(), "environment-themes-"));
const out = {};
try {
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  symlinkSync(join(upstream, "packages/shared/node_modules"), join(dir, "node_modules"));
  const limit = read("packages/contracts/src/server.ts").match(/^export const THEME_CSS_MAX_LENGTH[^\n]*\n/m)[0];
  writeFileSync(join(dir, "contracts.ts"), limit);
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
  const hook = read("apps/web/src/hooks/useDefaultTheme.ts");
  writeFileSync(
    join(dir, "web.ts"),
    [
      'import { createVividThemeColors, getDefaultThemeColors, toCanonicalThemeColor } from "./themeColors.ts";',
      'import { isReservedThemeId } from "./themeFile.ts";',
      'import { THEME_COLOR_ROLES } from "./themePalettes.ts";',
      "const THEME_COLOR_ROLE_SET = new Set<string>(THEME_COLOR_ROLES);",
      fn(web, "lenientThemeColorOverrides"),
      fn(web, "publishedThemeColors"),
      fn(web, "environmentThemeDefinition"),
      "export " + fn(web, "publishedThemeDefinitions"),
      "export " + fn(hook, "defaultThemeGeneration"),
      "export " + fn(hook, "defaultThemeToApply"),
      "export " + fn(hook, "themeSetsOwnMode"),
    ].join("\n"),
  );
  const shell = await import(join(dir, "web.ts"));
  const { THEME_COLOR_ROLES } = await import(join(dir, "themePalettes.ts"));
  const colors = await import(join(dir, "themeColors.ts"));
  const roles = [...THEME_COLOR_ROLES];
  const list = (map) => roles.map((role) => colors.toCanonicalThemeColor(map[role]));

  const theme = (id, more) => ({ id, name: "Harbor", appearance: "dark", ...more });
  const published = [
    theme("seeded", { canvas: "#101418", accent: "#3b82f6" }),
    theme("short-seeds", { appearance: "light", canvas: "#fff", accent: "#000" }),
    theme("colored", { colors: { canvas: "#111111", text: "oklch(0.9 0 0)" } }),
    theme("seeded-and-colored", { canvas: "#101418", accent: "#3b82f6", colors: { text: "#eeeeee" } }),
    theme("both", { canvas: "#101418", accent: "#3b82f6", variants: { light: { canvas: "#fafafa" } } }),
    theme("variant-only", { variants: { light: { canvas: "#fafafa" } } }),
    theme("variant-empty", { canvas: "#101418", accent: "#3b82f6", variants: { light: {} } }),
    theme("own-variant", { colors: { canvas: "#111111" }, variants: { dark: { canvas: "#ffffff" } } }),
    theme("unknown-roles", { colors: { paint: "#000000", canvas: "nope", accent: "#336699" } }),
    theme("nothing-usable", { colors: { paint: "#000000", canvas: "url(x)" } }),
    theme("no-colors", {}),
    theme("one-seed", { canvas: "#101418" }),
    theme("styled", { canvas: "#101418", accent: "#3b82f6", css: "body{}" }),
    theme("unstyled", { canvas: "#101418", accent: "#3b82f6", css: "" }),
    theme("t3-chat", { canvas: "#101418", accent: "#3b82f6" }),
    theme("ocean", { canvas: "#101418", accent: "#3b82f6" }),
  ];
  out.published = published.map((one) => {
    const [made] = shell.publishedThemeDefinitions([one]);
    if (made === undefined) return [one, null];
    const other = made.appearance === "dark" ? "light" : "dark";
    return [
      one,
      {
        label: made.label,
        appearance: made.appearance,
        colors: list(made.colors),
        variant: made.variants?.[other] ? list(made.variants[other]) : null,
        managed: made.managed === true,
        css: made.css ?? null,
      },
    ];
  });

  const values = ["", "ocean"];
  const times = ["", "2026-12-01T10:00:00.000Z", "2026-12-02T10:00:00.000Z"];
  out.due = [];
  for (const value of values) {
    for (const setAt of times) {
      for (const applied of [null, "ocean", `ocean@${times[1]}`, `@${times[1]}`]) {
        out.due.push([
          value,
          setAt,
          applied ?? "",
          shell.defaultThemeToApply({ environmentId: "e", defaultTheme: value, defaultThemeSetAt: setAt, appliedGeneration: applied, resolves: true }),
        ]);
      }
    }
  }
  out.ownMode = [];
  for (const appearance of ["", "dark"]) {
    for (const themeAt of times) {
      for (const modeAt of times) {
        out.ownMode.push([appearance, themeAt, modeAt, shell.themeSetsOwnMode({ defaultThemeSetAt: themeAt, defaultAppearance: appearance, defaultAppearanceSetAt: modeAt })]);
      }
    }
  }

  mkdirSync(new URL("expected/", import.meta.url).pathname, { recursive: true });
  writeFileSync(new URL("expected/environment_themes.json", import.meta.url).pathname, `${JSON.stringify(out)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
