// Writes expected/media-reference.json: what of a picture's file the web app's menu copies, for
// invented cases, from its own `mediaReference.ts` and `mediaActions.ts`.
// Needs `. scripts/upstream-env.sh`, then `node media_reference.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
  });
const store = join(process.env.TALIA_UPSTREAM, "node_modules/.pnpm");
const found = readdirSync(store).find((name) => /^typescript@6\./.test(name));
const ts = createRequire(import.meta.url)(join(store, found, "node_modules/typescript"));

const load = (path, imports) => {
  const code = ts.transpileModule(read(path), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const module = { exports: {} };
  new Function("require", "module", "exports", code)(
    (name) => imports[name] ?? {},
    module,
    module.exports,
  );
  return module.exports;
};

const paths = load("packages/shared/src/path.ts", {});
const imports = { "@t3tools/shared/path": paths };
const { mediaFileReference } = load("packages/client-runtime/src/mediaReference.ts", imports);
const { formatFilePathForClipboard } = load("packages/client-runtime/src/mediaActions.ts", imports);

const CWD = "/home/keeper/lighthouse";
const cases = [
  [`${CWD}/shots/lamp.png`, CWD],
  [`${CWD}/./shots/../lamp.png`, `${CWD}/`],
  [`${CWD}/../harbour.png`, CWD],
  [CWD, CWD],
  ["/home/keeper/lighthouse-old/lamp.png", CWD],
  ["/srv/lamp.png", CWD],
  ["/srv/lamp.png", null],
  ["~/lamp.png", CWD],
  ["C:/Keeper/Lighthouse/shots/lamp.png", "c:\\keeper\\lighthouse"],
  ["C:/Keeper/lamp.png", CWD],
  ["//tower/share/log/lamp.png", "//Tower/share/log"],
].map(([path, root]) => ({
  path,
  root,
  relative: mediaFileReference(path, root).relativePath ?? null,
  copied: formatFilePathForClipboard(path),
}));

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/media-reference.json", import.meta.url),
  `${JSON.stringify(cases, null, 2)}\n`,
);
