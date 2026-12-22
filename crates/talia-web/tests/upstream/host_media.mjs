// Writes expected/host-media.json: what upstream's route for pictures of a
// source control host answers, for what the host answered.
//
//   . scripts/upstream-env.sh && node crates/talia-web/tests/upstream/host_media.mjs
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("source scripts/upstream-env.sh first");
const server = join(upstream, "apps/server");
const need = createRequire(join(server, "package.json"));
const load = (path) => import(pathToFileURL(path).href);
const effect = (name) => load(need.resolve(`effect/${name}`));

const Effect = await effect("Effect");
const Clock = await effect("Clock");
const Stream = await effect("Stream");
const { HttpServerResponse } = await effect("http");
const { sourceControlMediaResponse } = await load(join(server, "src/assets/sourceControlMediaResponse.ts"));
const Drivers = await load(join(server, "src/sourceControl/builtInDrivers.ts"));
const Identity = await load(join(server, "src/project/RepositoryIdentityResolver.ts"));
const { sourceControlDefinitions } = await load(join(server, "src/sourceControl/sourceControlDefinitions.ts"));

const upload = "https://github.com/user-attachments/assets/aaaa";
const file = "https://github.com/acme/app/blob/main/docs/a.png";
const fixed = "https://raw.githubusercontent.com/acme/app/0123456789abcdef0123456789abcdef01234567/a.png";
const named = (name) => `https://raw.githubusercontent.com/acme/app/main/${name}`;
const hour = 3_600_000;

const png = { "content-type": "image/png" };
const cases = [
  ["an upload is kept as long as its link", { url: upload }, { status: 200, headers: { ...png, "content-length": "1", etag: '"e"', "last-modified": "Mon, 01 Dec 2025 00:00:00 GMT", server: "x", "set-cookie": "a=b" } }],
  ["a file of a branch as long as GitHub says", { url: file, takes: 1500 }, { status: 200, headers: { ...png, "cache-control": "private, max-age=300", age: "10" } }],
  ["a file of a commit as long as its link", { url: fixed, lasts: 100_000 }, { status: 200, headers: png }],
  ["a link that has nearly run out", { url: fixed, lasts: 500 }, { status: 200, headers: png }],
  ["a branch without a word on caching", { url: file }, { status: 200, headers: png }],
  ["a word against storing", { url: upload }, { status: 200, headers: { ...png, "cache-control": "no-store, max-age=300" } }],
  ["an unreadable age", { url: file }, { status: 200, headers: { ...png, "cache-control": "max-age=300", age: "soon" } }],
  ["an age past the limit", { url: file }, { status: 200, headers: { ...png, "cache-control": "max-age=30", age: "40" } }],
  ["not modified", { url: file, request: { "if-none-match": '"e"', cookie: "a=b", authorization: "Bearer x" } }, { status: 304, headers: { etag: '"e"', "last-modified": "Mon, 01 Dec 2025 00:00:00 GMT", "content-type": "image/png", "cache-control": "max-age=60" } }],
  ["a part of a video", { url: named("a.mp4"), request: { range: "bytes=0-0", "if-range": '"e"', "if-modified-since": "x" } }, { status: 206, headers: { "content-type": "video/mp4", "content-range": "bytes 0-0/10", "accept-ranges": "bytes", "content-length": "1" } }],
  ["no file of that name", { url: upload }, { status: 404, headers: { ...png, "content-length": "9" } }],
  ["a host that fails", { url: upload }, { status: 503, headers: {} }],
  ["a range past the end", { url: upload }, { status: 416, headers: { "content-range": "bytes */10" } }],
  ["bytes named a picture by the file", { url: file }, { status: 200, headers: { "content-type": "application/octet-stream" } }],
  ["bytes of no picture", { url: upload }, { status: 200, headers: { "content-type": "application/octet-stream" } }],
  ["a page is no picture", { url: upload }, { status: 200, headers: { "content-type": "text/html; charset=utf-8" } }],
  ["a text file is no picture", { url: named("a.txt") }, { status: 200, headers: { "content-type": "text/plain" } }],
  ["a type in capitals", { url: upload }, { status: 200, headers: { "content-type": "IMAGE/PNG; charset=x" } }],
  ["an SVG runs nothing", { url: named("a.svg") }, { status: 200, headers: { "content-type": "image/svg+xml" } }],
  ["an SVG by its name", { url: named("a.svg") }, { status: 200, headers: { "content-type": "text/plain" } }],
  ["no login for it", { url: upload }, null],
  ["no login for a page address", { url: file }, null],
  ["an address GitHub asks no login for", { url: "https://example.com/a.png" }, null],
];

const start = 1_800_000_000_000;
const recorded = [];
for (const [name, asked, answer] of cases) {
  let now = start;
  let seen = null;
  const clock = {
    currentTimeMillisUnsafe: () => now,
    currentTimeMillis: Effect.sync(() => now),
    currentTimeNanosUnsafe: () => BigInt(now) * 1_000_000n,
    currentTimeNanos: Effect.sync(() => BigInt(now) * 1_000_000n),
    sleep: () => Effect.void,
  };
  const fetchMedia = (input) =>
    Effect.sync(() => {
      seen = input;
      now += asked.takes ?? 0;
      return answer === null ? null : { ...answer, stream: Stream.empty };
    });
  const response = await Effect.runPromise(
    sourceControlMediaResponse(
      { url: asked.url, cwd: "/repo", repository: "acme/app", expiresAt: start + (asked.lasts ?? hour) },
      asked.request ?? {},
    ).pipe(
      Effect.provideService(Clock.Clock, clock),
      Effect.provideService(Drivers.SourceControlDrivers, { get: () => Effect.succeed({ fetchMedia }) }),
      Effect.provideService(Identity.RepositoryIdentityResolver, { resolve: () => Effect.succeed(null) }),
    ),
  );
  const web = HttpServerResponse.toWeb(response);
  const headers = Object.fromEntries(web.headers);
  recorded.push({
    name,
    url: asked.url,
    media: sourceControlDefinitions.mediaUrl(asked.url),
    lasts: asked.lasts ?? hour,
    takes: asked.takes ?? 0,
    request: asked.request ?? {},
    host: answer,
    forwarded: seen?.headers ?? null,
    status: web.status,
    headers,
    body: response.body._tag === "Stream",
  });
}

writeFileSync(
  new URL("expected/host-media.json", import.meta.url),
  `${JSON.stringify(recorded, null, 1)}\n`,
);
console.log(`${recorded.length} cases`);
