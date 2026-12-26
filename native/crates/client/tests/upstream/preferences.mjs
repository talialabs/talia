// Writes ../../src/preferences/items.json, the list of every setting the redesigned web app can find
// (its page, its words), and expected/preferences.json: what its own search finds for a list of
// queries. Needs `. scripts/upstream-env.sh`, then `node preferences.mjs`.
import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;

const scratch = mkdtempSync(join(tmpdir(), "talia-preferences-"));
const archive = join(scratch, "web.tar");
execFileSync("git", [
  "-C",
  upstream,
  "archive",
  `--output=${archive}`,
  WEB,
  "apps/web/src",
  "packages",
]);
execFileSync("tar", ["-xf", archive, "-C", scratch]);
symlinkSync(join(upstream, "apps/web/node_modules"), join(scratch, "node_modules"));
const search = "apps/web/src/components/settings/settingsSearch.ts";
appendFileSync(join(scratch, search), "\nexport { SETTINGS_SEARCH_ITEMS };\n");

// The shortcuts have the names of the pinned web app, as on their page (`keys_page.mjs`).
const logic = "apps/web/src/components/settings/KeybindingsSettings.logic.ts";
const names = (root) => {
  const source = readFileSync(join(root, logic), "utf8");
  return source.slice(
    source.indexOf("const COMMAND_LABELS"),
    source.indexOf("function titleCaseCommandSegment"),
  );
};
writeFileSync(
  join(scratch, logic),
  readFileSync(join(scratch, logic), "utf8").replace(names(scratch), () => names(upstream)),
);

const store = join(upstream, "node_modules/.pnpm");
const newest = (name) =>
  readdirSync(store)
    .filter((found) => found.startsWith(`${name}@`))
    .sort()
    .at(-1);
const esbuild = await import(join(store, newest("esbuild"), "node_modules/esbuild/lib/main.js"));

/** The words as they are written: translating them is not this app's to do. */
const GT = `
export const msg = (first, ...rest) => {
  if (typeof first === "string") return first;
  if (Array.isArray(first)) {
    const said = (value) => String(value instanceof Object ? Object.values(value)[0] : value);
    return String.raw({ raw: first }, ...rest.map(said));
  }
  return (strings, ...values) => String.raw({ raw: strings }, ...values.map((value) => String(Object.values(value)[0])));
};
export const mSource = (message) => message;
export const useMessages = () => mSource;
export const useGT = () => mSource;
export const plural = () => "";
export const derive = (value) => value;
export const T = () => null;
export const Var = () => null;
export const Plural = () => null;
export const part = () => "";
export const select = () => "";
export const useLocale = () => "en";
export const setLocale = () => {};
export const decodeMsg = (value) => value;
export const useDefaultLocale = () => "en";
export const t = mSource;
`;

const file = (path) =>
  [path, `${path}.ts`, `${path}.tsx`, join(path, "index.ts")].find(
    (found) => existsSync(found) && !found.endsWith("/") && !readdirSafe(found),
  );
function readdirSafe(path) {
  try {
    readdirSync(path);
    return true;
  } catch {
    return false;
  }
}

const sources = {
  name: "sources",
  setup(build) {
    // What a browser loads as a file is nothing to the search.
    build.onResolve({ filter: /\?(url|raw|worker.*|inline)$/ }, (args) => ({
      path: args.path,
      namespace: "file-stub",
    }));
    build.onLoad({ filter: /.*/, namespace: "file-stub" }, () => ({
      contents: 'export default "";',
      loader: "js",
    }));
    build.onResolve({ filter: /^gt-react$/ }, () => ({ path: "gt", namespace: "stub" }));
    build.onLoad({ filter: /.*/, namespace: "stub" }, () => ({ contents: GT, loader: "js" }));
    build.onResolve({ filter: /^~\/(branding|env)$/ }, (args) => ({
      path: args.path,
      namespace: "flags",
    }));
    build.onLoad({ filter: /.*/, namespace: "flags" }, () => ({
      contents: "export const HOSTED_APP_CHANNEL = null; export const isElectron = true;",
      loader: "js",
    }));
    build.onResolve({ filter: /^~\// }, (args) => ({
      path: file(join(scratch, "apps/web/src", args.path.slice(2))),
    }));
    build.onResolve({ filter: /^@t3tools\// }, (args) => {
      const [, name, ...rest] = args.path.split("/");
      const root = join(scratch, "packages", name);
      const exported = JSON.parse(readFileSync(join(root, "package.json"), "utf8")).exports;
      const key = rest.length ? `./${rest.join("/")}` : ".";
      let target = exported[key];
      if (target === undefined) {
        const [pattern, to] = Object.entries(exported).find(
          ([one]) => one.includes("*") && key.startsWith(one.split("*")[0]),
        );
        const held = key.slice(pattern.split("*")[0].length);
        target = JSON.parse(JSON.stringify(to).replaceAll("*", held));
      }
      while (typeof target !== "string") target = target.import ?? target.default ?? target.types;
      return { path: join(root, target) };
    });
  },
};

const bundle = join(scratch, "search.mjs");
await esbuild.build({
  entryPoints: [join(scratch, search)],
  outfile: bundle,
  bundle: true,
  platform: "node",
  format: "esm",
  logLevel: "error",
  plugins: [sources],
  nodePaths: [join(upstream, "apps/web/node_modules"), join(store, "node_modules")],
  banner: {
    js: 'import { createRequire } from "node:module"; const require = createRequire(import.meta.url);',
  },
});
// The web app's rows ask what the platform is; a Linux one is recorded, the flags say the rest.
Object.defineProperty(globalThis, "navigator", { value: { platform: "Linux x86_64", userAgent: "node", language: "en", languages: ["en"] } });
const web = await import(bundle);

const items = web.SETTINGS_SEARCH_ITEMS.map((item) => {
  const out = {
    id: item.id,
    // Another name stands here; in the two "T3 Connect" rows, which are not built, it is a service's.
    title: item.title.replace("in T3 Code", "in talia"),
    page: item.to.replace("/settings/", ""),
    terms: item.searchTerms ?? [],
  };
  if (item.targetId) out.target = item.targetId;
  if (item.secondary) out.secondary = true;
  if (item.macOnly) out.mac = true;
  if (item.windowsOnly) out.windows = true;
  return out;
});
const pages = Object.fromEntries(
  Object.entries(web.SETTINGS_SECTION_LABELS).map(([path, label]) => [
    path.replace("/settings/", ""),
    { section: label, nav: web.SETTINGS_NAV_LABELS[path] },
  ]),
);

const QUERIES = [
  "",
  "  ",
  "diff",
  "Diff Layout",
  "diff layout",
  "layout diff",
  "send",
  "enter",
  "steer",
  "font",
  "  text   generation ",
  "model",
  "notif",
  "settle",
  "auto settle",
  "delete",
  "confirm",
  "archive",
  "usage",
  "limits",
  "width",
  "wrap",
  "theme",
  "contrast",
  "chat",
  "threads",
  "diffs & pull requests",
  "project",
  "worktree",
  "clone",
  "key",
  "cmd+k",
  "mod+enter",
  "sidebar",
  "zzz",
  "a b",
  "restart",
  "sleep",
  "title",
  "stream",
  "prompt",
  "github",
  "token",
];
const found = QUERIES.map((query) => ({
  query,
  ids: web.searchSettings(query, web.SETTINGS_SEARCH_ITEMS).map((item) => item.id),
}));

// The defaults of the settings, and which of them a project can have of its own.
const contracts = join(scratch, "settings.mjs");
await esbuild.build({
  entryPoints: [join(scratch, "packages/contracts/src/settings.ts")],
  outfile: contracts,
  bundle: true,
  platform: "node",
  format: "esm",
  logLevel: "error",
  plugins: [sources],
  nodePaths: [join(upstream, "apps/web/node_modules"), join(store, "node_modules")],
});
const settings = await import(contracts);
const defaults = {
  server: settings.DEFAULT_SERVER_SETTINGS,
  client: settings.DEFAULT_CLIENT_SETTINGS,
  scoped: settings.PROJECT_SCOPED_SERVER_SETTING_KEYS,
};

const here = new URL(".", import.meta.url).pathname;
mkdirSync(join(here, "../../src/preferences"), { recursive: true });
mkdirSync(join(here, "expected"), { recursive: true });
writeFileSync(
  join(here, "../../src/preferences/items.json"),
  `${JSON.stringify({ pages, items })}\n`,
);
writeFileSync(join(here, "expected/preferences.json"), `${JSON.stringify(found, null, 1)}\n`);
writeFileSync(join(here, "expected/setting-defaults.json"), `${JSON.stringify(defaults, null, 1)}\n`);
rmSync(scratch, { recursive: true, force: true });
console.log(`${items.length} settings, ${found.length} queries`);
