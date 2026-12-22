// Writes data/capabilities.json (`MuseProviderCapabilities`) and
// data/browser.md (the words about the browser a turn starts with).
import { writeFileSync } from "node:fs";
import { load, muse } from "./upstream.mjs";

const { T3_CODE_BROWSER_TOOL_INSTRUCTIONS } = await load(
  "provider-core/src/server/orchestrationInstructions.ts",
);
writeFileSync(
  new URL("../../data/browser.md", import.meta.url),
  `${T3_CODE_BROWSER_TOOL_INSTRUCTIONS.trim()}\n`,
);

const { MuseProviderCapabilities } = await muse("capabilities.ts");
writeFileSync(
  new URL("../../data/capabilities.json", import.meta.url),
  `${JSON.stringify(MuseProviderCapabilities, null, 2)}\n`,
);
