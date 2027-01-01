// The page itself is the static files in public/. The worker keeps two addresses that existed before them, hands on
// the live count (a small file on the branch `status` of this repository), and knows where the newest app for each system and its pictures are.
const COUNT = "https://raw.githubusercontent.com/talialabs/talia/status/status.json";

const RELEASES = "https://github.com/talialabs/talia/releases";
const FILES = { mac: "talia-mac-app-arm64.dmg", linux: "talia-desktop-linux-x64.tar.gz" };

// The file of the newest version that has it: the one for Linux comes about an hour after the Mac's, and a version can
// be without it, so older ones are asked as well. The feed of the releases names their tags; unlike GitHub's API it has no limit of
// 60 questions an hour, which this worker would share with others. Trials have other tags. Without an answer, or without
// a version that has the file: the page of all releases.
async function download(file) {
  const kept = { cf: { cacheEverything: true, cacheTtl: 300 }, headers: { "user-agent": "talialabs-site" } };
  const got = await fetch(`${RELEASES}.atom`, kept).catch(() => null);
  const feed = got?.ok ? await got.text().catch(() => "") : "";
  const tags = [...new Set([...feed.matchAll(/\/talialabs\/talia\/releases\/tag\/(v(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-rehearsal\.(?:0|[1-9]\d*))?)"/g)].map((m) => m[1]))];
  const parts = (tag) => { const n = tag.match(/\d+/g).map(Number); return n.length === 3 ? [...n, Infinity] : n; };
  const later = (a, b) => { const x = parts(a), y = parts(b), at = x.findIndex((n, i) => n !== y[i]); return at < 0 ? 0 : y[at] - x[at]; };
  let to = RELEASES;
  for (const tag of tags.sort(later).slice(0, 8)) {
    const there = await fetch(`${RELEASES}/download/${tag}/${file}`, { method: "HEAD", redirect: "manual", headers: kept.headers }).catch(() => null);
    if (there?.status === 302) { to = `${RELEASES}/download/${tag}/${file}`; break; }
  }
  return new Response(null, { status: 302, headers: { location: to, "cache-control": "no-store" } });
}

// The app as its newest version draws it (site-pictures.yml), or the pictures that came with the page.
const PICTURES = "https://raw.githubusercontent.com/talialabs/talia/site-pictures";
async function picture(name, request, env) {
  const got = await fetch(`${PICTURES}/${name}.webp`, { signal: AbortSignal.timeout(3000), cf: { cacheEverything: true, cacheTtlByStatus: { "200-299": 300, "400-599": 60 } } }).catch(() => null);
  if (!got?.ok) return env.ASSETS.fetch(request);
  return new Response(got.body, { headers: { "content-type": "image/webp", "cache-control": "public, max-age=300", "x-content-type-options": "nosniff" } });
}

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
    // One address for the page, so that search engines do not see it twice. Only on the real domain: `wrangler dev` is http.
    const plain = url.protocol === "http:" && /(^|\.)talialabs\.dev$/.test(url.hostname);
    if (plain || url.hostname.startsWith("www.")) {
      url.protocol = "https:";
      url.hostname = url.hostname.replace(/^www\./, "");
      return Response.redirect(url.toString(), 301);
    }
    if (url.pathname === "/github") return Response.redirect("https://github.com/talialabs/talia", 302);
    const drawn = url.pathname.match(/^\/app\/((?:light|dark)(?:-narrow|-large)?)\.webp$/);
    if (drawn) return picture(drawn[1], request, env);
    if (url.pathname === "/status.json") return count();
    if (url.pathname === "/download/mac") return download(FILES.mac);
    if (url.pathname === "/download/linux") return download(FILES.linux);
    return env.ASSETS.fetch(request);
  },
};
