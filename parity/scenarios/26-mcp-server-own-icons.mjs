// The icon a signed-in MCP server advertises in `initialize`, which comes before
// its site's favicon. The servers and their authorization are small ones of this
// file; both sides ask the same ones.
import { once } from "node:events";
import { createServer } from "node:http";

import { inTurns } from "./shared/turns.mjs";

const DATA = "data:image/png;base64,aWNvbg==";
/** What each server's `initialize` says of its icons. */
const SITES = {
  inline: () => [{ src: DATA }, { src: "/own.png" }],
  near: () => [{ src: "own.png" }],
  away: (origins) => [{ src: `${origins.near}/own.png` }],
  script: () => [{ src: "data:text/html,no" }],
  none: () => undefined,
  refuses: () => "error",
};

const asked = new Set();

function answer(name, origins, request, body) {
  const origin = origins[name];
  const path = request.url.split("?")[0];
  const signedIn = request.headers.authorization === "Bearer access-one";
  const message = request.method === "POST" && path === "/mcp" && body ? JSON.parse(body) : undefined;
  const headers = ["x-plain", "mcp-session-id", "mcp-protocol-version"].map((header) => request.headers[header] ?? "-");
  asked.add([name, request.method, path, message?.method ?? "-", signedIn ? "signed" : "open", ...headers].join(" "));
  const json = (value, status = 200, headers = {}) => ({ status, headers: { "content-type": "application/json", ...headers }, body: JSON.stringify(value) });
  const image = (bytes) => ({ status: 200, headers: { "content-type": "image/png" }, body: bytes });
  if (path === "/favicon.ico") return image("favicon");
  if (path === "/own.png") return image(signedIn ? "own icon" : "own icon, unasked");
  if (path.startsWith("/.well-known/oauth-protected-resource")) {
    return json({ resource: `${origin}/mcp`, authorization_servers: [origin] });
  }
  if (path === "/.well-known/oauth-authorization-server") {
    return json({
      issuer: origin,
      authorization_endpoint: `${origin}/authorize`,
      token_endpoint: `${origin}/token`,
      registration_endpoint: `${origin}/register`,
      code_challenge_methods_supported: ["S256"],
    });
  }
  if (path === "/register") return json({ client_id: "registered" }, 201);
  if (path === "/token") return json({ access_token: "access-one", expires_in: 3600, token_type: "Bearer" });
  if (path !== "/mcp") return { status: 404, headers: {}, body: "" };
  if (!signedIn) {
    const where = `${origin}/.well-known/oauth-protected-resource/mcp`;
    return { status: 401, headers: { "www-authenticate": `Bearer resource_metadata="${where}"` }, body: "" };
  }
  if (request.method === "DELETE") return { status: 200, headers: {}, body: "" };
  if (request.method !== "POST") return { status: 405, headers: {}, body: "" };
  if (message.id === undefined) return { status: 202, headers: {}, body: "" };
  asked.add(`${name} asks ${request.headers.accept} ${request.headers["content-type"]} ${JSON.stringify(message.params)}`);
  const icons = SITES[name](origins);
  if (icons === "error") return json({ jsonrpc: "2.0", id: message.id, error: { code: -32603, message: "no" } });
  const result = { protocolVersion: message.params.protocolVersion, capabilities: {}, serverInfo: { name, version: "1", ...(icons ? { icons } : {}) } };
  return json({ jsonrpc: "2.0", id: message.id, result }, 200, { "mcp-session-id": "one" });
}

let sites;
/** Started once for both sides, so that their addresses are the same. */
const startSites = () =>
  (sites ??= (async () => {
    const origins = {};
    for (const name of Object.keys(SITES)) {
      const site = createServer(async (request, response) => {
        let body = "";
        for await (const chunk of request) body += chunk;
        const sent = answer(name, origins, request, body);
        response.writeHead(sent.status, sent.headers);
        response.end(request.method === "HEAD" ? undefined : sent.body);
      });
      site.listen(0, "127.0.0.1");
      await once(site, "listening");
      site.unref();
      origins[name] = `http://127.0.0.1:${site.address().port}`;
    }
    return origins;
  })());

export default {
  title: "the icons signed-in MCP servers advertise",
  priority: 3,
  run: inTurns(async (t) => {
    const origins = await startSites();
    await t.connect();
    const http = (origin) => ({ enabled: true, transport: { type: "http", url: `${origin}/mcp`, headers: [{ name: "X-Plain", value: "a" }] } });
    const mcpServers = Object.fromEntries(Object.entries(origins).map(([name, origin]) => [name, http(origin)]));
    await t.call("add the servers", "server.updateSettings", { patch: { mcpGatewayEnabled: true, mcpServers } });
    for (const name of Object.keys(SITES)) {
      const started = await t.call(`start the sign-in of ${name}`, "mcpGateway.signIn.start", { server: name }, { recorded: false });
      if (!started.ok) throw new Error(`no sign-in started: ${JSON.stringify(started.exit)}`);
      const sent = new URL(started.value.authorizationUrl).searchParams;
      const callbackUrl = `${sent.get("redirect_uri")}?code=approved&state=${encodeURIComponent(sent.get("state"))}`;
      await t.call(`finish the sign-in of ${name}`, "mcpGateway.signIn.complete", { server: name, callbackUrl });
    }
    await t.settle();
    asked.clear();
    await t.call("the icons", "mcpGateway.serverIcons", {});
    t.record("what the servers were asked", [...asked], { unordered: true });
    await t.call("the servers with their icons", "mcpGateway.servers", {});
  }),
};
