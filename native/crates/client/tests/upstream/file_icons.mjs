// Writes the file icons of the redesigned web app: their rules (../../src/file_icons/table.rs), their
// drawings (../../../app/src/file_icons/drawings.rs) and what upstream's own resolver answers for a
// list of names (expected/file-icons.json). The rules and drawings are those of @pierre/trees and of
// packages/shared/src/fileTreeIcons.ts; see ../../../app/src/file_icons/NOTICE.md. Needs
// `. scripts/upstream-env.sh`, then `node file_icons.mjs` and `cargo fmt`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const here = (path) => new URL(path, import.meta.url);

const store = join(upstream, "node_modules/.pnpm");
const trees = join(
  store,
  readdirSync(store).find((name) => name.startsWith("@pierre+trees@")),
  "node_modules/@pierre/trees/dist",
);
const load = (path) => import(pathToFileURL(path).href);
const { createFileTreeIconResolver } = await load(join(trees, "render/iconResolver.js"));
const { getBuiltInSpriteSheet } = await load(join(trees, "builtInIcons.js"));

const scratch = mkdtempSync(join(tmpdir(), "talia-icons-"));
const archive = join(scratch, "shared.tar");
execFileSync("git", ["-C", upstream, "archive", `--output=${archive}`, WEB, "packages/shared/src"]);
execFileSync("tar", ["-xf", archive, "-C", scratch, "--strip-components=3"]);
const shared = await load(join(scratch, "fileTreeIcons.ts"));
const web = (path) =>
  execFileSync("git", ["-C", upstream, "show", `${WEB}:apps/web/src/${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 26,
  });

// The tables the resolver reads are not exported.
const source = readFileSync(join(trees, "builtInIcons.js"), "utf8");
const object = (name) => {
  const found = source.match(new RegExp(`const ${name} = (\\{[\\s\\S]*?\\n\\});`));
  if (!found) throw new Error(`no ${name}`);
  return new Function(`return ${found[1]}`)();
};
const builtNames = object("BUILT_IN_FILE_NAME_TOKENS");
const builtExtensions = {
  ...object("BUILT_IN_FILE_EXTENSION_TOKENS"),
  ...object("COMPLETE_EXTENSION_OVERRIDES"),
};
const icons = shared.T3_PIERRE_ICONS;
const resolver = createFileTreeIconResolver(icons);

const builtName = (token) => `file-tree-builtin-${token === "bash" ? "bash" : token}`;
const resolve = (path) => {
  let icon = resolver.resolveIcon("file-tree-icon-file", path);
  if (icon.token !== undefined && typeof icon.token !== "string") {
    icon = resolver.resolveIcon("file-tree-icon-file", "file");
  }
  const token =
    icon.name === "file-tree-builtin-image" && icon.token === undefined ? "image" : icon.token;
  return { icon: icon.name, token: token ?? null };
};

// Every drawing a rule can name, and the colours the web app gives it.
const sprite = `${getBuiltInSpriteSheet("complete")}${shared.T3_FILE_ICON_SPRITE}`;
const symbols = new Map();
for (const [, attributes, body] of sprite.matchAll(/<symbol\b([^>]*)>([\s\S]*?)<\/symbol>/g)) {
  const id = attributes.match(/\bid="([^"]+)"/)[1];
  const view = attributes.match(/\bviewBox="0 0 (\d+) (\d+)"/)[1];
  if (!symbols.has(id)) symbols.set(id, { view, body });
}
const colors = new Function(
  `return ${web("components/chat/PierreEntryIcon.tsx").match(/const ICON_COLORS[^=]*=\s*(\{[\s\S]*?\n\});/)[1]}`,
)();

const nameOfToken = new Map();
for (const [fileName, token] of Object.entries(builtNames)) {
  nameOfToken.set(token, resolveBuiltin(fileName));
}
for (const [extension, token] of Object.entries(builtExtensions)) {
  nameOfToken.set(token, resolveBuiltin(`x.${extension}`));
}
nameOfToken.set("default", resolveBuiltin("x.nothing-of-the-kind"));
function resolveBuiltin(fileName) {
  // Without T3's own rules, so that the built-in drawing of a token is what answers.
  return createFileTreeIconResolver({ set: icons.set }).resolveIcon("file-tree-icon-file", fileName)
    .name;
}

const rust = (text) => JSON.stringify(text);
const sorted = (entries) => entries.toSorted(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
const lower = (record) =>
  sorted(Object.entries(record ?? {}).map(([key, value]) => [key.trim().toLowerCase(), value]));
const table = (name, doc, entries) =>
  `/// ${doc}\npub(super) const ${name}: &[(&str, &str)] = &[\n${entries
    .map(([key, value]) => `    (${rust(key)}, ${rust(value)}),\n`)
    .join("")}];\n`;
const note = "//! Written by `tests/upstream/file_icons.mjs`: do not edit.\n\n";

mkdirSync(here("../../src/file_icons/"), { recursive: true });
writeFileSync(
  here("../../src/file_icons/table.rs"),
  note +
    [
      table("NAMES", "File names of the web app's own.", lower(icons.byFileName)),
      // The order of these is the order they are tried in.
      table(
        "CONTAINS",
        "Parts of file names of the web app's own, in the order they are tried.",
        Object.entries(icons.byFileNameContains ?? {}).map(([k, v]) => [k.toLowerCase(), v]),
      ),
      table("EXTENSIONS", "Extensions of the web app's own.", lower(icons.byFileExtension)),
      table("BUILT_NAMES", "File names of Pierre's set, and their token.", sorted(Object.entries(builtNames))),
      table(
        "BUILT_EXTENSIONS",
        "Extensions of Pierre's set, and their token.",
        sorted(Object.entries(builtExtensions)),
      ),
      table("TOKENS", "The drawing of each token of Pierre's set.", sorted([...nameOfToken])),
    ].join("\n"),
);

const colorsOf = (id, body) => {
  // A drawing that names its own colours keeps them; the rest take the token's.
  const pair = body.match(/light-dark\((#[0-9a-f]{6}), (#[0-9a-f]{6})\)/i);
  if (pair) return [pair[1], pair[2]];
  const one = body.match(/(?:stroke|fill)="(#[0-9a-f]{6})"/i);
  if (one) return [one[1], one[1]];
  const token = [...nameOfToken].find(([, name]) => name === id)?.[0];
  return colors[token ?? "default"] ?? colors.default;
};
const used = new Set([
  ...Object.values(icons.byFileName ?? {}),
  ...Object.values(icons.byFileNameContains ?? {}),
  ...Object.values(icons.byFileExtension ?? {}),
  ...nameOfToken.values(),
]);
const constant = (id) => id.replace(/^(file-tree-builtin|t3-file-icon)-/, "").replaceAll("-", "_").toUpperCase();
const drawn = [...used].toSorted().map((id) => {
  const symbol = symbols.get(id);
  if (!symbol) throw new Error(`no drawing ${id}`);
  const body = symbol.body
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/style="(stroke|fill):[^"]*"/g, '$1="currentColor"')
    .replace(/\b(stroke|fill)="#[0-9a-f]{6}"/gi, '$1="currentColor"')
    .replace(/\s*class="[^"]*"/g, "")
    .replace(/\s+/g, " ")
    .replaceAll("> <", "><")
    .trim();
  const [light, dark] = colorsOf(id, symbol.body);
  return { id, view: symbol.view, body, light: light.slice(1), dark: dark.slice(1) };
});
mkdirSync(here("../../../app/src/file_icons/"), { recursive: true });
writeFileSync(
  here("../../../app/src/file_icons/drawings.rs"),
  note +
    "use rune::Icon;\n\n" +
    drawn
      .map(
        ({ id, view, body }) =>
          `static ${constant(id)}: Icon = Icon {\n    name: ${rust(`talia-${id}`)},\n    view: ${view}.0,\n    body: r##"${body}"##,\n};\n`,
      )
      .join("") +
    "\n/// The drawing of this name and its colour in a light and in a dark window.\n" +
    "pub(super) fn drawing(name: &str) -> Option<(&'static Icon, u32, u32)> {\n    Some(match name {\n" +
    drawn
      .map(({ id, light, dark }) => `        ${rust(id)} => (&${constant(id)}, 0x${light}, 0x${dark}),\n`)
      .join("") +
    "        _ => return None,\n    })\n}\n",
);

const LANGUAGES = [
  "bash", "c", "clojure", "cpp", "csharp", "css", "dart", "diff", "dockerfile", "elixir", "erlang",
  "fish", "go", "graphql", "haskell", "html", "ini", "java", "javascript", "js", "json", "jsonc",
  "jsx", "kotlin", "lua", "makefile", "markdown", "md", "mdx", "mermaid", "nix", "objc", "ocaml",
  "perl", "php", "plaintext", "powershell", "proto", "python", "py", "r", "ruby", "rust", "rs",
  "scala", "scss", "sh", "shell", "shellscript", "sql", "svelte", "swift", "terraform", "text",
  "toml", "ts", "tsx", "txt", "typescript", "vue", "xml", "yaml", "yml", "zig", "zsh", "console",
  "constructor",
];
const PATHS = [
  "src/main.rs", "a/b/retry.spec.ts", "x.test.tsx", "Dockerfile", "docker-compose.yml",
  "package.json", "tsconfig.json", ".gitignore", "README.md", "CLAUDE.md", "AGENTS.md",
  "notes.unknownext", "noext", "Makefile", "photo.PNG", "clip.mp4", "song.mp3", "report.pdf",
  "sheet.xlsx", "vite.config.ts", "eslint.config.js", "next.config.mjs", "a.d.ts", "lib.so",
  "x.constructor", "Cargo.toml", "Cargo.lock", "go.mod", "style.module.scss", "icon.svg",
  "x.heic", "archive.tar.gz", "main.tf", "schema.graphql", "data.sqlite", "font.woff2",
];
// The web app's name for a language's file, from its own source.
const pierre = web("pierre-icons.ts");
const record = (name) =>
  new Function(`return ${pierre.match(new RegExp(`const ${name}[^=]*=\\s*(\\{[\\s\\S]*?\\n\\});`))[1]}`)();
const aliases = record("LANGUAGE_EXTENSION_ALIASES");
const fileNames = record("LANGUAGE_FILE_NAMES");
const fileOf = (language) => {
  const id = language.toLowerCase();
  const own = (names) => (Object.hasOwn(names, id) ? names[id] : undefined);
  return own(fileNames) ?? `file.${own(aliases) ?? id}`;
};
mkdirSync(here("expected/"), { recursive: true });
writeFileSync(
  here("expected/file-icons.json"),
  JSON.stringify(
    {
      languages: LANGUAGES.map((language) => ({
        language,
        file: fileOf(language),
        ...resolve(fileOf(language)),
      })),
      paths: PATHS.map((path) => ({ path, ...resolve(path) })),
    },
    null,
    1,
  ) + "\n",
);
rmSync(scratch, { recursive: true, force: true });
console.log(`${drawn.length} drawings`);
