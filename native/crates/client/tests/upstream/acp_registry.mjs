// Writes expected/acp_registry.json: what the web app's "Add provider" makes of the ACP Registry
// (`AcpRegistrySearchStep`, `AddProviderInstanceDialog`): what a search sends, which agents it
// lists and which are added already, and the id and configuration of a prepared one. Run from the
// web app's own code. Needs `. scripts/upstream-env.sh`, then `node acp_registry.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source, withPackages } from "./web.mjs";

const DIALOG = source("apps/web/src/components/settings/AddProviderInstanceDialog.tsx");
const LOGIC = source("apps/web/src/components/settings/AddProviderInstanceDialog.logic.ts");
const STEP = source("apps/web/src/components/settings/AcpRegistrySearchStep.tsx");
const ENTRIES = source("apps/web/src/providerInstances.ts");
const SIGN = source("apps/web/src/components/chat/ProviderInstanceIcon.tsx");

/** The source from `from` up to `to`, which must both be there. */
function between(text, from, to) {
  const start = text.indexOf(from);
  const end = text.indexOf(to, start + from.length);
  if (start < 0 || end < 0) throw new Error(`not in the web app: ${from} … ${to}`);
  return text.slice(start, end);
}

const PROGRAM = `
import { providerClients } from "@t3tools/client-runtime/provider-clients";
import { deriveAvailableInstanceId, deriveInstanceId } from "@t3tools/client-runtime/provider-instance-ids";
import {
  ACP_REGISTRY_MAX_AGENTS,
  officialAcpRegistryIconUrlForAgentId,
  resolveOfficialAcpRegistryIconUrl,
} from "@t3tools/contracts";

${between(STEP, "const FIRST_CLASS_REGISTRY_AGENT_IDS", "function applyAcpRegistryPrepareResult")}
${between(STEP, "function applyAcpRegistryPrepareResult", "/**\n * Registry search")}
${between(LOGIC, "export function isConfiguredAcpRegistryAgent", "export function resolveWizardNavigation")}
${between(ENTRIES, "function applyProviderInstanceBranding", "/** Picker order")}
${between(SIGN, "function resolveProviderInstanceAcpRegistryIconUrl", "export const ProviderInstanceIcon")}
export const listed = (agent) =>
  resolveProviderInstanceAcpRegistryIconUrl({
    driverKind: "acpRegistry",
    agentId: agent.id,
    iconUrl: agent.icon ?? undefined,
  });
export const sign = (snapshot, settings) => {
  const driverKind = snapshot.driver;
  const entry = applyProviderInstanceBranding(
    {
      instanceId: snapshot.instanceId,
      driverKind,
      ${between(ENTRIES, '...(driverKind === "acpRegistry" && snapshot.iconUrl', "continuationGroupKey:")}
    },
    settings,
  );
  return resolveProviderInstanceAcpRegistryIconUrl({
    driverKind,
    agentId: entry.acpRegistryAgentId,
    iconUrl: entry.acpRegistryIconUrl,
  });
};

export { applyAcpRegistryPrepareResult as apply };
export const own = [...FIRST_CLASS_REGISTRY_AGENT_IDS];
export const search = (submittedQuery) =>
  ${between(STEP, "submittedQuery\n            ? {", ",\n        })\n      : null")};
export const prepared = (agent, existingIds) => {
  const nextLabel = agent.name;
  const ACP_REGISTRY_DRIVER_KIND = "acpRegistry";
  ${between(DIALOG, "const registryIconUrl =", "setSelectedAcp(agent)")}
  return { id: nextInstanceId, config: { ${between(DIALOG, "agentId: agent.id,", "\n      },\n    }));")} } };
};
`;

const CDN = "https://cdn.agentclientprotocol.com";
const agent = (id, name, icon = null) => ({ id, name, version: "1.0.0", distribution: "npx", icon });
const AGENTS = [
  agent("goose", "Goose", `${CDN}/registry/v1/latest/goose.svg`),
  agent("auggie", "  Auggie CLI (beta)  "),
  agent("elsewhere", "Elsewhere", "https://example.com/a.svg"),
  agent("plain-http", "Plain", "http://cdn.agentclientprotocol.com/a.svg"),
  agent("look-alike", "Look alike", `${CDN}.example.com/a.svg`),
  agent("with-port", "Port", `${CDN}:8443/a.svg`),
  agent("with-user", "User", "https://someone@cdn.agentclientprotocol.com/a.svg"),
  agent("upper", "Upper", "HTTPS://CDN.AgentClientProtocol.com:443/a.svg"),
  agent("no-letters", "—"),
  agent("long", "A very long name of an agent that goes on past the length an id is cut to"),
  agent("mine", "Mine"),
];
const TAKEN = [[], ["acpRegistry_goose", "acpRegistry_mine", "acpRegistry_mine_2"]];
const INSTANCES = {
  a: { driver: "acpRegistry", config: { agentId: "goose", distribution: "auto" } },
  b: { driver: "acpRegistry", config: { agentId: "local-one", source: "local" } },
  c: { driver: "codex", config: { agentId: "auggie" } },
  d: { driver: "acpRegistry" },
  e: { driver: "acpRegistry", config: { agentId: "mine", source: "registry" } },
};
const QUERIES = ["", "goose", "two words"];
const snapshot = (driver, iconUrl) => ({ instanceId: "one", driver, ...(iconUrl && { iconUrl }) });
const own = (config) => ({ providerInstances: { one: { driver: "acpRegistry", ...(config && { config }) } } });
const ICON = `${CDN}/registry/v1/latest/goose.svg`;
const SIGNS = [
  [snapshot("acpRegistry", ICON), { providerInstances: {} }],
  [snapshot("acpRegistry"), { providerInstances: {} }],
  [snapshot("codex", ICON), own({ agentId: "goose" })],
  [snapshot("acpRegistry", ICON), own()],
  [snapshot("acpRegistry"), own({ agentId: " goose " })],
  [snapshot("acpRegistry"), own({ agentId: "Goose" })],
  [snapshot("acpRegistry"), own({ agentId: ".goose" })],
  [snapshot("acpRegistry"), own({ agentId: "a/../b" })],
  [snapshot("acpRegistry"), own({ agentId: "g.o_o-s3" })],
  [snapshot("acpRegistry", ICON), own({ agentId: "goose", source: "local" })],
  [snapshot("acpRegistry", ICON), own({ registryIconUrl: ` ${CDN}/own.svg ` })],
  [snapshot("acpRegistry", ICON), own({ registryIconUrl: "  " })],
  [snapshot("acpRegistry", ICON), own({ agentId: "auggie", registryIconUrl: "https://example.com/a.svg" })],
  [snapshot("acpRegistry", "https://example.com/a.svg"), own({ agentId: "auggie" })],
  [snapshot("acpRegistry", "http://cdn.agentclientprotocol.com/a.svg"), own({})],
  [snapshot("acpRegistry"), own({ agentId: 7, registryIconUrl: 7 })],
];
const PREPARED = { agentId: "goose-renamed", version: "2.0.0", distribution: "binary", prepared: true };

await withPackages(async (dir) => {
  const at = join(dir, "packages/client-runtime");
  writeFileSync(join(at, "web_acp_registry.ts"), PROGRAM);
  const web = await import(pathToFileURL(join(at, "web_acp_registry.ts")).href);
  const out = {
    own: web.own,
    searches: QUERIES.map((query) => ({ query, payload: web.search(query) })),
    instances: INSTANCES,
    added: ["goose", "local-one", "auggie", "mine", "none"].map((id) => ({
      id,
      added: web.isConfiguredAcpRegistryAgent(INSTANCES, id),
    })),
    prepared: AGENTS.flatMap((one) =>
      TAKEN.map((taken) => ({ agent: one, taken, ...web.prepared(one, new Set(taken)) })),
    ),
    applied: { agent: AGENTS[0], answer: PREPARED, agentAfter: web.apply(AGENTS[0], PREPARED) },
    icons: SIGNS.map(([one, settings]) => ({ snapshot: one, settings, url: web.sign(one, settings) })),
    listed: AGENTS.map((one) => ({ id: one.id, icon: one.icon, url: web.listed(one) })),
  };
  writeFileSync(new URL("expected/acp_registry.json", import.meta.url), `${JSON.stringify(out, null, 1)}\n`);
});
