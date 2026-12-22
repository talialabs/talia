// Writes data/capabilities.json: `AntigravityProviderCapabilities`, which every
// session of this driver shows. talia-antigravity embeds it.
import * as fs from "node:fs";
import { crate, load } from "./upstream.mjs";

const { AntigravityProviderCapabilities } = await load(
  "apps/server/src/provider/acp/AntigravityConfig.ts",
);
fs.writeFileSync(
  `${crate}data/capabilities.json`,
  `${JSON.stringify(AntigravityProviderCapabilities, null, 2)}\n`,
);
