// Upstream's web app under Node, for `offer.mjs` and `../trial/press.mjs`: its modules as they are, with the
// bundler's part and the strings' library made up.
import { existsSync, readFileSync, statSync } from "node:fs";
import { createRequire, registerHooks } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export const root = process.env.TALIA_UPSTREAM;
const web = join(root, "apps/web/src");
export const APP = JSON.parse(readFileSync(join(root, "apps/web/package.json"), "utf8")).version;

// The strings of `gt-react`, in English: only words come from it.
const words = `
const filled = (value) => (value !== null && typeof value === "object" ? Object.values(value)[0] : value);
export const msg = (text, ...values) =>
  Array.isArray(text) ? text.reduce((all, part, i) => all + part + (i < values.length ? filled(values[i]) : ""), "")
    : typeof text === "string" ? text : msg;
export const part = msg;
export const plural = ({ count }, forms) => (count === 1 ? forms.one : forms.other);
export const mSource = (text) => text;
export const getLocale = () => "en";
export const getMessages = async () => mSource;
`;

// The bundler's part: its `~`, imports without an ending, and `import.meta.env`.
const file = (path) => ["", ".ts", ".tsx", "/index.ts"].map((end) => path + end).find((one) => existsSync(one) && statSync(one).isFile());
registerHooks({
  resolve(name, context, next) {
    if (name === "gt-react") return { url: "words:gt-react", shortCircuit: true };
    const from = context.parentURL?.startsWith("file:") ? dirname(fileURLToPath(context.parentURL)) : web;
    const path = name.startsWith("~/") ? join(web, name.slice(2)) : name.startsWith(".") ? resolve(from, name) : null;
    const found = path && file(path);
    return found ? { url: pathToFileURL(found).href, shortCircuit: true } : next(name, context);
  },
  load(url, context, next) {
    if (url === "words:gt-react") return { format: "module", shortCircuit: true, source: words };
    if (url.endsWith("/apps/web/src/branding.ts"))
      return { format: "module", shortCircuit: true, source: `export const APP_VERSION = ${JSON.stringify(APP)};` };
    return next(url, context);
  },
});
export const upstream = (path) => import(pathToFileURL(join(root, path)).href);
export const library = (name) => import(pathToFileURL(createRequire(join(root, "packages/client-runtime/package.json")).resolve(name)).href);
// A function that its module keeps to itself, as it stands there.
const { stripTypeScriptTypes } = await import("node:module");
export const inner = (path, name, scope) => {
  const text = readFileSync(join(root, path), "utf8").match(new RegExp(`^(?:export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"))[0];
  const code = stripTypeScriptTypes(text.replace(/^export /, ""));
  return new Function(...Object.keys(scope), `${code}; return ${name};`)(...Object.values(scope));
};
