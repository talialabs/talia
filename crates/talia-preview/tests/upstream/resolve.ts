// Lets a script of ours import packages as upstream's server resolves them.
import * as nodeModule from "node:module";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

export const upstream = process.env.TALIA_UPSTREAM!;
const from = pathToFileURL(path.join(upstream, "apps/server/src/bin.ts")).href;
const ours = pathToFileURL(path.dirname(new URL(import.meta.url).pathname)).href;

nodeModule.registerHooks({
  resolve(specifier, context, next) {
    const bare = !specifier.startsWith(".") && !specifier.startsWith("/") && !specifier.includes(":");
    return next(specifier, bare && context.parentURL?.startsWith(ours) ? { ...context, parentURL: from } : context);
  },
});

export const load = (file: string) => import(pathToFileURL(path.join(upstream, file)).href);
