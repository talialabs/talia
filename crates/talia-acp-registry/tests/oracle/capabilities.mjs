// Writes data/capabilities.json: `AcpProviderCapabilities`, which every session
// of this driver shows until it has asked its agent. talia-acp-registry embeds it.
import * as fs from "node:fs";
import { crate, load } from "./upstream.mjs";

const { AcpProviderCapabilities } = await load("packages/provider-acp/src/server/capabilities.ts");
fs.writeFileSync(
  `${crate}data/capabilities.json`,
  `${JSON.stringify(AcpProviderCapabilities, null, 2)}\n`,
);
