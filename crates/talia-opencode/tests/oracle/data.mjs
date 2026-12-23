// Writes data/capabilities.json, which every session of this driver shows, and
// data/instructions.json: what OpenCode is told of the server's own MCP tools.
// The texts name upstream's product because the agent gets upstream's words.
import * as fs from "node:fs";
import { bare, crate, load } from "./upstream.mjs";

const { OpenCodeProviderCapabilities, OpenCode2ProviderCapabilities } = await load(
  "packages/provider-opencode/src/server/capabilities.ts",
);
for (const [name, capabilities] of [
  ["capabilities", OpenCodeProviderCapabilities],
  ["capabilities2", OpenCode2ProviderCapabilities],
]) {
  fs.writeFileSync(`${crate}data/${name}.json`, `${JSON.stringify(capabilities, null, 2)}\n`);
}

const Shared = await bare("@t3tools/provider-core/server/orchestrationInstructions");
fs.writeFileSync(
  `${crate}data/instructions.json`,
  `${JSON.stringify(
    {
      orchestration: Shared.T3_CODE_ORCHESTRATION_INSTRUCTIONS,
      browser: Shared.T3_CODE_BROWSER_TOOL_INSTRUCTIONS,
      device: Shared.T3_CODE_DEVICE_TOOL_INSTRUCTIONS,
    },
    null,
    2,
  )}\n`,
);
process.exit(0);
