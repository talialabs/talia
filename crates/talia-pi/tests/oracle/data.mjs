// Writes data/capabilities.json, which every session of this driver shows, and
// data/t3-mcp-extension.ts: the extension every Pi of this server loads, as
// upstream writes it to disk. Its words name upstream's product because the
// agent gets upstream's words.
import * as fs from "node:fs";
import { crate, load } from "./upstream.mjs";

const { PiProviderCapabilities } = await load("packages/provider-pi/src/server/capabilities.ts");
fs.writeFileSync(
  `${crate}data/capabilities.json`,
  `${JSON.stringify(PiProviderCapabilities, null, 2)}\n`,
);

const source = await load("packages/provider-pi/src/server/mcpExtensionSource.ts");
fs.writeFileSync(`${crate}data/t3-mcp-extension.ts`, source.PI_T3_MCP_EXTENSION_SOURCE);
process.exit(0);
