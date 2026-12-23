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
writeFileSync(
  new URL("react_context.js", import.meta.url),
  `// Made by react_context.mjs from react-grab ${version} (MIT, react_context.LICENSE). Do not edit.
async function () {
${built.outputFiles[0].text}
const context = await reactGrab.getElementContext(this);
const text = (value, most) => (typeof value === "string" ? value.slice(0, most) : null);
const number = (value) => (Number.isSafeInteger(value) ? value : null);
const frame = context.stack?.[0];
// react-grab names a component only where its hook was there before React was, as in the
// desktop app's webview. Here the hook comes at the pick, so the fibers are walked as well.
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
  componentName: text(context.componentName ?? named(), 4096),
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
