// Upstream's small pure functions over many inputs: the names of cookies, what
// a request says about its client, and the origin a starting server prints.

const HOSTS = [
  undefined, "", "localhost", "LOCALHOST", "localhost.", "127.0.0.1", "127.8.9.10", "127.0.0.1.", "127.1",
  "127.0.0.256", "::1", "[::1]", "[::1", "0:0:0:0:0:0:0:1", "::ffff:127.0.0.1", "0.0.0.0", "::", "[::]", "192.168.1.20",
  "box.example", "127.example", "fe80::1%eth0", " localhost ", "0127.0.0.1",
];

const AGENTS = [
  undefined, "", "   ",
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0",
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 OPR/120.0",
  "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0",
  "Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) FxiOS/140.0 Mobile/15E148 Safari/605.1.15",
  "Mozilla/5.0 (iPad; CPU OS 19_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.0 Mobile/15E148 Safari/604.1",
  "Mozilla/5.0 (Linux; Android 16; Pixel 10) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Mobile Safari/537.36",
  "Mozilla/5.0 (Linux; Android 16; Pixel Tablet) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36",
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.0 Safari/605.1.15",
  "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) T3Code/1.0 Chrome/142.0.0.0 Electron/39.0.0 Safari/537.36",
  "Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)",
  "curl/8.5.0", "Wget/1.24", "EdgA/143.0 Android", "EdgiOS/143", "Opios/1", "CriOS/143 iPod", "node", "  spaced  ", "Slurp Linux",
];

const ADDRESSES = [
  [undefined, undefined], ["127.0.0.1", undefined], ["::ffff:127.0.0.1", undefined], ["::1", undefined],
  ["192.168.1.9", undefined], ["192.168.1.9", "203.0.113.9"], ["127.0.0.1", "203.0.113.9"], ["127.3.2.1", "203.0.113.9"],
  ["::1", "2001:db8::1"], ["127.0.0.1", "203.0.113.9, 10.0.0.1"], ["127.0.0.1", "203.0.113.9,"], ["127.0.0.1", "1.2.3.4:55"],
  ["127.0.0.1", "[2001:db8::1]"], ["127.0.0.1", "fe80::1%eth0"], ["127.0.0.1", "::ffff:10.0.0.7"], ["127.0.0.1", "010.0.0.1"],
  ["127.0.0.1", "unknown"], ["127.0.0.1", ""], ["127.0.0.1", "0x7f.1"], ["127.0.0.1", "2001:db8::00001"], ["127.0.0.1", "fe80::1%"],
];

export const recordFunctions = async ({ importFile, run }) => {
  const utils = await importFile("apps/server/src/auth/utils.ts");
  const policy = await importFile("apps/server/src/startupAccess.ts");
  const contracts = await importFile("packages/contracts/src/index.ts");
  const authPolicy = await importFile("apps/server/src/auth/EnvironmentAuthPolicy.ts");
  const bootstrapToken = await importFile("packages/shared/src/desktopBootstrapToken.ts");
  const readiness = await importFile("packages/shared/src/desktopReadinessProof.ts");
  const request = (peer, headers) => ({
    source: peer === undefined ? {} : { socket: { remoteAddress: peer } },
    headers: Object.fromEntries(Object.entries(headers).filter(([, value]) => value !== undefined)),
  });
  return {
    hosts: HOSTS.map((host) => {
      const input = {
        mode: "web",
        port: 3773,
        host,
        instanceKey: "/srv/state",
        environmentId: "7a11a000-0000-4000-8000-000000000001",
        development: false,
      };
      return {
        host: host ?? null,
        remote: utils.isRemoteReachableHost(host),
        cookie: utils.resolveSessionCookieName(input),
        legacyCookie: utils.resolveLegacySessionCookieName(input) ?? null,
        // `--dev-url`, and `--mode desktop`: neither has a legacy name.
        devCookie: utils.resolveSessionCookieName({ ...input, development: true }),
        desktopCookie: utils.resolveSessionCookieName({ ...input, mode: "desktop" }),
        policy: authPolicy.resolveServerAuthPolicy({ mode: "web", host }),
        desktopPolicy: authPolicy.resolveServerAuthPolicy({ mode: "desktop", host }),
        origin: policy.resolveLocalOrigin(host, 3773),
      };
    }),
    agents: AGENTS.map((agent) => ({
      agent: agent ?? null,
      client: utils.deriveAuthClientMetadata({ request: request("10.0.0.1", { "user-agent": agent }) }),
    })),
    addresses: ADDRESSES.map(([peer, forwarded]) => ({
      peer: peer ?? null,
      forwarded: forwarded ?? null,
      address:
        utils.deriveAuthClientMetadata({ request: request(peer, { "x-forwarded-for": forwarded }) }).ipAddress ?? null,
    })),
    // What a desktop app sends and asks, derived from the secrets it made.
    bootstrapTokens: await Promise.all(
      [0, 1, 43_199_999, 43_200_000, 1_767_323_045_678].map(async (now) => ({
        now,
        token: await run(bootstrapToken.currentDesktopBootstrapToken("a desktop secret", now)),
      })),
    ),
    readinessProofs: await Promise.all(
      ["0f", "a challenge", "é ✓"].map(async (challenge) => ({
        challenge,
        proof: await run(readiness.desktopReadinessProof("a readiness secret", challenge)),
      })),
    ),
    verificationCodes: ["phone-key", "", "abc", "ABCDEFGHIJKL", "09_-zZaA", "é!?*~€ab"].map((thumbprint) => [
      thumbprint,
      contracts.connectDeviceVerificationCode(thumbprint),
    ]),
  };
};
