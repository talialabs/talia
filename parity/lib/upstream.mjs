// Module resolution for code that lives outside the upstream checkout but runs
// upstream's own modules. Import this first (or pass it to `node --import`).
//
// - A bare specifier imported from `parity/` resolves as if upstream's
//   `apps/server`, `apps/web` or `packages/client-runtime` had imported it.
// - `upstream:<path>` is a file in the upstream checkout.
//
// Nothing is written to the checkout.
import { createRequire, registerHooks } from "node:module";
import { pathToFileURL } from "node:url";
import * as fs from "node:fs";
import * as path from "node:path";

export const UPSTREAM = process.env.TALIA_UPSTREAM;
if (!UPSTREAM) {
  console.error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh first");
  process.exit(2);
}

export const PARITY = path.resolve(import.meta.dirname, "..");
const here = pathToFileURL(`${PARITY}/`).href;
const anchors = ["apps/server", "packages/client-runtime", "apps/web"].map(
  (dir) => pathToFileURL(`${UPSTREAM}/${dir}/src/anchor.ts`).href,
);

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.startsWith("upstream:")) {
      const file = pathToFileURL(`${UPSTREAM}/${specifier.slice("upstream:".length)}`).href;
      return nextResolve(file, context);
    }
    const bare = !/^(\.|\/|node:|file:|data:|upstream:)/.test(specifier);
    if (bare && context.parentURL?.startsWith(here)) {
      let failure;
      for (const parentURL of anchors) {
        try {
          return nextResolve(specifier, { ...context, parentURL });
        } catch (error) {
          failure = error;
        }
      }
      throw failure;
    }
    return nextResolve(specifier, context);
  },
});

/** A CommonJS dependency of upstream's server, such as `ws`. */
export const upstreamRequire = createRequire(`${UPSTREAM}/apps/server/package.json`);

export function upstreamCommit() {
  const pin = fs.readFileSync(path.join(PARITY, "..", "scripts", "upstream-pin.sh"), "utf8");
  return /UPSTREAM_COMMIT="([0-9a-f]+)"/.exec(pin)?.[1] ?? "unknown";
}
