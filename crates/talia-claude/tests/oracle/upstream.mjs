// Loads upstream's own modules from its checkout, for the scripts next to this
// one. Bare imports resolve as if made from upstream's server.
import { registerHooks } from "node:module";
import * as nodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

export const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) {
  console.error("TALIA_UPSTREAM is not set; see scripts/upstream-env.sh");
  process.exit(2);
}
const here = new URL("./", import.meta.url);
const server = nodePath.join(upstream, "apps/server");
const anchor = pathToFileURL(nodePath.join(server, "src/anchor.ts")).href;
registerHooks({
  resolve(specifier, context, nextResolve) {
    const bare = !/^(\.|\/|node:|file:|data:)/.test(specifier);
    if (bare && context.parentURL?.startsWith(here.href)) {
      return nextResolve(specifier, { ...context, parentURL: anchor });
    }
    return nextResolve(specifier, context);
  },
  load(url, context, nextLoad) {
    const loaded = nextLoad(url, context);
    const names = exposed.get(url);
    if (names === undefined) return loaded;
    return { ...loaded, source: `${loaded.source}\nexport { ${names.join(", ")} };\n` };
  },
});

const exposed = new Map();
/** Exports what a module keeps to itself, in memory only. Call it before `load`. */
export const exposing = (relative, names) =>
  exposed.set(pathToFileURL(nodePath.join(upstream, relative)).href, names);

export const load = (relative) => import(pathToFileURL(nodePath.join(upstream, relative)).href);
export const bare = (specifier) => import(specifier);
export const crate = fileURLToPath(new URL("../../", here));
export const adapters = "apps/server/src/orchestration-v2/Adapters";
