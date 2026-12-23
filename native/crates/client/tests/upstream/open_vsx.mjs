// `expected/open_vsx.json`: what the web app's own search of Open VSX and its import of an
// extension make of answers that are made up here. Needs `. scripts/upstream-env.sh`, then
// `node open_vsx.mjs`.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const read = (path) => execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { maxBuffer: 1 << 28 }).toString("utf8");
const constant = (text, name) => text.match(new RegExp(`^(export )?const ${name}\\b[\\s\\S]*?;\\n`, "m"))[0].replace(/^export /, "");

const dir = mkdtempSync(join(tmpdir(), "open-vsx-"));
const out = {};
try {
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  symlinkSync(join(upstream, "packages/shared/node_modules"), join(dir, "node_modules"));
  const limit = constant(read("packages/contracts/src/server.ts"), "THEME_CSS_MAX_LENGTH");
  writeFileSync(join(dir, "contracts.ts"), `export ${limit}`);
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
  for (const name of ["themePalettes", "themeColors", "themeFile", "vscodeThemeImport", "openVsxThemes"]) {
    const text = read(`packages/shared/src/${name}.ts`)
      .replace('"@t3tools/contracts"', '"./contracts.ts"')
      .replaceAll('from "gt-i18n"', 'from "./i18n.ts"');
    writeFileSync(join(dir, `${name}.ts`), text);
  }
  const vsx = await import(join(dir, "openVsxThemes.ts"));
  const colors = await import(join(dir, "themeColors.ts"));
  const require = createRequire(join(upstream, "packages/shared/package.json"));
  const JSZip = require("jszip");

  // Address to [status, body in base64, said length or null].
  let pages = {};
  globalThis.fetch = async (input, options = {}) => {
    const url = String(input);
    const [status, body, length] = pages[url] ?? [404, "", null];
    const bytes = options.method === "HEAD" ? null : Buffer.from(body, "base64");
    return new Response(bytes, { status, headers: length === null ? {} : { "content-length": String(length) } });
  };
  const page = (value, status = 200, length = null) => [status, Buffer.from(typeof value === "string" || Buffer.isBuffer(value) ? value : JSON.stringify(value)).toString("base64"), length];

  const api = "https://open-vsx.org/api";
  const detail = (namespace, name, more = {}) => ({
    namespace, name, version: "1.2.0", displayName: `${name} theme`, description: `About ${name}`, downloadCount: 1234, license: "MIT",
    repository: `https://github.com/${namespace}/${name}`,
    files: { manifest: `${api}/${namespace}/${name}/m`, sha256: `${api}/${namespace}/${name}/s`, download: `${api}/${namespace}/${name}/d` },
    ...more,
  });
  const manifest = (more = {}) => ({ name: "x", license: "MIT", contributes: { themes: [{ path: "./t.json" }] }, ...more });
  const hit = (name, detailMore = {}, manifestMore = {}, head = [200, "", 5000]) => {
    pages[`${api}/pub/${name}`] = page(detail("pub", name, detailMore));
    pages[`${api}/pub/${name}/m`] = page(manifest(manifestMore));
    pages[`${api}/pub/${name}/d`] = head;
    return { namespace: "pub", name };
  };
  const query = "dark night";
  const search = `${api}/-/search?query=dark+night&category=Themes&sortBy=rating&sortOrder=desc&size=16`;
  const hits = [
    hit("good"),
    hit("closed", { license: "Proprietary" }),
    hit("unthemed", {}, { contributes: {} }),
    hit("relicensed", {}, { license: "GPL-3.0" }),
    hit("huge", {}, {}, [200, "", 30 * 1024 * 1024]),
    hit("gone", {}, {}, [404, "", null]),
    hit("elsewhere", { files: { manifest: "https://example.invalid/m", sha256: `${api}/a`, download: `${api}/b` } }),
    hit("bare", { displayName: "", repository: undefined, homepage: "http://insecure.invalid", url: "https://open-vsx.org/extension/pub/bare" }),
    { namespace: "pub" },
    { namespace: "pub", name: "missing" },
  ];
  pages[search] = page({ extensions: hits });
  const found = await vsx.searchOpenVsxThemes(query, { sortBy: "rating" });
  out.search = {
    pages,
    query,
    found: found.map((one) => [one.id, one.collectionId, one.name, one.publisher, one.description, one.downloadCount, one.sourceUrl, one.version]),
  };

  const workbench = (background, more = {}) => ({ "editor.background": background, "editor.foreground": "#d0d0d0", ...more });
  const imports = [];
  const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
  const run = async (label, files, more = {}) => {
    pages = {};
    const zip = new JSZip();
    const packaged = { publisher: "pub", name: "good", version: "1.2.0", license: "MIT", ...more.packaged };
    zip.file("extension/package.json", JSON.stringify(packaged), { compression: "STORE" });
    for (const [path, value] of Object.entries(files)) {
      zip.file(path, typeof value === "string" ? value : JSON.stringify(value), { compression: "DEFLATE", createFolders: false });
    }
    const bytes = await zip.generateAsync({ type: "nodebuffer" });
    pages[`${api}/pub/good/m`] = page(more.manifest ?? packaged);
    pages[`${api}/pub/good/d`] = page(bytes);
    pages[`${api}/pub/good/s`] = page(more.checksum ?? `${sha(bytes)}  good.vsix\n`);
    const extension = { id: "pub.good", collectionId: "open-vsx:pub.good", name: "Good Themes", publisher: "pub", version: "1.2.0", license: "MIT", manifestUrl: `${api}/pub/good/m`, sha256Url: `${api}/pub/good/s`, vsixUrl: `${api}/pub/good/d` };
    let themes = null;
    let error = null;
    try {
      themes = (await vsx.importOpenVsxThemeExtension(extension)).map((theme) => {
        const one = colors.canonicalizeThemeDefinition(theme);
        const object = { version: 1, id: one.id, name: one.label, appearance: one.appearance, colors: one.colors, ...(one.variants ? { variants: one.variants } : {}), ...(one.collection ? { collection: one.collection } : {}), ...(one.syntax ? { syntax: one.syntax } : {}) };
        return `${JSON.stringify(object, null, 2)}\n`;
      });
    } catch (cause) {
      error = cause.message;
    }
    imports.push({ label, pages, themes, error });
  };
  const contributes = (...themes) => ({ contributes: { themes } });
  await run("a pair and an include", {
    "extension/themes/base.json": { colors: workbench("#101010", { "focusBorder": "#ff8800", "nothing.used": "#ffffff" }), tokenColors: [{ scope: "comment", settings: { foreground: "#777777" } }] },
    "extension/themes/night dark.json": '// comment\n{ "include": "./base.json", "colors": { "sideBar.background": "#181818", }, "tokenColors": [{ "scope": "string", "settings": { "foreground": "#88cc88" } }] }',
    "extension/themes/night light.json": { colors: workbench("#fafafa", { "editor.foreground": "#202020" }) },
  }, { packaged: contributes({ label: "Night Dark", uiTheme: "vs-dark", path: "./themes/night dark.json" }, { label: "Night Light", uiTheme: "vs", path: "themes/night light.json" }) });
  await run("two of one name", {
    "extension/a.json": { colors: workbench("#101010") },
    "extension/b.json": { colors: workbench("#202020") },
  }, { packaged: contributes({ label: "Same", path: "a.json" }, { label: "Same", path: "b.json" }, { label: "Same", path: "a.json" }, { path: "b.json", uiTheme: "hc-black" }) });
  await run("a cycle", { "extension/a.json": { include: "./b.json" }, "extension/b.json": { include: "./a.json" } }, { packaged: contributes({ path: "a.json" }) });
  await run("out of the package", { "extension/a.json": { include: "../../../etc/passwd" } }, { packaged: contributes({ path: "a.json" }) });
  await run("a missing file", {}, { packaged: contributes({ path: "a.json" }) });
  await run("no themes", {}, { packaged: {} });
  await run("another version", {}, { packaged: { version: "2.0.0", ...contributes({ path: "a.json" }) }, manifest: { license: "MIT", ...contributes({ path: "a.json" }) } });
  await run("another licence", {}, { packaged: { license: "GPL-3.0", ...contributes({ path: "a.json" }) } });
  await run("a wrong checksum", {}, { packaged: contributes({ path: "a.json" }), checksum: "0".repeat(64) });
  await run("no checksum", {}, { packaged: contributes({ path: "a.json" }), checksum: "none" });
  await run("a huge file", { "extension/a.json": `{"colors":{"editor.background":"#000000"}}${" ".repeat(300 * 1024)}` }, { packaged: contributes({ path: "a.json" }) });
  await run("too many themes", {}, { packaged: contributes(...Array.from({ length: 41 }, () => ({ path: "a.json" }))) });
  out.imports = imports;

  writeFileSync(new URL("expected/open_vsx.json", import.meta.url).pathname, `${JSON.stringify(out)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
