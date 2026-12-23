// Draws the hosts' marks that stand before links, from the web app's own artwork
// (`packages/source-control-*/src/shared/icon.ts`, MIT; Azure DevOps via selfhst/icons, CC BY 4.0),
// as the pictures the app holds. A mark in the text's colour is drawn white: the app paints it.
// Needs `. scripts/upstream-env.sh`, then `node make.mjs`.
import { createRequire } from "node:module";
import { readdirSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const store = join(upstream, "node_modules/.pnpm");
const sharpAt = readdirSync(store).find((name) => name.startsWith("sharp@"));
const sharp = createRequire(join(store, sharpAt, "node_modules/sharp/package.json"))("sharp");

const SIZE = 28;
for (const name of ["github", "cursor-origin", "gitlab", "gitcafe", "tanstack-source", "forgejo", "bitbucket"]) {
  const { icon } = await import(pathToFileURL(join(upstream, `packages/source-control-${name}/src/shared/icon.ts`)));
  const gradients = (icon.gradients ?? []).map((g) =>
    `<linearGradient id="${g.id}" x1="${g.x1}" y1="${g.y1}" x2="${g.x2}" y2="${g.y2}" gradientUnits="userSpaceOnUse"` +
    `${g.transform ? ` gradientTransform="${g.transform}"` : ""}>` +
    g.stops.map((s) => `<stop offset="${s.offset}" stop-color="${s.color}" stop-opacity="${s.opacity ?? 1}"/>`).join("") +
    `</linearGradient>`).join("");
  const paint = (value) => value === undefined ? "none"
    : value === "currentColor" ? "#fff" : typeof value === "string" ? value : `url(#${value.gradient})`;
  const paths = icon.paths.map((p) =>
    `<path d="${p.d}" fill="${paint(p.fill)}"${p.fillRule ? ` fill-rule="${p.fillRule}"` : ""}` +
    `${p.stroke ? ` stroke="${paint(p.stroke)}" stroke-width="${p.strokeWidth}"` : ""}/>`).join("");
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${SIZE}" height="${SIZE}" viewBox="${icon.viewBox}"><defs>${gradients}</defs>${paths}</svg>`;
  await sharp(Buffer.from(svg)).ensureAlpha().png().toFile(join(import.meta.dirname, `${name}.png`));
}
