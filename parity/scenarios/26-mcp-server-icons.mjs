// The icons of the user's MCP servers: the favicon of each server's site, as a
// data URL, and none for what is not a small image. The sites are small servers
// of this file on this machine; both sides ask the same ones.
import { once } from "node:events";
import { createServer } from "node:http";

import { createProject } from "./shared/flows.mjs";

const image = (type, bytes = Buffer.from("an icon")) => ({
  status: 200,
  headers: type === null ? {} : { "content-type": type },
  body: bytes,
});
const to = (location) => ({ status: 302, headers: { location }, body: Buffer.alloc(0) });

/** What each site answers, by path. A path it does not have is not found. */
const SITES = {
  png: () => ({ "/favicon.ico": image("image/PNG; charset=binary") }),
  full: () => ({ "/favicon.ico": image("image/png", Buffer.alloc(24 * 1024, 1)) }),
  large: () => ({ "/favicon.ico": image("image/png", Buffer.alloc(24 * 1024 + 1, 1)) }),
  untyped: () => ({ "/favicon.ico": image(null) }),
  octets: () => ({ "/favicon.ico": image("application/octet-stream") }),
  page: () => ({ "/favicon.ico": image("text/html") }),
  empty: () => ({ "/favicon.ico": image("image/png", Buffer.alloc(0)) }),
  none: () => ({}),
  twice: () => ({
    "/favicon.ico": to("/one"),
    "/one": to("/two.svg"),
    "/two.svg": image("image/svg+xml"),
  }),
  thrice: () => ({
    "/favicon.ico": to("/one"),
    "/one": to("/two"),
    "/two": to("/three"),
    "/three": image("image/png"),
  }),
  away: (origins) => ({ "/favicon.ico": to(`${origins.png}/favicon.ico`) }),
};

let sites;
/** Started once for both sides, so that their addresses are the same. */
const startSites = () =>
  (sites ??= (async () => {
    const origins = {};
    for (const [name, routes] of Object.entries(SITES)) {
      const site = createServer((request, response) => {
        const answer = routes(origins)[request.url] ?? { status: request.url === "/mcp" ? 200 : 404, headers: {}, body: Buffer.alloc(0) };
        response.writeHead(answer.status, answer.headers);
        response.end(request.method === "HEAD" ? undefined : answer.body);
      });
      site.listen(0, "127.0.0.1");
      await once(site, "listening");
      site.unref();
      origins[name] = `http://127.0.0.1:${site.address().port}`;
    }
    return origins;
  })());

const http = (url, enabled = true) => ({ enabled, transport: { type: "http", url, headers: [] } });

export default {
  title: "the icons of MCP servers",
  priority: 3,
  async run(t) {
    const origins = await startSites();
    await t.connect();
    const projectId = await createProject(t);
    const mcpServers = Object.fromEntries(
      Object.entries(origins).map(([name, origin]) => [name, http(`${origin}/mcp`)]),
    );
    // No icon: nothing to ask, or an address a sign-in could not go to.
    mcpServers.local = { enabled: true, transport: { type: "stdio", command: "true", args: [], env: [] } };
    mcpServers.plain = http("http://mcp.invalid/x");
    mcpServers.off = http(`${origins.png}/mcp`, false);
    await t.call("add the servers", "server.updateSettings", { patch: { mcpServers } });
    await t.call("the icons", "mcpGateway.serverIcons", {});
    await t.call("the servers with their icons", "mcpGateway.servers", {});
    await t.call("a project without its own", "mcpGateway.servers", { projectId });
  },
};
