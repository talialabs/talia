// Appended by record.sh to the part of upstream's McpGateway.test.ts that sets
// its world up: what upstream's relay and policy answer, for talia to compare.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { DEFAULT_SERVER_SETTINGS } from "@t3tools/contracts";
import { gatewayStillAllows } from "./mcpGatewayPolicy.ts";

const SENT = ["accept", "authorization", "content-type", "cookie", "last-event-id", "mcp-custom", "mcp-protocol-version", "mcp-session-id", "x-custom", "x-team"];
const ANSWERED = ["allow", "cache-control", "content-type", "mcp-session-id", "set-cookie", "www-authenticate"];
const only = (names: ReadonlyArray<string>, headers: Record<string, unknown>) =>
  Object.fromEntries(names.filter((name) => headers[name] !== undefined).map((name) => [name, headers[name]]));

/** `[configured, routed, settings around them]`, for `gatewayStillAllows`. */
const policyCases = () => {
  const http = (url: string, headers: Array<[string, string]> = []) => ({
    type: "http" as const,
    url,
    headers: headers.map(([name, value]) => ({ name, value, sensitive: false })),
  });
  const pairs: Array<[string, string]> = [
    ["https://example.com/mcp", "https://example.com/mcp"],
    ["https://example.com/mcp", "https://example.com/other"],
    ["https://${HOST}/mcp", "https://a.example/mcp"],
    ["https://${HOST}/mcp", "https://a.example/elsewhere"],
    ["https://${env:HOST}/${HOST}", "https://a/a"],
    ["https://${HOST}/${HOST}", "https://a/b"],
    ["https://${HOST:-d.example}/p", "https://d.example/p"],
    ["https://${HOST:-d.example}/p", "https://other/p"],
    ["https://x/${A}${A}", "https://x/abab"],
    ["https://x/${A}${A}", "https://x/aba"],
    ["https://x/${A:-1}-${A:-2}", "https://x/1-2"],
    ["https://x/${A:-1}-${A:-2}", "https://x/7-7"],
    ["https://x/${A:-1}-${A:-2}", "https://x/7-2"],
    ["https://x/${A}.(b)+[c]", "https://x/yes.(b)+[c]"],
    ["https://x/${A}.(b)+[c]", "https://x/yesXbbc"],
    ["https://x/${1A}", "https://x/y"],
    ["https://x/${A}", "https://x/"],
    ["https://x/${A:-d}", "https://x/"],
  ];
  const server = (transport: object, enabled = true) => ({ enabled, transport });
  const cases = pairs.map(([configured, routed]) => ({
    settings: { mcpGatewayEnabled: true, mcpServers: { s: server(http(configured)) } } as Record<string, unknown>,
    routed: http(routed) as object,
    overrides: undefined as object | undefined,
  }));
  const one = http("https://x/mcp", [["Authorization", "Bearer ${T}"]]);
  const filled = http("https://x/mcp", [["Authorization", "Bearer abc"]]);
  const around = (settings: object, routed: object = filled, overrides?: object) =>
    cases.push({ settings: settings as Record<string, unknown>, routed, overrides });
  around({ mcpGatewayEnabled: true, mcpServers: { s: server(one) } });
  around({ mcpGatewayEnabled: false, mcpServers: { s: server(one) } });
  around({ mcpGatewayEnabled: true, mcpServers: { s: server(one, false) } });
  around({ mcpGatewayEnabled: true, mcpServers: { s: server(one, false) } }, filled, { mcpServers: { s: true } });
  around({ mcpGatewayEnabled: true, mcpServers: { s: server(one) } }, filled, { mcpServers: { s: false } });
  around({ mcpGatewayEnabled: true, mcpServers: {} });
  around({ mcpGatewayEnabled: true, mcpServers: { s: server(one) } }, http("https://x/mcp", [["Authorization", "Basic abc"]]));
  around({ mcpGatewayEnabled: true, mcpServers: { s: server(one) } }, http("https://x/mcp"));
  around({ mcpGatewayEnabled: true, mcpServers: { s: server(http("https://x/mcp")) } });
  around({ mcpGatewayEnabled: true, mcpServers: { s: server({ type: "stdio", command: "s", args: [], env: [] }) } });
  const oauth = (secret: string) => ({ ...http("https://x/mcp"), oauth: { clientId: "c", clientSecret: { value: secret, sensitive: true } } });
  around({ mcpGatewayEnabled: true, mcpServers: { s: server(oauth("${S}")) } }, oauth("new"));
  around({ mcpGatewayEnabled: true, mcpServers: { s: server(oauth("old")) } }, oauth("new"));
  around({ mcpGatewayEnabled: true, mcpServers: { s: server(oauth("old")) } }, http("https://x/mcp"));
  return cases.map(({ settings, routed, overrides }) => ({
    settings,
    routed,
    overrides: overrides ?? null,
    allowed: gatewayStillAllows(
      { ...DEFAULT_SERVER_SETTINGS, ...settings } as never,
      { projectId: null, ...(overrides === undefined ? {} : { toolOverrides: overrides }) } as never,
      { name: "s", transport: routed } as never,
    ),
  }));
};

it.live("talia records the gateway", () =>
  Effect.gen(function* () {
    const { services, upstream, gateway, logs, servers } = yield* setup;
    const moved = { name: "moved", transport: { ...logs.transport, url: `${upstream.base}/moved` } } as ResolvedMcpServer;
    yield* signIn(moved).pipe(Effect.provide(services));
    const all = [...servers, moved];
    const tools = yield* gateway.route({
      enabled: true,
      providerInstanceId: claude,
      threadId: threadA,
      credentialId: "credential-a",
      endpoint: "http://127.0.0.1:3773/mcp",
      authorizationHeader: "Bearer session-a",
      tools: agentTools(all, []),
    });
    const { handler } = yield* handlerFor(services, { enabled: true, servers: all });
    const { handler: off } = yield* handlerFor(services, { enabled: false, servers: all });
    const answers: Array<object> = [];
    const agent = { "content-type": "application/json", accept: "application/json, text/event-stream" };
    const session = { authorization: "Bearer session-a" };
    const ask = (
      label: string,
      path: string,
      { method = "POST", headers = session as Record<string, string>, body = rpc("initialize") as string | undefined, relay = handler } = {},
    ) =>
      Effect.promise(async () => {
        upstream.hits.length = 0;
        const sent = { ...agent, ...headers };
        const response = await relay(
          new Request(`http://t3.local${path}`, { method, headers: sent, ...(method === "POST" ? { body: body ?? "" } : {}) }),
        );
        const text = await response.text();
        answers.push({
          label,
          method,
          path,
          headers: sent,
          body: method !== "POST" ? null : (body ?? "").length > 1000 ? { bytes: (body ?? "").length } : (body ?? ""),
          off: relay === off,
          status: response.status,
          answer: only(ANSWERED, Object.fromEntries(response.headers)),
          text,
          sent: upstream.hits.map((hit) => ({ path: hit.path, headers: only(SENT, hit.headers), body: hit.body })),
        });
      });
    yield* ask("no credential", "/mcp/up/logs", { headers: {} });
    yield* ask("an unknown credential", "/mcp/up/logs", { headers: { authorization: "Bearer made-up" } });
    yield* ask("another thread's credential", "/mcp/up/logs", { headers: { authorization: "Bearer session-b" } });
    yield* ask("a replaced credential", "/mcp/up/logs", { headers: { authorization: "Bearer session-a-old" } });
    yield* ask("a server without a sign-in", "/mcp/up/docs");
    yield* ask("a local server", "/mcp/up/files");
    yield* ask("a longer path", "/mcp/up/logs/extra");
    yield* ask("no name", "/mcp/up/");
    yield* ask("from a browser", "/mcp/up/logs", { headers: { ...session, origin: "https://evil.example" } });
    yield* ask("another method", "/mcp/up/logs", { method: "PUT" });
    yield* ask("a session nobody opened", "/mcp/up/logs", { headers: { ...session, "mcp-session-id": "someone-elses" } });
    yield* ask("initialize", "/mcp/up/logs");
    const open = { ...session, "mcp-session-id": "upstream-session" };
    yield* ask("list the tools", "/mcp/up/logs", { headers: open, body: rpc("tools/list", 2) });
    yield* ask("which headers go on", "/mcp/up/logs", {
      headers: { ...open, cookie: "a=b", "x-custom": "1", "x-team": "mine", "mcp-protocol-version": "2025-06-18", "mcp-custom": "y", "last-event-id": "7" },
    });
    yield* ask("a stream of events", "/mcp/up/logs", { headers: open, body: rpc("tools/call", 3, { name: "echo" }) });
    yield* ask("settings off", "/mcp/up/logs", { relay: off });
    yield* ask("a redirect", "/mcp/up/moved");
    yield* ask("too large", "/mcp/up/logs", { body: "x".repeat(8 * 1024 * 1024 + 1) });
    upstream.refused.add("first");
    yield* ask("a refused token is renewed", "/mcp/up/logs");
    upstream.refused.add("second");
    yield* ask("a sign-in that is over", "/mcp/up/logs", { body: rpc("tools/list", 4) });
    const routed = tools.servers.map((server) => ({
      name: server.name,
      transport: JSON.parse(JSON.stringify(server.transport).replaceAll(upstream.base, "{upstream}")),
    }));
    NodeFS.writeFileSync(
      NodePath.join(process.env.TALIA_DUMP_DIR!, "gateway.json"),
      `${JSON.stringify({ routed, answers, policy: policyCases() }, null, 1).replaceAll(upstream.base, "{upstream}")}\n`,
    );
  }),
);
