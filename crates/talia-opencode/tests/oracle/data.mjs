// Writes data/capabilities.json, which every session of this driver shows.
import * as fs from "node:fs";
import { crate, load } from "./upstream.mjs";

const { OpenCodeProviderCapabilities } = await load(
  "packages/provider-opencode/src/server/capabilities.ts",
);
fs.writeFileSync(
  `${crate}data/capabilities.json`,
  `${JSON.stringify(OpenCodeProviderCapabilities, null, 2)}\n`,
);
