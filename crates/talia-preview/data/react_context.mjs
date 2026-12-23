// Writes react_context.js: `getElementContext` of react-grab (MIT, react_context.LICENSE) with
// what it imports, as one script, from the modules upstream's desktop app installs. Upstream
// inlines the same into its page script (`pageWorldFunction` of its vite.config.ts).
// Needs `. scripts/upstream-env.sh`, then `node react_context.mjs`.
import { createRequire } from "node:module";
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const upstream = process.env.TALIA_UPSTREAM;
const modules = join(upstream, "apps/desktop/node_modules");
const store = join(upstream, "node_modules/.pnpm");
const esbuild = readdirSync(store).filter((name) => /^esbuild@/.test(name)).sort().at(-1);
const { build } = createRequire(import.meta.url)(join(store, esbuild, "node_modules/esbuild"));
const { version } = JSON.parse(readFileSync(join(modules, "react-grab/package.json"), "utf8"));
const built = await build({
  stdin: {
    contents: 'export { getElementContext } from "react-grab/primitives";',
    resolveDir: join(upstream, "apps/desktop"),
  },
  bundle: true,
  minify: true,
  format: "iife",
  globalName: "reactGrab",
  platform: "browser",
  legalComments: "inline",
  write: false,
});
const made = `// Made by react_context.mjs from react-grab ${version} (MIT, react_context.LICENSE). Do not edit.`;
// Run at the start of every document, before React: react-grab's hook has to be there when React
// loads, as it is in upstream's webview (its preload), or nothing says where a component is from.
writeFileSync(
  new URL("react_grab.js", import.meta.url),
  `${made}
(() => {
// The top frame of a page of this machine or its own network: a stranger's page gets nothing
// of ours. Elsewhere the fibers are walked for the name.
const host = location.hostname.replace(/^\\[|\\]$/g, "");
// A name can begin like a private address (\`10.example.com\`), so an IPv4 one has to be whole.
const local =
  /^\\d+\\.\\d+\\.\\d+\\.\\d+$/.test(host)
    ? /^(127|10|192\\.168|169\\.254|172\\.(1[6-9]|2\\d|3[01]))\\./.test(host)
    : /^(localhost|.*\\.localhost|::1|f[cd][0-9a-f]{2}:.*|fe80:.*)$/i.test(host);
if (window !== window.top || window.__taliaReactGrab) return;
if (!local) return;
${built.outputFiles[0].text}
Object.defineProperty(window, "__taliaReactGrab", { value: reactGrab });
})();
`,
);
writeFileSync(
  new URL("react_context.js", import.meta.url),
  `${made}
async function () {
const context = (await window.__taliaReactGrab?.getElementContext(this)) ?? {};
const text = (value, most) =>
  typeof value === "string" ? value.slice(0, most).toWellFormed() : null;
const number = (value) => (Number.isSafeInteger(value) ? value : null);
// The first frame that names a file: the element's own often names none.
const frame = context.stack?.find((one) => one.fileName) ?? context.stack?.[0];
// A page that loaded before the hook came has its fibers walked for the name.
const named = () => {
  const key = Object.keys(this).find((name) => name.startsWith("__reactFiber$"));
  let fiber = key ? this[key] : null;
  for (let up = 0; fiber && up < 1000; up += 1, fiber = fiber.return) {
    const type = fiber.type?.render ?? fiber.type?.type ?? fiber.type;
    const name = typeof type === "function" ? type.displayName || type.name : null;
    if (typeof name === "string" && /^[A-Z]/.test(name)) return name;
  }
  return null;
};
return {
  // Of the same frame as the file and line, or none: the first with a file may be a parent's.
  componentName: text(
    frame?.fileName
      ? /^[A-Z]/.test(frame.functionName ?? "")
        ? frame.functionName
        : null
      : (context.componentName ?? named()),
    4096,
  ),
  source: frame
    ? {
        functionName: text(frame.functionName, 4096),
        fileName: text(frame.fileName, 16384),
        lineNumber: number(frame.lineNumber),
        columnNumber: number(frame.columnNumber),
      }
    : null,
};
}
`,
);
