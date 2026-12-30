// Module resolution for the scripts in this directory. They live outside the
// upstream checkout, so nothing here would otherwise resolve `effect` or the
// upstream workspace packages.
//
//   node --import ./register.mjs <script>.mjs
//
// - A bare specifier imported from this directory resolves as if it had been
//   imported from upstream's `apps/server` or, failing that, from
//   `packages/client-runtime`. Between them they depend on everything the
//   scripts need, and both use the same installed copy of `effect`.
// - `upstream:<path>` resolves to a file in the upstream checkout.
// - `newer:<file>` resolves to a file in `$TALIA_UPSTREAM_NEWER`: a module of a
//   later upstream commit, whose own imports resolve as those of this directory.
//
// Nothing is written to the checkout.
import { registerHooks } from "node:module";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) {
  console.error("TALIA_UPSTREAM is not set; source scripts/upstream-env.sh first");
  process.exit(2);
}

const newer = process.env.TALIA_UPSTREAM_NEWER;
const outside = [new URL("./", import.meta.url).href];
if (newer) outside.push(pathToFileURL(`${newer}/`).href);
const anchors = ["apps/server", "packages/client-runtime"].map(
  (packagePath) => pathToFileURL(`${upstream}/${packagePath}/src/anchor.ts`).href,
);

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.startsWith("upstream:")) {
      const file = pathToFileURL(`${upstream}/${specifier.slice("upstream:".length)}`).href;
      return nextResolve(file, context);
    }
    if (specifier.startsWith("newer:")) {
      return nextResolve(pathToFileURL(`${newer}/${specifier.slice("newer:".length)}`).href, context);
    }
    const bare = !/^(\.|\/|node:|file:|data:)/.test(specifier);
    if (bare && outside.some((at) => context.parentURL?.startsWith(at))) {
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
