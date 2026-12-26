// Asks upstream's own code which requests on a webhook the account service
// vouches for, and where the service takes a machine's webhooks. Writes
// expected/hooks.json, which tests/it/hooks.rs compares with. Started by
// record.sh; nothing is written inside the upstream checkout.

import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
const importFile = (relative) => import(pathToFileURL(NodePath.join(upstream, relative)).href);
const requireFromServer = createRequire(NodePath.join(upstream, "apps/server/package.json"));
const importPackage = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);

const Clock = await importPackage("effect/Clock");
const Effect = await importPackage("effect/Effect");
const Layer = await importPackage("effect/Layer");
const Option = await importPackage("effect/Option");
const PlatformCrypto = await importPackage("@effect/platform-node/NodeCrypto");
const Config = await importFile("apps/server/src/cloud/config.ts");
const Proof = await importFile("apps/server/src/scheduledTasks/RelayDeliveryProof.ts");
const Tasks = await importFile("apps/server/src/scheduledTasks/ScheduledTaskService.ts");
const { ServerSecretStore } = await importFile("apps/server/src/auth/ServerSecretStore.ts");
const { ServerEnvironment } = await importFile("apps/server/src/environment/ServerEnvironment.ts");
const Names = await importFile("infra/relay/src/deploymentConfig.ts");

const environmentId = "7a11a000-0000-4000-8000-000000000001";
const elsewhere = "7a11a000-0000-4000-8000-000000000002";
const START = Date.parse("2026-01-02T03:04:05.678Z");
const seconds = Math.floor(START / 1000);
const issuer = "https://connect.example";
const HOUR = 3600;

// Keys for these recordings only.
const seeded = (seed) =>
  NodeCrypto.createPrivateKey({
    key: Buffer.concat([
      Buffer.from("302e020100300506032b657004220420", "hex"),
      Buffer.alloc(32, seed),
    ]),
    format: "der",
    type: "pkcs8",
  });
const service = seeded(1);
const serviceKey = NodeCrypto.createPublicKey(service).export({ format: "pem", type: "spki" });

const base64url = (value) => Buffer.from(value).toString("base64url");
const seal = (header, claims, key = service) => {
  const signed = `${base64url(JSON.stringify(header))}.${base64url(JSON.stringify(claims))}`;
  return `${signed}.${NodeCrypto.sign(null, Buffer.from(signed), key).toString("base64url")}`;
};

const hookId = "scheduled-task:hook";
const id = "5e0f7c1a-0000-4000-8000-00000000000a";
const receivedAt = "2026-01-02T02:00:00.000Z";
const good = {
  iss: issuer,
  aud: `t3-env:${environmentId}`,
  sub: environmentId,
  jti: "jti-1",
  iat: seconds,
  exp: seconds + 25 * HOUR,
  environmentId,
  deliveryId: id,
  receivedAt,
  hookId,
};
const typ = "t3-relay-hook-delivery+jwt";
const note = (changes = {}, header = {}, key) =>
  seal({ alg: "EdDSA", typ, ...header }, { ...good, ...changes }, key);
const sent = (proof, changes = {}) => {
  const headers = {
    "content-type": "application/json",
    "x-t3-relay-delivery": proof,
    "x-t3-relay-delivery-id": id,
    "x-t3-relay-received-at": receivedAt,
    ...changes,
  };
  return Object.fromEntries(Object.entries(headers).filter(([, value]) => value !== undefined));
};

const claims = {
  "from another service": { iss: "https://elsewhere.example" },
  "for another machine": { aud: `t3-env:${elsewhere}` },
  "about another machine": { environmentId: elsewhere },
  "with no machine": { environmentId: undefined },
  "of another delivery": { deliveryId: "another" },
  "with no delivery": { deliveryId: undefined },
  "of another time": { receivedAt: "2026-01-02T02:00:00.001Z" },
  "with no time": { receivedAt: undefined },
  "for another hook": { hookId: "scheduled-task:other" },
  "with no hook": { hookId: undefined },
  "with a blank hook": { hookId: " " },
  "with white space around the hook": { hookId: ` ${hookId} ` },
  "with a hook that is a number": { hookId: 1 },
  "about somebody else": { sub: "another" },
  "about nobody": { sub: undefined },
  "with no id": { jti: undefined },
  "with no start": { iat: undefined },
  "with no end": { exp: undefined },
  "from a minute ahead": { iat: seconds + 60 },
  "from more than a minute ahead": { iat: seconds + 61 },
  "a day old": { iat: seconds - 24 * HOUR, exp: seconds + HOUR },
  "as old as can be": { iat: seconds - 25 * HOUR - 60, exp: seconds + HOUR },
  "too old": { iat: seconds - 25 * HOUR - 61, exp: seconds + HOUR },
  "that ended less than a minute ago": { iat: seconds - HOUR, exp: seconds - 59 },
  "that ended a minute ago": { iat: seconds - HOUR, exp: seconds - 60 },
};
const cases = [
  ["a good note", sent(note())],
  ["no headers of the service", { "content-type": "application/json" }],
  ["the headers without a note", sent(undefined)],
  ["an empty note", sent("")],
  ["a note that is none", sent("one.two.three")],
  ["a note without the id beside it", sent(note(), { "x-t3-relay-delivery-id": undefined })],
  ["a note without the time beside it", sent(note(), { "x-t3-relay-received-at": undefined })],
  ["a note beside another id", sent(note(), { "x-t3-relay-delivery-id": "another" })],
  ["a note beside another time", sent(note(), { "x-t3-relay-received-at": "2026-01-02T03:00:00.000Z" })],
  ["a note that somebody else signed", sent(note({}, {}, seeded(2)))],
  ["a note of another kind", sent(note({}, { typ: "t3-cloud-health+jwt" }))],
  ["a note of no kind", sent(note({}, { typ: undefined }))],
  ["a note that nobody signed", sent(note({}, { alg: "none" }))],
  ["two notes in one", sent(`${note()}, ${note()}`)],
  ...Object.entries(claims).map(([words, changes]) => [`a note ${words}`, sent(note(changes))]),
].map(([words, headers]) => ({ words, headers, hookId }));
cases.push({ words: "a good note on another hook", headers: sent(note()), hookId: "wf-a.b" });

const bytes = (text) => new TextEncoder().encode(text);
const secrets = new Map();
const keep = (linked) => {
  secrets.clear();
  if (!linked) return;
  secrets.set(Config.CLOUD_MINT_PUBLIC_KEY, bytes(serviceKey));
  secrets.set(Config.RELAY_ISSUER_SECRET, bytes(issuer));
  secrets.set(Config.RELAY_URL_SECRET, bytes(issuer));
};
const surroundings = Layer.mergeAll(
  PlatformCrypto.layerSignature,
  Layer.succeed(ServerSecretStore, {
    get: (name) => Effect.sync(() => Option.fromNullishOr(secrets.get(name))),
  }),
  Layer.succeed(ServerEnvironment, { getEnvironmentId: Effect.succeed(environmentId) }),
  Layer.succeed(Clock.Clock, {
    currentTimeMillisUnsafe: () => START,
    currentTimeMillis: Effect.succeed(START),
    currentTimeNanosUnsafe: () => BigInt(START) * 1_000_000n,
    currentTimeNanos: Effect.succeed(BigInt(START) * 1_000_000n),
    monotonicTimeNanosUnsafe: () => BigInt(START) * 1_000_000n,
    monotonicTimeNanos: Effect.succeed(BigInt(START) * 1_000_000n),
    sleep: () => Effect.never,
  }),
);
const vouched = (input) =>
  Effect.gen(function* () {
    const proof = yield* Proof.RelayDeliveryProof;
    return Option.getOrNull(yield* proof.verify(input));
  }).pipe(Effect.provide(Proof.layer.pipe(Layer.provideMerge(surroundings))), Effect.runPromise);

for (const linked of [false, true]) {
  keep(linked);
  for (const it of cases) {
    const answer = await vouched(it);
    if (linked) it.vouched = answer;
    else if (answer !== null) throw new Error(`${it.words}: vouched for without a link`);
  }
}

// The service names the tunnel and the machine's host with the same digits.
// Upstream reads them from the tunnel's name; here the host's is what is kept.
const hash = "0123456789abcdef";
const zone = "connect.example";
const addresses = [
  [issuer, "prod", hash],
  [`${issuer}//`, "prod", hash],
  [`${issuer}/below/`, "pr-12", hash],
  [issuer, "prod", hash.slice(1)],
  [issuer, "prod", `${hash}0`],
  [issuer, "prod", hash.toUpperCase()],
  [issuer, "prod", "0123456789abcdeg"],
].map(([relayUrl, stage, digits]) => ({
  service: relayUrl,
  host: Names.managedEndpointHostname(stage, zone, digits),
  address: Tasks.relayHookBaseUrl({
    relayUrl,
    tunnelName: Names.managedEndpointTunnelName(stage, digits),
  }),
}));

const out = { environmentId, issuer, serviceKey, cases, addresses };
NodeFS.writeFileSync(
  NodePath.join(here, "expected/hooks.json"),
  `${JSON.stringify(out, null, 1)}\n`,
);
