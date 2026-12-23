// Draws A-Z and 0-9 in the bold monospace of this machine, side by side in cells, for the tile of
// two letters that stands for a project on a thread chip (`src/project_mark.rs`).
// Needs `. scripts/upstream-env.sh`, then `node make.mjs`.
import { createRequire } from "node:module";
import { readdirSync } from "node:fs";
import { join } from "node:path";

const store = join(process.env.TALIA_UPSTREAM, "node_modules/.pnpm");
const sharpAt = readdirSync(store).find((name) => name.startsWith("sharp@"));
const sharp = createRequire(join(store, sharpAt, "node_modules/sharp/package.json"))("sharp");

const [WIDTH, HEIGHT] = [9, 28];
const LETTERS = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
const cells = [...LETTERS]
  .map((letter, index) =>
    `<text x="${index * WIDTH + WIDTH / 2}" y="19" text-anchor="middle">${letter}</text>`)
  .join("");
const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${LETTERS.length * WIDTH}" height="${HEIGHT}" ` +
  `fill="#fff" font-family="DejaVu Sans Mono" font-weight="bold" font-size="14">${cells}</svg>`;
await sharp(Buffer.from(svg)).ensureAlpha().png().toFile(join(import.meta.dirname, "letters.png"));
