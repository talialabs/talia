// Writes expected/connect_switch.json: what the web app's own code makes of a machine's link state,
// the sentences of its row, and the bodies of its requests as upstream's schemas write them.
// Needs `. scripts/upstream-env.sh`, then `node connect_switch.mjs`.
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const file = (path) => import(pathToFileURL(join(upstream, path)).href);
const source = (path) => readFileSync(join(upstream, path), "utf8");
const runtime = createRequire(join(upstream, "packages/client-runtime/package.json"));
const pack = (name) => import(pathToFileURL(runtime.resolve(name)).href);

await file("packages/shared/src/testing/i18n.ts");
const Schema = await pack("effect/Schema");
const relay = await file("packages/contracts/src/relay.ts");
const http = await file("packages/contracts/src/environmentHttp.ts");
const connect = await file("apps/web/src/cloud/t3ConnectState.ts");

const checkedAt = "2026-12-26T10:00:00.000Z";
const reachable = (readyConnections, protocol) => ({ status: "reachable", checkedAt, readyConnections, protocol });
const LOOKS = [
  undefined,
  reachable(4, "quic"),
  reachable(1, "http2"),
  reachable(0, null),
  reachable(null, "quic"),
  reachable(null, null),
];
const states = [];
for (const linked of [false, true])
  for (const managedTunnelActive of [undefined, false, true])
    for (const linkRevoked of [undefined, false, true])
      for (const linkableHere of [undefined, false, true]) {
        const state = {
          linked,
          cloudUserId: linked ? "user_1" : null,
          relayUrl: linked ? "https://relay.example.org" : null,
          relayIssuer: null,
          publishAgentActivity: linked,
          ...(managedTunnelActive === undefined ? {} : { managedTunnelActive }),
          ...(linkRevoked === undefined ? {} : { linkRevoked }),
          ...(linkableHere === undefined ? {} : { linkableHere }),
        };
        const wants = { managedTunnel: true, publish: state.publishAgentActivity };
        const turnOn = connect.resolveT3ConnectTurnOn({
          linkableHere: linkableHere ?? true,
          cloudConfigured: true,
          canReadRelay: true,
          canWriteRelay: true,
          connectDenial: undefined,
        });
        states.push({
          state: Schema.encodeSync(http.EnvironmentCloudLinkStateResult)(state),
          on: connect.isManagedTunnelActive(state, undefined),
          links: connect.cloudChangeReplacesLink(state, undefined, wants),
          here: turnOn.kind === "here",
        });
      }
const looks = LOOKS.filter(Boolean).map((look) => ({ look, line: http.formatConnectReachable(look) }));

// Every sentence of the row, as it stands in the source.
const rows = source("apps/web/src/components/settings/SavedEnvironmentRows.tsx");
const start = rows.indexOf("function ConfiguredCloudLinkRow(");
const end = rows.indexOf("function EmptyRemoteEnvironments(");
if (start < 0 || end < start) throw new Error("the row is elsewhere");
const sentences = [...rows.slice(start, end).matchAll(/gt`((?:\\.|[^`\\])*)`/g)].map((found) =>
  found[1].replaceAll("\\`", "`"),
);

const link = {
  ok: true,
  cloudUserId: "user_1",
  environmentId: "environment-1",
  endpoint: {
    httpBaseUrl: "https://machine.example.org/",
    wsBaseUrl: "wss://machine.example.org/",
    providerKind: "cloudflare_tunnel",
  },
  endpointRuntime: {
    providerKind: "cloudflare_tunnel",
    connectorToken: "made-up",
    tunnelId: "tunnel-1",
    tunnelName: "a-tunnel",
  },
  relayIssuer: "https://relay.example.org",
  environmentCredential: "made-up too",
  cloudMintPublicKey: "a key",
};
// As `linkEnvironmentToCloud` fills them, through the schema that the other side reads them with.
const relayUrl = "https://relay.example.org";
const httpBaseUrl = "http://192.0.2.7:3773/";
const wants = { notificationsEnabled: true, liveActivitiesEnabled: true, managedTunnelsEnabled: true };
const through = (schema, value) => Schema.encodeSync(schema)(Schema.decodeUnknownSync(schema)(value));
const bodies = [
  through(relay.RelayEnvironmentLinkChallengeRequest, wants),
  through(relay.RelayLinkProofRequest, {
    challenge: "challenge-1",
    relayIssuer: relayUrl,
    endpoint: {
      httpBaseUrl,
      wsBaseUrl: httpBaseUrl.replace(/^http/, "ws"),
      providerKind: "cloudflare_tunnel",
    },
    origin: { localHttpHost: "127.0.0.1", localHttpPort: Number(new URL(httpBaseUrl).port) },
  }),
  through(relay.RelayEnvironmentLinkRequest, { proof: "proof-1", ...wants }),
  through(relay.RelayEnvironmentConfigRequest, {
    relayUrl,
    relayIssuer: link.relayIssuer,
    cloudUserId: link.cloudUserId,
    environmentCredential: link.environmentCredential,
    cloudMintPublicKey: link.cloudMintPublicKey,
    endpointRuntime: link.endpointRuntime,
  }),
  through(http.EnvironmentCloudPreferencesRequest, {
    publishAgentActivity: false,
    holdWebhooksWhileOffline: true,
  }),
];
Schema.decodeUnknownSync(relay.RelayEnvironmentLinkResponse)(link);

writeFileSync(
  new URL("expected/connect_switch.json", import.meta.url),
  `${JSON.stringify({ states, looks, sentences, link, bodies }, null, 1)}\n`,
);
