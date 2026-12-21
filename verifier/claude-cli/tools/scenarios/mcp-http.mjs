// A remote HTTP MCP server delivered the way upstream delivers its own
// (`t3-code`): not on the command line, but with mcp_set_servers after
// initialize, with an Authorization header. Then one tool call by the model,
// one tool that asks the user through an MCP elicitation, and the control
// requests upstream uses for MCP apps: mcp_status, mcp_call, mcp_reconnect.
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { randomUUID } from "node:crypto";
import { run, sdk, z } from "../lib.mjs";

// The MCP SDK is a peer dependency of the Agent SDK; load the copy it uses.
const agentSdkRequire = createRequire(
  createRequire(`${process.env.TALIA_UPSTREAM}/apps/server/package.json`).resolve(
    "@anthropic-ai/claude-agent-sdk",
  ),
);
const { McpServer } = agentSdkRequire("@modelcontextprotocol/sdk/server/mcp.js");
const { StreamableHTTPServerTransport } = agentSdkRequire(
  "@modelcontextprotocol/sdk/server/streamableHttp.js",
);
const { ElicitResultSchema } = agentSdkRequire("@modelcontextprotocol/sdk/types.js");
void sdk;

async function startServer(token) {
  const mcp = new McpServer({ name: "t3-code", version: "1.0.0" });
  mcp.tool("echo", "Returns the text it is given.", { text: z.string() }, async ({ text }) => ({
    content: [{ type: "text", text: `echo: ${text}` }],
  }));
  mcp.tool("confirm", "Asks the user to confirm, and returns the answer.", {}, async (_args, extra) => {
    const answer = await extra.sendRequest(
      {
        method: "elicitation/create",
        params: {
          message: "Proceed with the capture?",
          requestedSchema: {
            type: "object",
            properties: { confirm: { type: "boolean", title: "Confirm" } },
            required: ["confirm"],
          },
        },
      },
      ElicitResultSchema,
    );
    return { content: [{ type: "text", text: JSON.stringify(answer) }] };
  });
  const transport = new StreamableHTTPServerTransport({ sessionIdGenerator: () => randomUUID() });
  await mcp.connect(transport);
  const server = createServer((request, response) => {
    if (request.headers.authorization !== `Bearer ${token}`) {
      response.writeHead(401).end();
      return;
    }
    transport.handleRequest(request, response).catch(() => response.end());
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  return { url: `http://127.0.0.1:${server.address().port}/mcp`, close: () => server.close() };
}

await run("mcp-http", async ({ open, log }) => {
  const token = "capture-token";
  const server = await startServer(token);
  const { mcpServers, ...rest } = {
    mcpServers: {
      "t3-code": {
        type: "http",
        url: server.url,
        headers: { Authorization: `Bearer ${token}` },
        timeout: 3_900_000,
      },
    },
    allowedTools: ["mcp__t3-code__*"],
  };
  // Upstream's runner takes mcpServers out of the options, opens the query,
  // waits for initialize and then registers the servers.
  const session = open({
    overrides: {
      ...rest,
      onElicitation: async (request) => {
        log({ kind: "callback", name: "onElicitation", args: [request] });
        const result = { action: "accept", content: { confirm: true } };
        log({ kind: "callback_return", name: "onElicitation", result });
        return result;
      },
    },
  });
  await session.call("initializationResult");
  await session.call("setMcpServers", mcpServers);
  await session.call("mcpServerStatus");
  await session.turn("Call the tool mcp__t3-code__echo with text `ok`. Then reply with exactly what it returned.");
  await session.turn("Call the tool mcp__t3-code__confirm. Then reply with exactly what it returned.");
  await session.request({
    subtype: "mcp_call",
    tool: "mcp__t3-code__echo",
    arguments: { text: "direct" },
    result_not_for_model: true,
  });
  await session.call("reconnectMcpServer", "t3-code");
  await session.call("readMcpResource", "t3-code", "ui://capture/none");
  await session.request({ subtype: "mcp_authenticate", serverName: "t3-code" });
  await session.call("setMcpServers", {});
  await session.close();
  server.close();
});
