// Writes expected/media-gitlab.json: which requests upstream's GitLab media
// fetch makes, with which of them carrying the token, and which addresses it
// claims.
//
//   . scripts/upstream-env.sh && node crates/talia-pull-requests/tests/upstream/media-gitlab.mjs
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("source scripts/upstream-env.sh first");
const pkg = join(upstream, "packages/source-control-gitlab");
const need = createRequire(join(pkg, "package.json"));
const load = (path) => import(pathToFileURL(path).href);
const effect = (name) => load(need.resolve(`effect/${name}`));

const Effect = await effect("Effect");
const Option = await effect("Option");
const Redacted = await effect("Redacted");
const { HttpClient, HttpClientResponse } = await effect("http");
const Fetch = await load(join(pkg, "src/server/gitLabMediaFetch.ts"));
const Credentials = await load(join(pkg, "src/server/GitLabCredentials.ts"));
const { gitLabMediaUrl } = await load(join(pkg, "src/shared/gitLabMedia.ts"));

const secret = "0123456789abcdef0123456789abcdef";
const addresses = [
  `https://gitlab.com/group/project/uploads/${secret}/shot.png`,
  `https://gitlab.com/group/sub/project/uploads/${secret.toUpperCase()}/s%20h.png`,
  `https://gitlab.com/-/project/42/uploads/${secret}/shot.png`,
  `https://gitlab.corp.example:8443/g/p/uploads/${secret}/a.png?x=1#y`,
  `https://GitLab.com:443/g/p/uploads/${secret}/a.png`,
  `https://gitlab.com/g/p/-/uploads/${secret}/a.png`,
  `https://user@gitlab.com/g/p/uploads/${secret}/a.png`,
  `https://:pw@gitlab.com/g/p/uploads/${secret}/a.png`,
  `http://gitlab.com/g/p/uploads/${secret}/a.png`,
  "https://gitlab.com/g/p/uploads/short/a.png",
  `https://gitlab.com/g/p/uploads/${secret}/a/b.png`,
  `https://gitlab.com/g/p/uploads/${secret}/%2e%2e`,
  `https://gitlab.com/g/p/uploads/${secret}/a%2Fb%01.png`,
  `https://gitlab.com/g/p/uploads/${secret}/%zz.png`,
  `https://gitlab.com/uploads/${secret}/a.png`,
  `https://github.com/acme/app/uploads/${secret}/a.png`,
  "not a url",
];

const upload = `https://gitlab.com/g/p/uploads/${secret}/a.png`;
const api = `https://gitlab.com/api/v4/projects/g%2Fp/uploads/${secret}/a.png`;
const numbered = `https://gitlab.com/-/project/42/uploads/${secret}/a.png`;
const numberedApi = `https://gitlab.com/api/v4/projects/42/uploads/${secret}/a.png`;
const own = `https://gitlab.corp.example:8443/g/p/uploads/${secret}/a.png`;
const ownApi = `https://gitlab.corp.example:8443/api/v4/projects/g%2Fp/uploads/${secret}/a.png`;
const store = "https://store.example/a.png?signature=1";

const to = (location, status = 302) => ({ status, headers: { location } });
const as = (type, status = 200) => ({ status, headers: { "content-type": type } });
const gone = as("text/plain", 404);

// name, the token `glab` holds, the address, what each address answers (in
// turn, the last one again)
const cases = [
  ["the upload is read through the API with the login", "t", upload, { [api]: [to(store)], [store]: [as("image/png")] }],
  ["a path of the same origin keeps the login", "t", upload, { [api]: [to("/x")], "https://gitlab.com/x": [as("image/png")] }],
  ["another port of the host gets no login", "t", numbered, { [numberedApi]: [to("https://gitlab.com:8443/x")], "https://gitlab.com:8443/x": [as("image/png")] }],
  ["a look-alike host gets no login", "t", upload, { [api]: [to("https://gitlab.com.evil.example/x")], "https://gitlab.com.evil.example/x": [as("image/png")] }],
  ["a subdomain gets no login", "t", upload, { [api]: [to("https://cdn.gitlab.com/x")], "https://cdn.gitlab.com/x": [as("image/png")] }],
  ["a redirect to plain http goes nowhere, then the address itself", "t", upload, { [api]: [to("http://gitlab.com/x")], [upload]: [gone] }],
  ["a redirect with a password goes nowhere", "t", upload, { [api]: [to("https://a:b@gitlab.com/x")], [upload]: [gone] }],
  ["too many redirects", "t", upload, { [api]: [to(api)], [upload]: [to(upload)] }],
  ["not modified is no redirect", "t", upload, { [api]: [{ status: 304, headers: {} }] }],
  ["a refused token is forgotten and the upload read without it", "t", upload, { [api]: [{ status: 401 }, gone], [upload]: [as("image/png")] }],
  ["an old GitLab has no such route", "t", upload, { [api]: [gone], [upload]: [as("image/png")] }],
  ["the address itself is read without the login", "t", own, { [ownApi]: [gone], [own]: [gone] }],
  ["a host of one's own", "t", own, { [ownApi]: [as("image/png")] }],
  ["a host glab has no login for is not asked", null, own, {}],
  ["the public GitLab is asked without a login", null, upload, { [api]: [as("image/png")] }],
  ["without a login a refusal is not asked again", null, upload, { [api]: [{ status: 401 }], [upload]: [gone] }],
  ["an address that is no upload", "t", "https://gitlab.com/g/p", {}],
];

const recorded = [];
for (const [name, token, url, routes] of cases) {
  const requests = [];
  const asked = [];
  const forgotten = [];
  const answered = {};
  const client = HttpClient.make((request, target) =>
    Effect.sync(() => {
      const at = target.toString();
      const { authorization = null, ...headers } = request.headers;
      requests.push({ url: at, authorization, headers });
      const answers = routes[at];
      if (!answers) throw new Error(`${name}: nobody answers ${at}`);
      const index = Math.min(answered[at] ?? 0, answers.length - 1);
      answered[at] = index + 1;
      const answer = answers[index];
      const body = answer.status === 304 ? null : "x";
      return HttpClientResponse.fromWeb(request, new Response(body, answer));
    }),
  );
  const fetchMedia = await Effect.runPromise(
    Fetch.make.pipe(
      Effect.provideService(HttpClient.HttpClient, client),
      Effect.provideService(Credentials.GitLabCredentials, {
        get: (host) =>
          Effect.sync(() => {
            asked.push(host);
            return token === null ? Option.none() : Option.some(Redacted.make(token));
          }),
        invalidate: (host) => Effect.sync(() => forgotten.push(host)),
      }),
    ),
  );
  const headers = { range: "bytes=0-1" };
  const answer = await Effect.runPromise(fetchMedia({ url, headers }).pipe(Effect.scoped));
  recorded.push({
    name,
    token,
    url,
    headers,
    routes,
    requests,
    asked,
    forgotten,
    status: answer === null ? null : answer.status,
  });
}

const claimed = addresses.map((address) => {
  let url = null;
  try {
    url = new URL(address);
  } catch {}
  return { address, media: url === null ? null : gitLabMediaUrl(url) };
});

writeFileSync(
  new URL("expected/media-gitlab.json", import.meta.url),
  `${JSON.stringify({ claimed, cases: recorded }, null, 1)}\n`,
);
console.log(`${recorded.length} cases, ${claimed.length} addresses`);
