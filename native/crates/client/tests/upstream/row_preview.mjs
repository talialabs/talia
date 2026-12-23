// Writes expected/row_preview.json: the sample threads of the web app's layout editor
// (`threadRowPreviewThreads.ts`), the fixed ones and mixes of many seeds. Needs
// `. scripts/upstream-env.sh`, then `node row_preview.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source, withPackages } from "./web.mjs";

await withPackages(async (dir) => {
  const path = "packages/client-runtime/src/threadRowPreviewThreads.ts";
  const file = join(dir, "packages/client-runtime/src/previewForTalia.ts");
  writeFileSync(file, `${source(path)}\nexport { EXAMPLES, STAGE, TITLES, randomSpecs };\n`);
  const web = await import(pathToFileURL(file));
  const seeds = [...Array.from({ length: 40 }, (_, seed) => seed), 2 ** 31, 2 ** 32 - 1];
  const mixes = seeds.map((seed) => [seed, web.randomSpecs(web.seededPreviewRandom(seed))]);
  const lines = mixes.map((mix) => JSON.stringify(mix)).join(",\n");
  const fixed = `"stage":${JSON.stringify(web.STAGE)},\n"examples":${JSON.stringify(web.EXAMPLES)}`;
  // talia's own name where the web app's sample branches have its.
  const text = `{${fixed},\n"mixes":[\n${lines}\n]}\n`.replaceAll('"t3/', '"talia/');
  writeFileSync(new URL("expected/row_preview.json", import.meta.url), text);
});
