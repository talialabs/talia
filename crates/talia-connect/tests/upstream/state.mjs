// What upstream's schema, by which its apps read a link's state, makes of an answer that has
// talia's own fields too, into expected/state.json. Started by record.sh.
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const requireFrom = createRequire(join(upstream, "packages/client-runtime/package.json"));
const Schema = await import(pathToFileURL(requireFrom.resolve("effect/Schema")).href);
const http = await import(pathToFileURL(join(upstream, "packages/contracts/src/environmentHttp.ts")).href);

const answer = {
  linked: false,
  cloudUserId: null,
  relayUrl: null,
  relayIssuer: null,
  managedTunnelActive: false,
  publishAgentActivity: false,
  holdWebhooksWhileOffline: false,
  linkRevoked: false,
  linkableHere: false,
  connectRight: "press",
  connectCommand: "~/.local/share/talia-app/talia connect",
};
const read = Schema.decodeUnknownSync(http.EnvironmentCloudLinkStateResult)(answer);
const out = new URL("expected/state.json", import.meta.url);
writeFileSync(out, `${JSON.stringify({ answer, read }, null, 2)}\n`);
