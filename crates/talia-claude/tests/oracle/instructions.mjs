// Writes data/mcp-instructions.json: what Claude is told about the server's own
// MCP tools, and which of them a read-only sandbox may use. talia-claude embeds
// it. The texts name upstream's product because the agent gets upstream's words.
import * as fs from "node:fs";
import { adapters, bare, crate, exposing, load } from "./upstream.mjs";

exposing(`${adapters}/ClaudeAdapter.ts`, [
  "CLAUDE_BACKGROUND_WAIT_INSTRUCTIONS",
  "CLAUDE_SEND_TO_USER_INSTRUCTIONS",
  "CLAUDE_BROWSER_INSTRUCTIONS",
]);
const Adapter = await load(`${adapters}/ClaudeAdapter.ts`);
const Shared = await bare("@t3tools/provider-core/server/orchestrationInstructions");
const Runtime = await bare("@t3tools/provider-core/server/runtimeInstructions");
fs.writeFileSync(
  `${crate}data/mcp-instructions.json`,
  `${JSON.stringify(
    {
      general:
        // The line on the widget tool goes with the tool: `offered` leaves it out without it.
        Shared.t3CodeOrchestrationInstructions({ widgetRouting: true }) +
        Adapter.CLAUDE_BACKGROUND_WAIT_INSTRUCTIONS +
        Adapter.CLAUDE_SEND_TO_USER_INSTRUCTIONS,
      browser: Adapter.CLAUDE_BROWSER_INSTRUCTIONS,
      device: Shared.T3_CODE_DEVICE_TOOL_INSTRUCTIONS_WITH_TOOL_SEARCH,
      readOnlyTools: Adapter.CLAUDE_READ_ONLY_T3_MCP_ALLOWED_TOOLS,
      feedback: Runtime.AGENT_FEEDBACK_INSTRUCTIONS,
    },
    null,
    2,
  )}\n`,
);
process.exit(0);
