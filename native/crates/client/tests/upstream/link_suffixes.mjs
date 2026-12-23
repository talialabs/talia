// The web app's folders that tell files of one name apart, for `parent_suffixes` in
// `src/file_link.rs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { withPackages } from "./web.mjs";

const SETS = [
  ["/work/app/src/signal.rs", "/work/app/old/signal.rs"],
  ["/work/app/src/signal.rs", "/work/app/src/signal.rs", "/work/app/src/horn.rs"],
  ["/work/app/a/x/mod.rs", "/work/app/b/x/mod.rs", "/work/app/b/y/mod.rs"],
  ["/work/app/a/b/c.ts", "/other/app/a/b/c.ts"],
  ["/a.ts", "/work/a.ts"],
  ["/work/index.ts", "/work/app/index.ts"],
  ["a.md", "docs/a.md"],
  ["~/notes/todo.md", "/work/notes/todo.md"],
  ["C:/work/a.ts", "D:/work/a.ts"],
];

await withPackages(async (dir) => {
  const at = join(dir, "packages/shared/src/fileLinks.ts");
  const web = await import(pathToFileURL(at).href);
  const lines = SETS.map((paths) => {
    const suffixes = Object.fromEntries(web.buildFileLinkParentSuffixByPath(paths));
    return `  ${JSON.stringify({ paths, suffixes })}`;
  });
  writeFileSync(new URL("expected/link_suffixes.json", import.meta.url), `[\n${lines.join(",\n")}\n]\n`);
});
