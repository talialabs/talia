// Upstream's modules, and fakes for the services around the ones under test.
const root = process.env.TALIA_UPSTREAM;
if (!root) throw new Error("TALIA_UPSTREAM is not set; use record.sh");
const { createRequire } = await import("node:module");
const { pathToFileURL } = await import("node:url");
const requireServer = createRequire(`${root}/apps/server/package.json`);
export const dep = (name) => import(pathToFileURL(requireServer.resolve(name)).href);
export const server = (name) => import(`${root}/apps/server/src/${name}.ts`);
export const v2 = (name) => server(`orchestration-v2/${name}`);
export const core = (name) => import(`${root}/packages/provider-core/src/server/${name}.ts`);
export const contracts = await import(`${root}/packages/contracts/src/index.ts`);

/** A service whose methods are the given ones; any other use names itself. */
export const fake = (name, methods) =>
  new Proxy(methods, {
    get(target, key) {
      if (key in target || typeof key === "symbol") return target[key];
      throw new Error(`the oracle has no ${name}.${String(key)}`);
    },
    has: (target, key) => key in target,
  });
