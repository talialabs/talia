// The tools an agent has for the environment's MCP servers, `t3_mcp_servers_read`
// and `t3_mcp_server_update`, called by a running agent over the server's own
// MCP endpoint, and the sign-in of a server it added: the person's side over the
// socket, the server and its authorization server a small one of this file.
import { once } from "node:events";
import { createServer } from "node:http";

import { createProject, createThread, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";
import { inTurns } from "./shared/turns.mjs";

const asked = new Set();

/** A server with OAuth: what it serves, and `asked` notes what it was asked. */
function answer(origin, request, body) {
  const path = request.url.split("?")[0];
  const signedIn = request.headers.authorization === "Bearer access-one";
  asked.add(`${request.method} ${path}${path === "/mcp" ? (signedIn ? " signed in" : " without a token") : ""}`);
  const json = (value, status = 200) => ({ status, headers: { "content-type": "application/json" }, body: JSON.stringify(value) });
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
  if (path === "/token") {
    const form = new URLSearchParams(body);
    asked.add(`token ${form.get("grant_type")} ${form.get("client_id")} ${form.get("code")}`);
    return json({ access_token: "access-one", expires_in: 3600, refresh_token: "refresh-one", token_type: "Bearer" });
  }
  if (path !== "/mcp") return { status: 404, headers: {}, body: "" };
  if (!signedIn) {
    const where = `${origin}/.well-known/oauth-protected-resource/mcp`;
    return { status: 401, headers: { "www-authenticate": `Bearer resource_metadata="${where}"` }, body: "" };
  }
  if (request.method !== "POST") return { status: 405, headers: {}, body: "" };
  const message = JSON.parse(body);
  if (message.id === undefined) return { status: 202, headers: {}, body: "" };
  const result = message.method === "initialize"
    ? { protocolVersion: message.params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "board", version: "1" } }
    : { tools: [{ name: "cards", inputSchema: { type: "object" } }] };
  return json({ jsonrpc: "2.0", id: message.id, result });
}

let site;
/** Started once for both sides, so that their addresses are the same. */
const startSite = () =>
  (site ??= (async () => {
    let origin;
    const server = createServer(async (request, response) => {
      let body = "";
      for await (const chunk of request) body += chunk;
      const sent = answer(origin, request, body);
      response.writeHead(sent.status, sent.headers);
      response.end(sent.body);
    });
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    server.unref();
    origin = `http://127.0.0.1:${server.address().port}`;
    return origin;
  })());

/** The address the person is sent to, without what is made anew each time. */
function addressOf(authorizationUrl) {
  const url = new URL(authorizationUrl);
  const params = Object.fromEntries(url.searchParams);
  for (const name of ["state", "code_challenge"]) if (params[name]) params[name] = `<${name}>`;
  // The server takes a free port for the answer.
  if (params.redirect_uri) params.redirect_uri = params.redirect_uri.replace(/:\d+\//, ":<port>/");
  return { at: `${url.origin}${url.pathname}`, params };
}

export default {
  title: "the tools for MCP servers and a sign-in",
  priority: 3,
  uncounted: "upstream's writer keeps one of the two writes of a running tool call when they wait for it together",
  run: inTurns(async (t) => {
    const origin = await startSite();
    asked.clear();
    await t.connect();
    await t.call("turn the gateway on", "server.updateSettings", { patch: { mcpGatewayEnabled: true } });
    const projectId = await createProject(t);
    const threadId = await createThread(t, projectId);
    const thread = await watchThread(t, threadId);
    let turns = 0;
    const call = async (name, tool, input) => {
      await sendMessage(t, threadId, name, `PARITY CALL ${tool} ${JSON.stringify(input)}`);
      turns += 1;
      await turnEnds(thread, "completed", turns);
      await t.settle();
    };
    const read = (name, input = {}) => call(name, "t3_mcp_servers_read", input);
    const update = (name, input) => call(name, "t3_mcp_server_update", input);

    await read("read none");
    await update("add a program", {
      name: "tool",
      server: { command: "true", args: ["one"], env: { PLAIN: "${HOME}", SHOWN: "as written" } },
    });
    await update("keep a value that is not there", {
      name: "tool",
      server: { command: "true", env: { PLAIN: { stored: true }, MISSING: { stored: true } } },
    });
    await update("give it both", { name: "both", server: { command: "true", url: `${origin}/mcp` } });
    await update("use a secret nobody gave", {
      name: "other",
      server: { command: "true", env: { KEY: { secretRef: "secret-nobody-has" } } },
    });
    await update("switch it off in the project", { projectId, name: "tool", server: { enabled: false } });
    await read("read the project's", { projectId });

    await update("add a server that wants a sign-in", {
      name: "board",
      server: { url: `${origin}/mcp`, headers: { "X-Plain": "a" } },
    });
    await t.call("the servers before", "mcpGateway.servers", {});

    const started = await t.call("start the sign-in", "mcpGateway.signIn.start", { server: "board" }, { recorded: false });
    if (!started.ok) throw new Error(`no sign-in started: ${JSON.stringify(started.exit)}`);
    const address = addressOf(started.value.authorizationUrl);
    t.record("where the person is sent", address);
    const sent = new URL(started.value.authorizationUrl).searchParams;
    const callbackUrl = `${sent.get("redirect_uri")}?code=approved&state=${encodeURIComponent(sent.get("state"))}`;
    await t.call("finish the sign-in", "mcpGateway.signIn.complete", { server: "board", callbackUrl });
    await t.settle();
    await t.call("the servers after", "mcpGateway.servers", {});

    await read("read them all");
    await update("remove the server", { name: "board", server: null });
    await t.call("the servers without it", "mcpGateway.servers", {});

    // A thread that asks before it acts may read, not change.
    const askingId = await createThread(t, projectId, { name: "asking", runtimeMode: "approval-required" });
    const asking = await watchThread(t, askingId, "asking");
    await sendMessage(t, askingId, "change without leave", `PARITY CALL t3_mcp_server_update ${JSON.stringify({ name: "tool", server: null })}`);
    await turnEnds(asking, "completed", 1);
    await t.settle();

    t.record("what the server was asked", [...asked], { unordered: true });
    await asking.close();
    await thread.close();
  }),
};
