// Writes expected/connect.json: the proofs, device codes and refusals of upstream's own code for
// made-up keys and answers. Needs `. scripts/upstream-env.sh`, then `node connect.mjs`.
// Its modules are imported from the checkout, where nothing is written.
import { createHash, createPrivateKey, createPublicKey, sign } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const file = (path) => import(pathToFileURL(join(upstream, path)).href);
const runtime = createRequire(join(upstream, "packages/client-runtime/package.json"));
const pack = (name) => import(pathToFileURL(runtime.resolve(name)).href);

await file("packages/shared/src/testing/i18n.ts");
const Effect = await pack("effect/Effect");
const Clock = await pack("effect/Clock");
const Digest = await pack("effect/crypto/Digest");
const SecureRandom = await pack("effect/crypto/SecureRandom");
const proofs = await file("packages/client-runtime/src/relay/dpopProof.ts");
const { connectDeviceVerificationCode } = await file("packages/contracts/src/auth.ts");
const words = await file("packages/client-runtime/src/relay/errorPresentation.ts");
const errors = await file("packages/client-runtime/src/connection/errors.ts");
const relay = await file("packages/contracts/src/relay.ts");
const requests = await file("packages/contracts/src/relayHostRequests.ts");
const { verifyDpopProof } = await file("packages/shared/src/dpop.ts");

// A key of this script's own, from a fixed secret: it opens nothing.
const der = Buffer.concat([
  Buffer.from("308187020100301306072a8648ce3d020106082a8648ce3d030107046d306b0201010420", "hex"),
  createHash("sha256").update("talia connect: a made-up key").digest(),
]);
const half = createPrivateKey({
  key: Buffer.concat([
    Buffer.from("304102010030" + "1306072a8648ce3d020106082a8648ce3d030107" + "0427" + "3025" + "0201010420", "hex"),
    createHash("sha256").update("talia connect: a made-up key").digest(),
  ]),
  format: "der",
  type: "pkcs8",
});
const { x, y } = createPublicKey(half).export({ format: "jwk" });
const point = Buffer.concat([Buffer.from([4]), Buffer.from(x, "base64url"), Buffer.from(y, "base64url")]);
const pkcs8 = Buffer.concat([der, Buffer.from("a144034200", "hex"), point]);
const secret = createPrivateKey({ key: pkcs8, format: "der", type: "pkcs8" });

const key = {
  publicJwk: { kty: "EC", crv: "P-256", x, y },
  sign: (input) =>
    Effect.sync(() => new Uint8Array(sign("sha256", input, { key: secret, dsaEncoding: "ieee-p1363" }))),
};
const digest = {
  digest: (algorithm, data) =>
    Effect.sync(() => new Uint8Array(createHash("sha256").update(data).digest())),
};
const NOW = 1_798_027_200_999;
const run = (effect, jti = "") =>
  Effect.runPromise(
    effect.pipe(
      Effect.provideService(Digest.Digest, digest),
      Effect.provideService(SecureRandom.SecureRandom, { uuidV4: () => Effect.succeed(jti) }),
      Effect.provideService(Clock.Clock, {
        currentTimeMillis: Effect.succeed(NOW),
        currentTimeMillisUnsafe: () => NOW,
        currentTimeNanos: Effect.succeed(BigInt(NOW) * 1_000_000n),
        currentTimeNanosUnsafe: () => BigInt(NOW) * 1_000_000n,
      }),
    ),
  );
const thumbprint = await run(proofs.thumbprint(key.publicJwk));

const REQUESTS = [
  ["post", "https://relay.example.org/v1/client/dpop-token"],
  ["POST", "https://relay.example.org/v1/environments/environment-1/connect", "made-up token"],
  ["GET", "https://machine.example.org/ws?after=3#part", "made-up token"],
  ["GET", "https://machine.example.org:8443/api/a%20b/%C3%A9?x=1", "tøken"],
  ["POST", "https://machine.example.org", "t"],
  ["PUT", "http://127.0.0.1:3773/api/files", "t"],
];
const made = [];
for (const [index, [method, url, accessToken]] of REQUESTS.entries()) {
  const jti = `0000000${index}-0000-4000-8000-000000000000`;
  const proof = await run(proofs.createProof({ method, url, accessToken, key }), jti);
  const seen = verifyDpopProof({
    proof,
    method: method.toUpperCase(),
    url,
    nowEpochSeconds: Math.floor(NOW / 1000),
    expectedThumbprint: thumbprint,
    ...(accessToken ? { expectedAccessToken: accessToken } : {}),
  });
  if (!seen.ok) throw new Error(`upstream refuses its own proof of ${url}: ${seen.reason}`);
  made.push({ method, url, ...(accessToken ? { accessToken } : {}), jti, now: NOW, proof });
}

const THUMBPRINTS = [thumbprint, "AAAAAAAA", "__--zzZZ99", "abc", "abcde", "!bcdefgh", "0123456789"];
const codes = THUMBPRINTS.map((one) => ({ thumbprint: one, code: connectDeviceVerificationCode(one) }));

const traceId = "trace-1";
const auth = (reason, more) => ({ _tag: "RelayAuthInvalidError", code: "auth_invalid", reason, traceId, ...more });
const connect = (reason) => ({
  _tag: "RelayEnvironmentConnectNotAuthorizedError",
  code: "environment_connect_not_authorized",
  ...(reason ? { reason } : {}),
  traceId,
});
const REFUSALS = [
  [401, auth("missing_bearer")],
  [401, auth("invalid_bearer")],
  [401, auth("not_authorized")],
  [401, auth("invalid_dpop")],
  ...relay.RelayDpopFailureReason.literals.map((one) => [401, auth("invalid_dpop", { dpopFailureReason: one })]),
  [403, connect()],
  ...relay.RelayEnvironmentConnectNotAuthorizedReason.literals.map((one) => [403, connect(one)]),
  ...relay.RelayEnvironmentEndpointUnavailableReason.literals.map((reason) => [
    502,
    { _tag: "RelayEnvironmentEndpointUnavailableError", code: "environment_endpoint_unavailable", reason, traceId },
  ]),
  [504, { _tag: "RelayEnvironmentEndpointTimedOutError", code: "environment_endpoint_timed_out", traceId }],
  ...relay.RelayInternalErrorReason.literals.map((reason) => [
    500,
    { _tag: "RelayInternalError", code: "internal_error", reason, traceId },
  ]),
  ...requests.RelayHostRequestInvalidReason.literals.map((reason) => [
    400,
    { _tag: "RelayHostRequestInvalidError", reason, traceId },
  ]),
  [404, { _tag: "RelayHostRequestNotFoundError", traceId }],
  [409, { _tag: "RelayHostRequestConflictError", status: "rejected", traceId }],
  [429, { _tag: "RelayHostRequestRateLimitedError", traceId }],
];
const refusals = REFUSALS.map(([status, body]) => {
  const said = errors.mapManagedRelayError({ _tag: "ManagedRelayRequestFailedError", relayError: body });
  return {
    status,
    body,
    words: words.relayRequestFailureDetail({ relayError: body, status }),
    blocked: said._tag === "ConnectionBlockedError",
  };
});
// What the service says to a link.
const link = (status, _tag, more) => {
  const body = { _tag, traceId, ...more };
  return { status, body, words: words.relayRequestFailureDetail({ relayError: body, status }) };
};
const links = [
  link(401, "RelayEnvironmentLinkProofExpiredError"),
  ...relay.RelayEnvironmentLinkProofInvalidReason.literals.map((reason) =>
    link(400, "RelayEnvironmentLinkProofInvalidError", { reason }),
  ),
  ...relay.RelayEnvironmentLinkFailedReason.literals.map((reason) =>
    link(500, "RelayEnvironmentLinkFailedError", { reason }),
  ),
  ...relay.RelayEnvironmentLinkUnavailableReason.literals.map((reason) =>
    link(503, "RelayEnvironmentLinkUnavailableError", { reason }),
  ),
  link(503, "RelayEnvironmentLinkUnavailableError", {
    reason: "managed_endpoint_provisioning_failed",
    provisioningStage: "create_tunnel",
  }),
  link(403, "RelayEnvironmentLinkLimitExceededError", { maxTunnels: 100 }),
];
const statuses = [404, 418, 500, 502, 504].map((status) => ({
  status,
  words: words.relayRequestFailureDetail({ status }),
}));

const machine = (body, over = {}) => {
  const said = errors.mapRemoteDpopEnvironmentError({ traceId, ...body });
  return { body: { traceId, ...body }, words: said.detail, blocked: said._tag === "ConnectionBlockedError", ...over };
};
const invalid = (more) => machine({ _tag: "EnvironmentAuthInvalidError", code: "auth_invalid", ...more });
const machines = [
  invalid({ reason: "missing_credential" }),
  invalid({ reason: "invalid_credential" }),
  invalid({ reason: "invalid_credential", credentialFailureReason: "session_expired" }),
  invalid({ reason: "invalid_credential", credentialFailureReason: "session_revoked" }),
  ...relay.RelayDpopFailureReason.literals.map((one) =>
    invalid({ reason: "invalid_credential", dpopFailureReason: one }),
  ),
  machine({ _tag: "EnvironmentScopeRequiredError" }),
  machine({ _tag: "EnvironmentOperationForbiddenError" }),
  machine({ _tag: "EnvironmentRequestInvalidError" }),
  machine({ _tag: "EnvironmentResourceNotFoundError" }),
  machine({ _tag: "EnvironmentConnectApprovalPendingError" }),
  machine({ _tag: "EnvironmentInternalError" }),
];

const answers = {
  pkcs8: pkcs8.toString("base64url"),
  thumbprint,
  proofs: made,
  codes,
  refusals,
  links,
  statuses,
  offline: words.relayOfflineReasonMessage({ offlineReason: "tunnel_released" }),
  machines,
};
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/connect.json", import.meta.url), `${JSON.stringify(answers, null, 1)}\n`);
