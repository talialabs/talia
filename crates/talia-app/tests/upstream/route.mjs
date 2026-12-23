// Writes route.json: what upstream's `isDirectRouteRequest` and
// `isTailscalePeerRequest` say of a peer and its headers.
//
//   . scripts/upstream-env.sh && node crates/talia-app/tests/upstream/route.mjs
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("source scripts/upstream-env.sh first");
const { isDirectRouteRequest, isTailscalePeerRequest } = await import(
  pathToFileURL(join(upstream, "apps/server/src/auth/utils.ts")).href
);

const peers = [
  null,
  "127.0.0.1",
  "127.5.0.1",
  "::1",
  "::ffff:127.0.0.1",
  "::ffff:192.168.1.4",
  "::ffff:8.8.8.8",
  "10.1.2.3",
  "172.16.0.1",
  "172.31.255.1",
  "172.32.0.1",
  "192.168.0.10",
  "169.254.3.3",
  "198.18.0.1",
  "198.20.0.1",
  "100.63.0.1",
  "100.64.0.1",
  "100.127.9.9",
  "100.128.0.1",
  "0.0.0.0",
  "8.8.8.8",
  "203.0.113.7",
  "fd7a:115c:a1e0::5",
  "fd12:3456::1",
  "fc00::1",
  "fe80::1",
  "febf::1",
  "fec0::1",
  "::",
  "::2",
  "2001:4860:4860::8888",
];
const forwarded = [
  {},
  { "x-forwarded-for": "8.8.8.8" },
  { "x-forwarded-for": "8.8.8.8, 100.100.1.1" },
  { "x-forwarded-for": "100.100.1.1, 8.8.8.8" },
  { "x-forwarded-for": "fd7a:115c:a1e0::9" },
  { "x-forwarded-for": "::ffff:100.64.0.2" },
  { "x-forwarded-for": "192.168.0.2" },
  { "x-forwarded-for": "not an address" },
  { forwarded: "for=100.100.1.1" },
  { "cf-ray": "1" },
];

const cases = [];
for (const peer of peers) {
  for (const headers of forwarded) {
    const request = { headers, source: peer === null ? {} : { remoteAddress: peer } };
    const direct = isDirectRouteRequest(request);
    cases.push({ peer, headers, direct, tailscalePeer: direct && isTailscalePeerRequest(request) });
  }
}
writeFileSync(
  new URL("route.json", import.meta.url),
  `[\n${cases.map((one) => `  ${JSON.stringify(one)}`).join(",\n")}\n]\n`,
);
console.log(`${cases.length} cases, ${cases.filter((one) => one.direct).length} direct`);
