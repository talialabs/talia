// Writes data/model-catalog.json: the models upstream ships, as the adapter
// sees them (`BUNDLED_CLAUDE_MODEL_CATALOG`). talia-claude embeds it.
import * as fs from "node:fs";
import { crate, load } from "./upstream.mjs";

const { BUNDLED_CLAUDE_MODEL_CATALOG } = await load(
  "apps/server/src/provider/ClaudeModelCatalog.ts",
);
const { BUNDLED_MODEL_MANIFEST } = await load("apps/server/src/provider/ModelManifest.ts");
const released = new Map(
  BUNDLED_MODEL_MANIFEST.providers.claudeAgent.models.map((m) => [m.slug, m.releasedAt]),
);
// The badge is left out: it depends on the date, so talia works it out from
// `releasedAt` when it lists the models.
const models = BUNDLED_CLAUDE_MODEL_CATALOG.models.map(({ model, runtime, compatibility }) => ({
  slug: model.slug,
  name: model.name,
  shortName: model.shortName,
  subProvider: model.subProvider,
  aliases: model.aliases ?? [],
  isDefault: model.isDefault,
  isLegacy: model.isLegacy,
  releasedAt: released.get(model.slug),
  minVersion: compatibility.minVersion,
  maxVersionExclusive: compatibility.maxVersionExclusive,
  optionDescriptors: model.capabilities?.optionDescriptors ?? [],
  runtime,
}));
fs.writeFileSync(`${crate}data/model-catalog.json`, `${JSON.stringify({ models }, null, 2)}\n`);
