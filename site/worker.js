// The page itself is the static files in public/. The worker only keeps two addresses that existed before them.
export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.hostname.startsWith("www.")) {
      url.hostname = url.hostname.slice(4);
      return Response.redirect(url.toString(), 301);
    }
    if (url.pathname === "/github") return Response.redirect("https://github.com/talialabs/talia", 302);
    return env.ASSETS.fetch(request);
  },
};
