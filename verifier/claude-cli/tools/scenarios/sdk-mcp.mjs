// An MCP server hosted in the SDK's own process, with one tool call. Upstream
// has no such server (its MCP server is remote HTTP, see mcp-http.mjs); this
// shows the mcp_message control traffic an in-process server needs.
import { run, sdk, z } from "../lib.mjs";

await run("sdk-mcp", async ({ open }) => {
  const server = sdk.createSdkMcpServer({
    name: "capture",
    version: "1.0.0",
    tools: [
      sdk.tool("echo", "Returns the text it is given.", { text: z.string() }, async (args) => ({
        content: [{ type: "text", text: `echo: ${args.text}` }],
      })),
    ],
  });
  const session = open({
    overrides: { mcpServers: { capture: server }, allowedTools: ["mcp__capture__*"] },
  });
  await session.turn(
    "Call the tool mcp__capture__echo with text `ok`. Then reply with exactly what it returned.",
  );
  await session.call("mcpServerStatus");
  await session.close();
});
