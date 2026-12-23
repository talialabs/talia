// The link a client signed in from outside gets for a thread where upstream's
// hosted app may not connect: `hostedThreadLink` at the origin of the request.
//
// Usage: node thread_links.mjs <upstream-checkout> <fixtures-dir>
//
// Writes <fixtures-dir>/thread_links.json. It only reads the checkout.
import { writeFileSync } from "node:fs";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

const [upstream, fixtures] = process.argv.slice(2);
const load = (file) => import(pathToFileURL(path.resolve(upstream, file)).href);
const { hostedThreadLink } = await load("packages/shared/src/threadLinks.ts");
const { requestUrl } = await load("apps/server/src/requestUrl.ts");
const effect = "apps/server/node_modules/effect/dist";
const Option = await load(`${effect}/Option.js`);
const HttpServerRequest = await load(`${effect}/http/HttpServerRequest.js`);

const requests = [
  { host: "127.0.0.1:3773" },
  { host: "Talia.Example.org:443", proto: "https" },
  { host: "talia.example.org:80" },
  { host: "[::1]:3773", proto: "http" },
  { host: "box.tail.ts.net", proto: "https" },
  {},
];
const refs = [
  { environmentId: "environment-1", threadId: "thread-1" },
  { environmentId: "env.a!b", threadId: "thread:mcp:(1)*~'/ ?#" },
];

const cases = [];
for (const { host, proto } of requests) {
  const headers = { ...(host ? { host } : {}), ...(proto ? { "x-forwarded-proto": proto } : {}) };
  const request = HttpServerRequest.fromWeb(new Request("http://localhost/mcp", { headers }));
  const origin = Option.match(requestUrl(request), {
    onNone: () => "http://localhost",
    onSome: (url) => url.origin,
  });
  for (const ref of refs) cases.push({ headers, ...ref, link: hostedThreadLink(ref, origin) });
}
writeFileSync(path.join(fixtures, "thread_links.json"), `${JSON.stringify(cases, null, 2)}\n`);
