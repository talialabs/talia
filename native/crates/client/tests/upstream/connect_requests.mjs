// Writes expected/connect_requests.json: what upstream's own code makes of machines that ask to join
// an account: their codes, when a person is told of one, and the sentences.
// Needs `. scripts/upstream-env.sh`, then `node connect_requests.mjs`.
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const file = (path) => import(pathToFileURL(join(upstream, path)).href);

await file("packages/shared/src/testing/i18n.ts");
const { hostKeyThumbprint, hostRequestCode } = await file("packages/shared/src/hostRequest.ts");
const state = await file("packages/client-runtime/src/relay/managedRelayState.ts");
const { HOST_REQUEST_MUTE_MS, hostRequestNotice, hostRequestPollMs } = await file(
  "packages/client-runtime/src/relay/hostRequestNotice.ts",
);

// Bytes that are no key: only their hash counts.
const bytes = (name, length = 44) =>
  Buffer.concat([0, 1].map((part) => createHash("sha256").update(`${name} ${part}`).digest())).subarray(0, length);
const pem = (name, length) =>
  `-----BEGIN PUBLIC KEY-----\n${bytes(name, length).toString("base64")}\n-----END PUBLIC KEY-----\n`;
const PEMS = [
  pem("one"),
  pem("two", 45),
  pem("one").replaceAll("\n", "\\n"),
  pem("one").replaceAll("\n", "\r\n"),
  bytes("one").toString("base64"),
  "",
  "-----BEGIN PUBLIC KEY-----\n-----END PUBLIC KEY-----",
  "no key",
  "YWJj",
  "YWJ",
];
const keys = PEMS.map((one) => ({ pem: one, thumbprint: hostKeyThumbprint(one) }));
const codes = Array.from({ length: 24 }, (_, at) => {
  const id = `hr_${createHash("sha256").update(`request ${at}`).digest("hex").slice(0, 24)}`;
  const key = hostKeyThumbprint(pem(`machine ${at}`));
  return { id, key, code: hostRequestCode({ requestId: id, hostKeyThumbprint: key }) };
});

const NOW = Date.parse("2026-12-26T10:00:00.000Z");
const HOUR = 60 * 60_000;
const at = (hours) => new Date(NOW + hours * HOUR).toISOString();
const request = (name, over = {}) => ({
  requestId: `hr_${name}_1234567890abcdef`,
  status: "pending",
  environmentId: `environment-${name}`,
  environmentPublicKey: pem(name),
  hostKeyThumbprint: hostKeyThumbprint(pem(name)),
  managedTunnelsEnabled: true,
  reported: { hostName: name, platform: "linux", arch: "x64", version: "1.2.3" },
  observed: null,
  createdAt: at(-1),
  lastSeenAt: at(0),
  expiresAt: at(24),
  decidedAt: null,
  ...over,
});
const seen = (city, country, asOrganization) => ({ observed: { city, country, asOrganization } });
const REQUESTS = [
  request("studio", seen("Berlin", "DE", "Example Net")),
  request("studio", seen(null, "DE", null)),
  request("studio", seen(null, null, "Example Net")),
  request("studio", seen(null, null, null)),
  request("studio"),
  request("studio", { status: "approved", decidedAt: at(0) }),
  request("studio", { hostKeyThumbprint: hostKeyThumbprint(pem("another")) }),
  request("studio", { environmentPublicKey: "no key" }),
];
const requests = REQUESTS.map((one) => ({
  request: one,
  code: state.verifiedHostRequestCode(one),
  seen: state.hostRequestObservedLabel(one),
}));

const [one, two] = [request("one"), request("two", { createdAt: at(-0.5) })];
const swapped = { ...one, environmentPublicKey: pem("another") };
const none = { mutedUntil: 0, review: null, approval: null };
const NOTICES = [
  [none, []],
  [none, [one, two]],
  [none, [{ ...one, status: "approved" }, two]],
  [none, [{ ...one, expiresAt: at(0) }, two]],
  [{ ...none, review: one }, [two, one]],
  [{ ...none, review: one }, [two]],
  [{ ...none, review: one }, [swapped]],
  [{ ...none, review: swapped }, [swapped]],
  [{ ...none, review: one }, [{ ...one, status: "approved" }]],
  [{ ...none, mutedUntil: NOW + 1 }, [one, two]],
  [{ ...none, mutedUntil: NOW + 1, review: one }, [one, two]],
  [{ ...none, mutedUntil: NOW }, [one, two]],
  [{ ...none, mutedUntil: NOW - 0.75 * HOUR }, [one, two]],
  [{ ...none, approval: { requestId: one.requestId, at: NOW } }, [one, two]],
  [{ ...none, approval: { requestId: one.requestId, at: NOW - 2 * 60_000 } }, []],
  [{ ...none, approval: { requestId: one.requestId, at: NOW - 3 * 60_000 } }, []],
  [{ ...none, review: one, approval: { requestId: one.requestId, at: NOW } }, [one]],
];
const notices = NOTICES.map(([before, all]) => {
  const notice = hostRequestNotice(before, all, NOW);
  return {
    state: before,
    requests: all,
    now: NOW,
    kind: notice?.kind ?? null,
    of: notice?.request.requestId ?? null,
    code: notice?.code ?? null,
    pause: hostRequestPollMs(before, notice, NOW),
  };
});

const source = readFileSync(join(upstream, "apps/web/src/components/cloud/HostRequests.tsx"), "utf8");
const sentences = [...source.matchAll(/gt`([^`]*)`|<T>([^<]*)<\/T>/g)].map(([, said, drawn]) =>
  (said ?? drawn).trim().replace(/\s+/g, " "),
);

const answers = { keys, codes, requests, notices, mutes: HOST_REQUEST_MUTE_MS, sentences };
writeFileSync(
  new URL("expected/connect_requests.json", import.meta.url),
  `${JSON.stringify(answers, null, 1)}\n`,
);
