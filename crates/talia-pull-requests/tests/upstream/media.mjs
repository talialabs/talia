// Writes expected/media.json: which requests upstream's GitHub media fetch
// makes, with which of them carrying the token, and which addresses it claims.
//
//   . scripts/upstream-env.sh && node crates/talia-pull-requests/tests/upstream/media.mjs
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("source scripts/upstream-env.sh first");
const pkg = join(upstream, "packages/source-control-github");
const need = createRequire(join(pkg, "package.json"));
const load = (path) => import(pathToFileURL(path).href);
const effect = (name) => load(need.resolve(`effect/${name}`));

const Effect = await effect("Effect");
const Clock = await effect("Clock");
const Redacted = await effect("Redacted");
const { HttpClient, HttpClientResponse } = await effect("http");
const Fetch = await load(join(pkg, "src/server/gitHubMediaFetch.ts"));
const Credentials = await load(join(pkg, "src/server/GitHubCredentials.ts"));
const Rest = await load(join(pkg, "src/server/GitHubRest.ts"));
const { gitHubMediaUrl } = await load(join(pkg, "src/shared/gitHubMedia.ts"));

const sha = "0123456789abcdef0123456789abcdef01234567";
const addresses = [
  "https://github.com/user-attachments/assets/11111111-2222",
  "https://www.github.com/user-attachments/assets/11111111-2222?x=1#y",
  "http://github.com/user-attachments/assets/11111111-2222",
  "https://github.com:444/user-attachments/assets/1",
  "https://GitHub.com/acme/app/assets/12/ab-cd",
  "https://github.com/acme/app/assets/x/ab",
  "https://github.com/acme/app/blob/main/docs/a%20b.png",
  `https://github.com/acme/app/raw/${sha}/a.png?raw=true`,
  "https://github.com/acme/app/blob/main/dir/",
  "https://github.com/acme/app/pull/1",
  `https://raw.githubusercontent.com/acme/app/${sha}/a.png`,
  "https://raw.githubusercontent.com/acme/app/main/a.png?token=x",
  "https://media.githubusercontent.com/media/acme/app/main/a.mp4",
  "https://objects.githubusercontent.com/a.png",
  "https://private-user-images.githubusercontent.com/1/a.png?jwt=x",
  "https://example.com/user-attachments/assets/1",
  "https://github.com.evil.example/user-attachments/assets/1",
  "https://user:pw@github.com/user-attachments/assets/1",
  "https://raw.githubusercontent.com/a/b/c/%2F%00%zz",
  "not a url",
];

const upload = "https://github.com/user-attachments/assets/aaaa";
const legacy = "https://github.com/acme/legacy/assets/7/bbbb";
const raw = "https://raw.githubusercontent.com/acme/app/main/a.png";
const lfs = "https://media.githubusercontent.com/media/acme/app/main/a.png";
const signed = "https://private-user-images.githubusercontent.com/1/a.png?jwt=abc&x=1";
const store = "https://objects.example.com/a?signature=1";

const to = (location, status = 302) => ({ status, headers: { location } });
const as = (type, status = 200) => ({ status, headers: { "content-type": type } });
const page = as("text/html; charset=utf-8");
const rendered = `<p><img src="${signed.replaceAll("&", "&amp;")}" alt=""></p>`;

// Each case is one server's life: calls in order, and what the hosts answer.
const cases = [
  ["a redirect leaves the token behind", "t", [{ url: upload, hosts: { [upload]: to(store), [store]: as("video/mp4") } }]],
  ["a redirect to a path of the same host keeps it", "t", [{ url: upload, hosts: { [upload]: to("/x/y"), "https://github.com/x/y": as("image/png") } }]],
  ["a redirect to plain http goes nowhere", "t", [{ url: upload, hosts: { [upload]: to("http://github.com/x") } }]],
  ["a redirect with a password goes nowhere", "t", [{ url: upload, hosts: { [upload]: to("https://a:b@github.com/x") } }]],
  ["a redirect to another port gets no token", "t", [{ url: upload, hosts: { [upload]: to("https://github.com:8443/x"), "https://github.com:8443/x": as("image/png") } }]],
  ["a redirect to a look-alike host gets no token", "t", [{ url: upload, hosts: { [upload]: to("https://github.com.evil.example/x"), "https://github.com.evil.example/x": as("image/png") } }]],
  ["a redirect without a place", "t", [{ url: upload, hosts: { [upload]: { status: 302, headers: {} } } }]],
  ["too many redirects", "t", [{ url: upload, hosts: { [upload]: to(upload) } }]],
  ["not modified is no redirect", "t", [{ url: upload, headers: { "if-none-match": '"1"', range: "bytes=0-1" }, hosts: { [upload]: { status: 304, headers: {} } } }]],
  ["signed out sends no token", null, [{ url: upload, repository: "acme/app", hosts: { [upload]: page } }]],
  ["a sign-in page is rendered and remembered", "t", [
    { url: upload, repository: "acme/app", hosts: { [upload]: page, [signed]: as("image/png") }, rendered },
    { url: upload, repository: "acme/app", after: 60_000, hosts: { [signed]: as("image/png") } },
    { url: upload, repository: "acme/app", after: 200_000, hosts: { [upload]: page, [signed]: as("image/png") }, rendered },
  ]],
  ["an expired signed link is rendered again", "t", [
    { url: upload, repository: "acme/app", hosts: { [upload]: page, [signed]: as("image/png") }, rendered },
    { url: upload, repository: "acme/app", hosts: { [signed]: as("text/plain", 403) }, rendered: null },
    { url: upload, repository: "acme/app", hosts: { [upload]: page }, rendered: null },
  ]],
  ["a failed signed link is forgotten", "t", [
    { url: upload, repository: "acme/app", hosts: { [upload]: page, [signed]: as("image/png") }, rendered },
    { url: upload, repository: "acme/app", hosts: { [signed]: as("text/plain", 404) } },
    { url: upload, repository: "acme/app", hosts: { [upload]: as("image/png") } },
  ]],
  ["a rendered link elsewhere is not asked", "t", [{ url: upload, repository: "acme/app", hosts: { [upload]: page }, rendered: '<img src="https://evil.example/a.png?jwt=1">' }]],
  ["a rendered link without a signature is not asked", "t", [{ url: upload, repository: "acme/app", hosts: { [upload]: page }, rendered: '<img src="https://private-user-images.githubusercontent.com/a.png">' }]],
  ["a legacy upload names its repository", "t", [{ url: legacy, repository: "other/repo", hosts: { [legacy]: page, [signed]: as("image/png") }, rendered }]],
  ["an unusable repository is not rendered in", "t", [{ url: upload, repository: "a/b/c", hosts: { [upload]: page } }]],
  ["a pointer of LFS is followed", "t", [{ url: raw, hosts: { [raw]: as("text/plain"), [lfs]: as("image/png") } }]],
  ["a text file that LFS does not know", "t", [{ url: raw, hosts: { [raw]: as("text/plain"), [lfs]: as("text/plain", 404) } }]],
  ["a page of a raw file is not rendered", "t", [{ url: raw, repository: "acme/app", hosts: { [raw]: page } }]],
];

let now = 1_800_000_000_000;
const clock = {
  currentTimeMillisUnsafe: () => now,
  currentTimeMillis: Effect.sync(() => now),
  currentTimeNanosUnsafe: () => BigInt(now) * 1_000_000n,
  currentTimeNanos: Effect.sync(() => BigInt(now) * 1_000_000n),
  sleep: () => Effect.void,
};

const recorded = [];
for (const [name, token, calls] of cases) {
  let call;
  let seen;
  const client = HttpClient.make((request, url) =>
    Effect.sync(() => {
      const { authorization = null, ...headers } = request.headers;
      seen.requests.push({ url: url.toString(), authorization, headers });
      const answer = call.hosts[url.toString()];
      if (!answer) throw new Error(`${name}: nobody answers ${url}`);
      const body = answer.status === 304 ? null : "x";
      return HttpClientResponse.fromWeb(request, new Response(body, answer));
    }),
  );
  const fetchMedia = await Effect.runPromise(
    Fetch.make.pipe(
      Effect.provideService(HttpClient.HttpClient, client),
      Effect.provideService(Credentials.GitHubCredentials, {
        get: (host, repository) => {
          seen.logins.push({ host, repository });
          return token === null
            ? Effect.fail(new Error("signed out"))
            : Effect.succeed({ token: Redacted.make(token), fingerprint: `${host}:${token}` });
        },
      }),
      Effect.provideService(Rest.GitHubRest, {
        withRepositoryAccount: (_context, effect) => effect,
        rest: (input) =>
          Effect.sync(() => {
            seen.renders.push({ text: input.body.text, repository: input.body.context });
            return call.rendered
              ? { status: 200, truncated: false, body: call.rendered }
              : { status: 422, truncated: false, body: "" };
          }),
      }),
    ),
  );
  const steps = [];
  for (call of calls) {
    now += call.after ?? 0;
    seen = { requests: [], logins: [], renders: [] };
    const answer = await Effect.runPromise(
      fetchMedia({
        url: call.url,
        headers: call.headers ?? {},
        ...(call.repository === undefined ? {} : { repository: call.repository }),
      }).pipe(Effect.scoped, Effect.provideService(Clock.Clock, clock)),
    );
    steps.push({
      url: call.url,
      repository: call.repository ?? null,
      headers: call.headers ?? {},
      after: call.after ?? 0,
      hosts: call.hosts,
      rendered: call.rendered ?? null,
      requests: seen.requests,
      logins: seen.logins.map((one) => one.repository),
      renders: seen.renders,
      status: answer === null ? null : answer.status,
    });
  }
  recorded.push({ name, token, steps });
}

const claimed = addresses.map((address) => {
  let url = null;
  try {
    url = new URL(address);
  } catch {}
  return { address, media: url === null ? null : gitHubMediaUrl(url) };
});

writeFileSync(
  new URL("expected/media.json", import.meta.url),
  `${JSON.stringify({ claimed, cases: recorded }, null, 1)}\n`,
);
console.log(`${recorded.length} cases, ${claimed.length} addresses`);
