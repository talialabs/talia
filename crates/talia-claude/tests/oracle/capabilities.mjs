// Writes data/capabilities.json: `ClaudeProviderCapabilities`, which every
// session of this driver shows. talia-claude embeds it.
import * as fs from "node:fs";
import { adapters, crate, load } from "./upstream.mjs";

const { ClaudeProviderCapabilities } = await load(`${adapters}/ClaudeAdapterSupport.ts`);
fs.writeFileSync(
  `${crate}data/capabilities.json`,
  `${JSON.stringify(ClaudeProviderCapabilities, null, 2)}\n`,
);
