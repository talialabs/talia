// Records what upstream makes of the manifest it ships for the drivers: how it
// rates a version of a program (`providerCompatibility.ts`) and which of the
// models that an agent lists itself are old or the default
// (`ModelCatalog.ts`), into tests/fixtures/ratings.json.
import * as fs from "node:fs";
import { bare, crate, load } from "./upstream.mjs";

const semver = await load("packages/shared/src/semver.ts");
const policies = await load("apps/server/src/provider/providerCompatibility.ts");
const ModelManifest = await load("apps/server/src/provider/ModelManifest.ts");
const ModelCatalog = await load("packages/provider-core/src/server/ModelCatalog.ts");
const config = await load("apps/server/src/provider/acp/AntigravityConfig.ts");
const shared = await load("packages/shared/src/model.ts");

const bundled = ModelManifest.BUNDLED_MODEL_MANIFEST;
const NOW = Date.parse("2027-01-03T00:00:00Z");

const versions = [
  "0", "0.0.12", "0.0.13", "0.84.2", "0.84.3", "0.148.9", "0.149.0", "0.155.0", "0.156.0",
  "0.177.3", "1.0.0", "1.1.1", "1.3.0", "1.4.1", "1.4.2", "1.4.5", "1.5.0", "1.5.1", "1.5.22",
  "1.14.18", "1.14.19", "2.0.0", "2.0.17", "2.0.18", "2.1.110", "2.1.111", "2.1.279",
  "2.1.280", "2.26.0", "2.27.0", "3.0.0", "2026.05.08", "2026.05.09", "2026.05.09-abc123",
  "2026.05.08-abc123", "1.5.1-rc.1", "v1.5.1", "agy_acp_server_1.5.1", "agy_acp_server_1.0.0",
  "1.4.2-R1.2", "1.4.1-R3", "0.0.13-dev", "2.0.18+build", "nightly", "", "1.2", null,
];
const drivers = [
  "codex", "claudeAgent", "cursor", "opencode", "antigravity", "kiro", "pi", "muse", "fx", "grok",
];
const ratings = drivers.map((driver) => ({
  driver,
  advisories: versions.map(
    (version) => ModelManifest.providerCompatibility(bundled, driver, version) ?? null,
  ),
}));

const ranges = [
  ">=1.2", "> 1.2.0", "<= 2", "<2.0.0", "=1.4.5 || =1.4.1", "1.4.5", "^1.2.3", "^0.2.3",
  "^0.0.3", "^0", "^0.0", "^1", ">=1.5.1 <2", ">= 1.5.1   <2", "latest", "", "1.2.x",
];
const ranged = [
  "0.0.3", "0.0.4", "0.2.3", "0.2.9", "0.3.0", "1.2", "1.2.3", "1.4.1", "1.4.5", "1.5.1", "2",
  "2.0.0", "v1.2.3", " 1.2.3 ", "1.2.3-rc.1", "1.2.3+b.1", "1.2.3.4", "x",
];
const within = ranges.map((range) => ({
  range,
  satisfied: ranged.filter((version) => semver.satisfiesSemverRange(version, range)),
}));

const snapshot = (driver, version, more = {}) => ({
  driver,
  version,
  enabled: true,
  installed: true,
  ...more,
});
const behind = (latestVersion, updateCommand) => ({
  versionAdvisory: { latestVersion, updateCommand },
});
const applied = [
  snapshot("codex", "0.148.0"),
  snapshot("codex", "0.148.0", behind("0.177.3", "brew upgrade codex")),
  snapshot("codex", "0.148.0", behind("0.150.0", "brew upgrade codex")),
  snapshot("codex", "0.150.0", behind("0.150.0", "npm install -g @openai/codex@latest")),
  snapshot("codex", "0.156.0", behind("0.150.0", "brew upgrade codex")),
  snapshot("codex", "0.156.0", behind("", null)),
  snapshot("claudeAgent", null, behind(null, null)),
  snapshot("codex", "0.148.0", { enabled: false, compatibilityAdvisory: { status: "broken" } }),
  snapshot("codex", "0.148.0", { installed: false, compatibilityAdvisory: { status: "broken" } }),
  snapshot("grok", "1.0.0", { compatibilityAdvisory: { status: "broken" } }),
].map((before) => ({
  before,
  after: policies.applyProviderCompatibility(before, bundled.compatibility, bundled.compatibility),
}));

const model = (slug, more = {}) => ({ slug, name: slug, isCustom: false, ...more });
const lists = {
  codex: [
    [],
    [model("gpt-5.5", { isDefault: true, aliases: ["a"] }), model("gpt-6.3-astra")],
    [model("openai.gpt-6.3-astra"), model("gpt-6-luna", { isDefault: true, aliases: ["b"] })],
    [model("gpt-5.5", { isDefault: true }), model("gpt-6.3-astra", { isCustom: true })],
    [model("unknown", { isLegacy: true }), model("gpt-6-sol", { isCustom: true, isLegacy: true })],
  ],
  antigravity: [
    [model("antigravity-default", { isDefault: true }), model("gemini-3.8-flash")],
    [model("gemini-3.8-flash-high"), model("gemini-3.8-flash", { isDefault: true })],
    [model("gemini-3.7-flash"), model("gemini-3.1-pro-low", { isDefault: true })],
    [model("gemini-pro-agent", { isDefault: true }), model("gemini-4-argon")],
  ],
};
const classified = Object.entries(lists).flatMap(([driver, drafts]) => {
  const catalog = ModelManifest.resolveProviderCatalog(bundled, driver, NOW);
  return drafts.map((models) => {
    const listed = models.map((entry) => entry.slug);
    const family =
      driver === "codex"
        ? shared.codexModelFamily
        : (slug) =>
            listed.includes(slug) ? slug : (config.legacyAntigravityFamily(listed, slug) ?? slug);
    const after = ModelCatalog.applyModelCatalog({ models }, catalog, { family }).models;
    return { driver, before: models, after };
  });
});

fs.writeFileSync(
  `${crate}tests/fixtures/ratings.json`,
  `${JSON.stringify({ now: NOW, versions, ratings, ranged, within, applied, classified })}\n`,
);
