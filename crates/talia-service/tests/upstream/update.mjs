// What upstream's `t3 update` says of versions, channels and checksums, what it asks GitHub for, and
// what it draws, with talia's names:
//   . scripts/upstream-env.sh && node crates/talia-service/tests/upstream/update.mjs
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const root = process.env.TALIA_UPSTREAM;
const upstream = (path) => import(join(root, path));
const require = createRequire(join(root, "apps/server/package.json"));
const library = (name) => import(pathToFileURL(require.resolve(name)).href);

const release = await upstream("packages/shared/src/cliRelease.ts");
const protocol = await upstream("apps/server/src/cloud/serviceProtocol.ts");
const { createUpdateProgress } = await upstream("apps/server/src/cli/updateProgress.ts");
const { resolveNewestVersion } = await upstream("apps/server/src/cli/update.ts");
const HostProcess = await upstream("packages/shared/src/HostProcess.ts");
const Effect = await library("effect/Effect");
const { HttpClient, HttpClientResponse } = await library("effect/http");

const versions = [
  "0.1.0", "0.2.0", "0.10.0", "1.0.0", "1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-alpha.beta", "1.0.0-beta.2",
  "1.0.0-beta.11", "1.0.0-rc.1", "0.2.0-nightly.20261223.1", "0.2.0-nightly.20261223.10",
  "0.2.0-nightly.20261224.2", "0.2.0-preview.20261223.1", "0.2.0-nightly.2026122.1", "0.2.0-nightly.20261223",
  "0.2.0-nightly.20261223.1.2", "0.2.0-nightly", "0.2.0+nightly.20261223.1", "0.2.0-x-nightly.20261223.1",
  "1.0.0+build.5", "99999999999999999999.0.0", "100000000000000000000.0.0", "1.0.0-99999999999999999999",
];
const wrong = ["", "1", "1.2", "1.2.3.4", "01.2.3", "1.2.3-", "1.2.3-01", "1.2.3-0a", "1.2.3+", "v1.2.3", "1.2.3-a..b",
  "1.2.3 ", "1.2.3-a_b", "-nightly.20261223.1", "a.b.c"];

const HEX = "0123456789abcdef".repeat(4);
const texts = [
  `${HEX}  talia-linux-x64.tar.gz\n${HEX.toUpperCase()} *talia-macos-arm64.tar.gz\r\n`,
  `${HEX}  a file with spaces \n\nno digest at all\n${HEX.slice(1)}  too-short\n${HEX}0  too-long\n${HEX}\n`,
  `${HEX}  twice\n${HEX.replaceAll("0", "1")}  twice\n`,
  `${HEX}talia-linux-x64.tar.gz\n${HEX} * star\n${HEX} **two\n`,
];

const progress = [
  { columns: 100, color: true },
  { columns: 100, color: false },
  { columns: 50, color: false },
  { columns: 20, color: false },
  { columns: 9, color: false },
  { columns: 6, color: false },
  { columns: 0, color: false },
  { columns: null, color: false },
].map(({ columns, color }) => {
  const mb = 1024 * 1024;
  const steps = [
    ["status", "Checking for updates..."], ["finish"], ["heading", "Updating talia", "0.1.0 → 0.2.0"],
    ["at", 1000], ["download", 0, 90 * mb], ["at", 1050], ["download", mb, 90 * mb],
    ["at", 1100], ["download", mb / 4, 90 * mb], ["at", 5000], ["download", 45 * mb + 77, 90 * mb],
    ["at", 5010], ["download", 90 * mb, 90 * mb], ["verify"], ["finish"], ["heading", "Only this", ""],
    ["success", "Installed talia 0.2.0"],
  ];
  let written = "";
  let now = 0;
  if (color) delete process.env.NO_COLOR;
  else process.env.NO_COLOR = "1";
  process.env.TERM = "xterm";
  const output = { write: (text) => (written += text), isTTY: columns !== null, columns: columns ?? undefined };
  const real = performance.now;
  performance.now = () => now;
  const drawn = createUpdateProgress(output);
  for (const [what, ...rest] of steps) {
    if (what === "at") now = rest[0];
    else if (what === "download") drawn.report({ stage: "download", received: rest[0], total: rest[1] });
    else if (what === "verify") drawn.report({ stage: "verify" });
    else drawn[what](...rest);
  }
  performance.now = real;
  return { columns, color, steps, written };
});

// GitHub's pages, and what is asked and found.
const page = (...tags) => tags.map((tag) => (typeof tag === "string" ? { tag_name: tag } : tag));
const draft = (tag) => ({ tag_name: tag, draft: true });
const before = (tag) => ({ tag_name: tag, prerelease: true });
const nightly = "v0.2.0-nightly.20261223.1";
const preview = "v0.2.0-preview.20261223.1";
const looked = [];
for (const [name, channel, token, pages] of [
  ["none", "stable", false, [[], []]],
  ["a draft", "stable", false, [page(draft("v0.2.0")), page(draft("v0.2.0")), []]],
  ["a draft and one before", "stable", false, [page(draft("v0.2.0"), "v0.1.0")]],
  ["a draft with a token", "stable", true, [page(draft("v0.2.0")), page(draft("v0.2.0")), []]],
  ["pre-releases", "stable", false, [page(before("v0.2.0"), before("v0.1.0"))]],
  ["the first in the list", "stable", false, [page("v0.1.9", "v0.2.0")]],
  ["only nightlies", "stable", false, [page(nightly), page(nightly), []]],
  ["a nightly", "nightly", false, [page("v0.2.0", nightly)]],
  ["on a later page", "stable", false, [page(nightly), page(nightly), page("latest", "0.3.0", "v0.1.0")]],
  ["a preview", "preview", false, [page(nightly, preview)]],
  ["a preview that is a draft", "preview", false, [page(draft(preview)), []]],
  ["a preview that is a draft, with a token", "preview", true, [page(draft(preview))]],
  ["no preview with a token", "preview", true, [page(nightly), []]],
]) {
  const asked = [];
  const client = HttpClient.make((request) => {
    asked.push({ url: request.url, accept: request.headers.accept, token: request.headers.authorization ?? null });
    const body = pages[asked.length - 1] ?? [];
    return Effect.succeed(HttpClientResponse.fromWeb(request, new Response(JSON.stringify(body))));
  });
  const outcome = await Effect.runPromise(
    resolveNewestVersion(channel, token ? "secret-token" : undefined).pipe(
      Effect.match({ onSuccess: (version) => ({ version }), onFailure: (error) => ({ error: error.message }) }),
      Effect.provideService(HttpClient.HttpClient, client),
      Effect.provideService(HostProcess.Environment, {}),
    ),
  );
  looked.push({ name, channel, token, pages, asked, ...outcome });
}

const recorded = {
  versions: [...versions, ...wrong].map((version) => ({
    version,
    channel: release.cliReleaseChannelOf(version),
    exact: protocol.isExactServiceVersion(version),
  })),
  compared: versions.flatMap((a) => versions.map((b) => [a, b, protocol.compareExactServiceVersions(a, b)])),
  checksums: texts.map((text) => ({ text, read: [...release.parseChecksums(text)] })),
  progress,
  looked,
};
const text = JSON.stringify(recorded, null, 1)
  .replaceAll("pingdotgg/t3code", "talialabs/talia")
  .replaceAll("t3 releases", "talia releases");
writeFileSync(new URL("update.json", import.meta.url), `${text}\n`);
