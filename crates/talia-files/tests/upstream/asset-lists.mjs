// Writes expected/asset-lists.json: how upstream classes many file names for
// its asset URLs — `isWorkspacePreviewEntryPath`, audio or video,
// `isPreviewDependencyPath`, and `hostPreviewMimeTypeFromExtension` of the
// extension. Run under upstream's Node with TALIA_UPSTREAM set.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import * as NodePath from "node:path";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
const shared = join(upstream, "packages/shared/src");
const preview = await import(pathToFileURL(join(shared, "filePreview.ts")).href);

// `isPreviewDependencyPath` is not exported: its list and itself are read from
// the module and run on their own.
const source = readFileSync(join(upstream, "apps/server/src/assets/AssetAccess.ts"), "utf8");
const list = source.slice(
  source.indexOf("const PREVIEW_ASSET_EXTENSIONS"),
  source.indexOf("const isPreviewDependencyPath"),
);
const literals = [...list.matchAll(/"(\.[a-z0-9]+)"/g)].map((found) => found[1]);
const dependencies = new Set([...preview.WORKSPACE_BROWSER_PREVIEW_EXTENSIONS, ...literals]);
const body = source.slice(
  source.indexOf("const isPreviewDependencyPath"),
  source.indexOf("const AssetClaimsSchema"),
);
if (!body.includes('startsWith(".")') || !body.includes("PREVIEW_ASSET_EXTENSIONS.has")) {
  throw new Error("isPreviewDependencyPath changed");
}
const isDependency = (path) =>
  path.length > 0 &&
  !path.includes("\0") &&
  !path.split(/[\\/]/).some((segment) => segment.startsWith(".")) &&
  dependencies.has(NodePath.posix.extname(path).toLowerCase());

const extensions = new Set();
for (const file of ["mediaPreview.ts", "filePreview.ts", "video.ts", "image.ts"]) {
  const text = readFileSync(join(shared, file), "utf8");
  for (const [, extension] of text.matchAll(/"\.?([a-z0-9-]{1,12})"/g)) extensions.add(extension);
}
for (const extension of literals) extensions.add(extension.slice(1));
for (const extension of ["exe", "rs", "ts", "md", "txt", "css", "map", "json", "pem", "key"]) {
  extensions.add(extension);
}
const names = ["", "a", "a.", ".png", "a.png/", "a/.b/c.png", "a\\.b\\c.png", "..png", "a.tar.gz"];
for (const extension of [...extensions].sort()) {
  names.push(
    `a.${extension}`,
    `dir/B.${extension.toUpperCase()}`,
    `a${extension}`,
    `.${extension}`,
    `.hidden/a.${extension}`,
  );
}
const rows = names.map((name) => [
  name,
  preview.isWorkspacePreviewEntryPath(name),
  preview.isWorkspaceAudioPreviewPath(name) || preview.isWorkspaceVideoPreviewPath(name),
  isDependency(name),
  preview.hostPreviewMimeTypeFromExtension(NodePath.posix.extname(name)),
]);
mkdirSync(join(here, "expected"), { recursive: true });
writeFileSync(
  join(here, "expected/asset-lists.json"),
  `[\n${rows.map((row) => JSON.stringify(row)).join(",\n")}\n]\n`,
);
console.log(`asset-lists: ${rows.length} names`);
