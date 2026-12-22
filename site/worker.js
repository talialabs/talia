// The page itself is the static files in public/. The worker keeps two addresses that existed before them, and hands on
// the live count: a small file on the branch `status` of this repository, written every five minutes while work goes on.
const COUNT = "https://raw.githubusercontent.com/talialabs/talia/status/status.json";

async function count() {
  const minute = Math.floor(Date.now() / 60000);
  const got = await fetch(`${COUNT}?m=${minute}`, { cf: { cacheEverything: true, cacheTtl: 60 } }).catch(() => null);
  const headers = { "content-type": "application/json; charset=utf-8", "x-content-type-options": "nosniff" };
  if (!got?.ok) return new Response("{}\n", { status: 503, headers: { ...headers, "cache-control": "no-store" } });
  return new Response(got.body, { headers: { ...headers, "cache-control": "public, max-age=60" } });
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.hostname.startsWith("www.")) {
      url.hostname = url.hostname.slice(4);
      return Response.redirect(url.toString(), 301);
    }
    if (url.pathname === "/github") return Response.redirect("https://github.com/talialabs/talia", 302);
    if (url.pathname === "/status.json") return count();
    return env.ASSETS.fetch(request);
  },
};
