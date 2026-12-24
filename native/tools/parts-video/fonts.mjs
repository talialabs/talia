// The app's own typeface, so that the two sides differ only in what they do: Inter as Rune
// embeds it, from the checkout cargo keeps. Without one the machine's own is taken.
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

function folder() {
  if (process.env.PARTS_FONTS) return process.env.PARTS_FONTS;
  const checkouts = join(homedir(), ".cargo", "git", "checkouts");
  for (const repository of existsSync(checkouts) ? readdirSync(checkouts) : []) {
    if (!repository.startsWith("rune-")) continue;
    for (const revision of readdirSync(join(checkouts, repository))) {
      const assets = join(checkouts, repository, revision, "crates", "rune-text-fonts", "assets");
      if (existsSync(join(assets, "Inter-Regular.ttf"))) return assets;
    }
  }
  return undefined;
}

export function fontFaces() {
  const from = folder();
  if (!from) return "";
  return [["Regular", 400], ["Medium", 500], ["SemiBold", 600]]
    .map(([name, weight]) => {
      const data = readFileSync(join(from, `Inter-${name}.ttf`)).toString("base64");
      return `@font-face{font-family:Inter;font-weight:${weight};src:url(data:font/ttf;base64,${data})}`;
    })
    .join("");
}
