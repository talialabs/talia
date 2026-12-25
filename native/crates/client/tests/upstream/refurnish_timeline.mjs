// The code of the `refurnish` fork that makes rows of a conversation, bundled to run here.
import { existsSync, mkdirSync, readdirSync, symlinkSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { BUILT, unpack, withPackages } from "./refurnish.mjs";

const esbuildAt = readdirSync(join(BUILT, "node_modules/.pnpm")).find((name) => name.startsWith("esbuild@"));
const esbuild = createRequire(import.meta.url)(join(BUILT, "node_modules/.pnpm", esbuildAt, "node_modules/esbuild"));

/** Calls `use` with what the fork's `session-logic` and `MessagesTimeline.logic` export. */
export const withTimeline = (use) =>
  withPackages(async (dir) => {
    unpack(dir, "apps/web/src");
    const installed = join(BUILT, "apps/web/node_modules");
    const modules = join(dir, "apps/web/node_modules");
    mkdirSync(modules, { recursive: true });
    for (const name of readdirSync(installed)) {
      if (name !== "@t3tools") symlinkSync(join(installed, name), join(modules, name));
    }
    if (!existsSync(join(modules, "@t3tools"))) symlinkSync(join(dir, "node_modules/@t3tools"), join(modules, "@t3tools"));
    const entry = join(dir, "apps/web/entry.ts");
    writeFileSync(
      entry,
      [
        `export * from "./src/session-logic";`,
        `export * from "./src/components/chat/MessagesTimeline.logic";`,
        `export * as DateTime from "effect/DateTime";`,
        `export { initializeGT } from "gt-react";`,
        `export { summarizeToolGroup, toolGroupAction } from "@t3tools/client-runtime/work-log/presentation";`,
        `export { commandProgramName } from "../../packages/client-runtime/src/work-log/commandLabel";`,
      ].join("\n"),
    );
    const out = join(dir, "apps/web/bundle.mjs");
    // Drawing code the logic files pull in without using it here.
    const stubbed = {
      name: "stubs",
      setup(build) {
        build.onResolve({ filter: /^@pierre\// }, (args) => ({ path: args.path, namespace: "stub" }));
        build.onLoad({ filter: /.*/, namespace: "stub" }, () => ({
          contents: "module.exports = new Proxy({}, { get: () => () => ({}) });",
        }));
      },
    };
    await esbuild.build({
      plugins: [stubbed],
      entryPoints: [entry],
      bundle: true,
      format: "esm",
      platform: "node",
      outfile: out,
      alias: { "~": join(dir, "apps/web/src") },
      jsx: "automatic",
      loader: { ".css": "empty", ".svg": "text", ".png": "empty", ".wasm": "empty" },
      define: { "import.meta.env": "{}" },
      banner: { js: 'import { createRequire } from "node:module"; const require = createRequire(import.meta.url);' },
      logLevel: "error",
    });
    const code = await import(out);
    code.initializeGT({ defaultLocale: "en", locales: ["en"] });
    await use(code);
  });
