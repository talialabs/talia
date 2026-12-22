// Runs upstream's own provider status cache over invented entries and records what
// an instance shows after a restart:
//   . scripts/upstream-env.sh
//   node crates/talia-providers/tests/oracle/status-cache.mjs
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const server = path.join(process.env.TALIA_UPSTREAM, "apps/server");
const cache = await import(
  pathToFileURL(path.join(server, "src/provider/providerStatusCache.ts")).href
);

const at = (hour) => `2026-12-22T${hour}:00:00.000Z`;
const model = (slug, over = {}) => ({ slug, name: slug, isCustom: false, capabilities: null, ...over });
const fresh = (over = {}) => ({
  instanceId: "claudeAgent",
  driver: "claudeAgent",
  enabled: true,
  installed: false,
  version: null,
  status: "warning",
  auth: { status: "unknown" },
  checkedAt: at("10"),
  message: "Checking availability…",
  models: [model("opus"), model("mine", { isCustom: true })],
  slashCommands: [],
  skills: [],
  ...over,
});
const found = (over = {}) => ({
  ...fresh(),
  installed: true,
  version: "2.1.0",
  status: "ready",
  auth: { status: "authenticated", type: "max", label: "Claude Max" },
  checkedAt: at("08"),
  message: undefined,
  models: [model("opus", { name: "Old name" }), model("sonnet"), model("gone", { isCustom: true })],
  slashCommands: [{ name: "compact" }],
  skills: [{ name: "review", path: "/skills/review", enabled: true }],
  ...over,
});
const shared = { status: "authenticated", subscriptionSharing: true };

const cases = {
  "what a check found": [found(), fresh()],
  "what a check said": [found({ status: "error", message: "It did not answer." }), fresh()],
  "another instance": [found({ instanceId: "claude_work" }), fresh()],
  "another driver": [found({ driver: "codex" }), fresh()],
  "an instance that is off now": [found(), fresh({ enabled: false })],
  "an instance that was off": [found({ enabled: false }), fresh()],
  "another kind of sign-in": [found(), fresh({ auth: shared })],
  "a shared subscription has no audio": [
    found({ auth: shared, models: [model("loud", { supportsAudioInput: true })] }),
    fresh({ auth: shared, models: [model("opus", { supportsAudioInput: true })] }),
  ],
};
// What upstream's JSON keeps of an object.
const plain = (value) => JSON.parse(JSON.stringify(value));
const shown = Object.entries(cases).map(([name, [cachedProvider, fallbackProvider]]) => ({
  name,
  cached: plain(cachedProvider),
  fresh: plain(fallbackProvider),
  shown: plain(cache.hydrateCachedProvider({ cachedProvider, fallbackProvider })),
}));

fs.writeFileSync(
  path.join(here, "../fixtures/status-cache.json"),
  `${JSON.stringify({ shown }, null, 1)}\n`,
);
