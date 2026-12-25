// What upstream's own code makes of the inputs below, into expected.json, which
// the tests of `talia pair` and `talia auth` compare with. Run by record.sh.
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; run record.sh");
const server = join(upstream, "apps/server");
const require = createRequire(join(server, "src/anchor.js"));
const load = (file) => import(pathToFileURL(file).href);
const effect = (name) => load(require.resolve(`effect/${name}`));

const format = await load(join(server, "src/cliAuthFormat.ts"));
const access = await load(join(server, "src/startupAccess.ts"));
const config = await load(join(server, "src/cli/config.ts"));
const remote = await load(join(upstream, "packages/shared/src/remote.ts"));
const DateTime = await effect("DateTime");
const Duration = await effect("Duration");
const Schema = await effect("Schema");

const addresses = [
  "http://127.0.0.1:3773",
  "http://192.168.1.20:3773",
  "http://[fd00::1]:80",
  "https://host.example/base/path?x=1#y",
];
const code = "K7QM2XFDHJ3P";
const urls = addresses.map((address) => ({
  address,
  code,
  url: access.buildPairingUrl(address, code),
}));
const links = urls.map(({ url }) => ({ url, link: remote.buildPairingAppLink(url) }));
const codes = [
  "a",
  "http://127.0.0.1:3773/pair#token=K7QM2XFDHJ3P",
  `http://[fd00::1234:5678:9abc:def0]:3773/pair#token=${code}${code}${code}`,
].map((text) => ({ text, code: access.renderTerminalQrCode(text) }));

const decode = Schema.decodeUnknownSync(config.DurationFromString);
const durations = [
  "5m",
  " 30d ",
  "2W",
  "250ms",
  "90s",
  "1h",
  "15 minutes",
  "1 minute",
  "1.5 hours",
  "-1 days",
  "0s",
  "",
  "5",
  "m",
  "5 m",
  "5min",
  "1.5h",
  "15 Minutes",
  "Infinity",
  "soon",
].map((text) => {
  try {
    const millis = Duration.toMillis(decode(text));
    return { text, millis: Number.isFinite(millis) ? millis : null };
  } catch {
    return { text, millis: null };
  }
});

const at = (text) => DateTime.makeUnsafe(text);
const iso = (day) => `2026-01-0${day}T03:04:05.678Z`;
const scopes = ["orchestration:read", "access:write"];
const link = { id: "link-1", credential: code, scopes, expiresAt: at(iso(2)) };
const named = { ...link, label: "a phone" };
const listedLink = { id: "link-1", scopes, createdAt: at(iso(1)), expiresAt: at(iso(2)) };
const linkLists = [
  [],
  [listedLink, { ...listedLink, id: "link-2", label: "a phone" }],
];
const bare = { deviceType: "unknown" };
const full = {
  label: "a phone",
  ipAddress: "10.0.0.2",
  userAgent: "Agent/1",
  deviceType: "mobile",
  os: "iOS",
  browser: "Safari",
};
const issued = {
  sessionId: "session-1",
  token: "body.signature",
  method: "bearer-access-token",
  scopes,
  subject: "cli-issued-session",
  client: { label: "ci", deviceType: "bot" },
  expiresAt: at(iso(3)),
};
const listed = {
  sessionId: "session-1",
  method: "bearer-access-token",
  scopes,
  subject: "cli-issued-session",
  client: bare,
  connected: false,
  issuedAt: at(iso(1)),
  expiresAt: at(iso(3)),
  lastConnectedAt: null,
};
const sessionLists = [
  [],
  [
    listed,
    {
      ...listed,
      sessionId: "session-2",
      method: "browser-session-cookie",
      client: full,
      connected: true,
      lastConnectedAt: at(iso(2)),
    },
  ],
];

const deviceLists = [
  { waiting: [], trusted: [] },
  {
    waiting: [
      { verificationCode: "K7QM-2XFD" },
      { verificationCode: "HJ3P-K7QM", client: full },
    ],
    trusted: [
      { code: "2XFD-HJ3P", client: full, day: 2 },
      { code: "QM2X-FDHJ", day: 1 },
    ].map(({ code, client, day }) => ({
      proofKeyThumbprint: `the-key-of-${code}`,
      verificationCode: code,
      ...(client && { client }),
      approvedAt: at(iso(day)),
    })),
  },
];

const printed = {};
for (const json of [false, true]) {
  const as = json ? "json" : "text";
  printed[`pairing create, ${as}`] = format.formatIssuedPairingCredential(link, { json });
  printed[`pairing create with a label and a base URL, ${as}`] =
    format.formatIssuedPairingCredential(named, { json, baseUrl: "https://host.example/x?y=1" });
  linkLists.forEach((list, index) => {
    printed[`pairing list ${index}, ${as}`] = format.formatPairingCredentialList(list, { json });
  });
  printed[`session issue, ${as}`] = format.formatIssuedSession(issued, { json });
  sessionLists.forEach((list, index) => {
    printed[`session list ${index}, ${as}`] = format.formatSessionList(list, { json });
  });
  deviceLists.forEach((list, index) => {
    printed[`connect-device list ${index}, ${as}`] = format.formatConnectDeviceList(list, { json });
  });
}
printed["session issue, token only"] = format.formatIssuedSession(issued, { tokenOnly: true });

const here = dirname(fileURLToPath(import.meta.url));
const expected = { urls, links, codes, durations, printed };
writeFileSync(join(here, "expected.json"), `${JSON.stringify(expected, null, 1)}\n`);
