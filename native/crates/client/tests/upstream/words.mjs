// The web app's Markdown pipeline (`wordsHast`), loaded from the pinned checkout for the scripts
// that hold what an answer's words mean against it. Needs `. scripts/upstream-env.sh`.
import { execFileSync } from "node:child_process";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
// The modules are run where they lie, so the checkout has to have the web app's text of them.
execFileSync("git", ["-C", upstream, "diff", "--quiet", "HEAD", WEB, "--",
  "apps/web/src/markdown/wordsHast.ts", "apps/web/src/markdown/markdownText.ts",
  "apps/web/src/components/chat/markdownRenderer.ts"]);
const web = `${upstream}/apps/web`;
const words = `${web}/node_modules/@pierre/words/dist`;
const { createServer } = await import(`${web}/node_modules/vite/dist/vite/node/index.js`);
const server = await createServer({
  configFile: false, root: web, logLevel: "error", appType: "custom",
  server: { middlewareMode: true, hmr: false, watch: null, ws: false },
  optimizeDeps: { noDiscovery: true },
  resolve: { alias: {
    "@pierre/words/core": `${words}/core.js`, "@pierre/words/wasm": `${words}/words.wasm.mjs`, "~": `${web}/src`,
  } },
});
const module = await server.ssrLoadModule("/src/markdown/wordsHast.ts");

/** An answer as the web app's tree of it. */
export const tree = (text) => module.wordsHast(text, { math: true, extensions: {} });
/** Any other module of the web app. */
export const load = (path) => server.ssrLoadModule(path);
export const close = () => server.close();
