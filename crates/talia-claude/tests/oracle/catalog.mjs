// Writes data/model-catalog.json: the models upstream ships, as the adapter
// sees them (`BUNDLED_CLAUDE_MODEL_CATALOG`). talia-claude embeds it.
import * as fs from "node:fs";
import { crate, load } from "./upstream.mjs";

const { BUNDLED_CLAUDE_MODEL_CATALOG } = await load(
  "apps/server/src/provider/ClaudeModelCatalog.ts",
);
const models = BUNDLED_CLAUDE_MODEL_CATALOG.models.map(({ model, runtime }) => ({
  slug: model.slug,
  name: model.name,
  aliases: model.aliases ?? [],
  optionDescriptors: model.capabilities?.optionDescriptors ?? [],
  runtime,
}));
fs.writeFileSync(`${crate}data/model-catalog.json`, `${JSON.stringify({ models }, null, 2)}\n`);
