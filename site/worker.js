// The page itself is the static files in public/. The worker keeps two addresses that existed before them, hands on
// the live count (a small file on the branch `status` of this repository), and knows from it where the newest Mac app is.
const COUNT = "https://raw.githubusercontent.com/talialabs/talia/status/status.json";

const RELEASES = "https://github.com/talialabs/talia/releases";

const ask = () => fetch(`${COUNT}?m=${Math.floor(Date.now() / 60000)}`, { cf: { cacheEverything: true, cacheTtl: 60 } }).catch(() => null);

// The disk image that `downloads` names. Without one, the page of all releases: never an address elsewhere.
async function mac() {
  const got = await ask();
  const status = got?.ok ? await got.json().catch(() => null) : null;
  const all = Array.isArray(status?.downloads) ? status.downloads : [];
  const image = /^https:\/\/github\.com\/talialabs\/talia\/releases\/download\/v[\w.-]+\/talia-mac-app-arm64\.dmg$/;
  const to = all.map((one) => one?.url).find((url) => typeof url === "string" && image.test(url)) ?? RELEASES;
  return new Response(null, { status: 302, headers: { location: to, "cache-control": "no-store" } });
}

async function count() {
  const got = await ask();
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
    if (url.pathname === "/download/mac") return mac();
    return env.ASSETS.fetch(request);
  },
};
