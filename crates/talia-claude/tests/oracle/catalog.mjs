// Copies upstream's model manifest into data/model-manifest.json, the one
// talia-claude embeds. What it makes of it is compared with upstream through
// tests/fixtures/manifest.json (manifest.mjs).
import * as fs from "node:fs";
import { crate, upstream } from "./upstream.mjs";

fs.copyFileSync(
  `${upstream}/apps/server/src/provider/model-manifest.json`,
  `${crate}data/model-manifest.json`,
);
