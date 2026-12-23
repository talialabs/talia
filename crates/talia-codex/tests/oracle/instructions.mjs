// Writes data/instructions.json: what Codex is told about this program and its
// MCP tools, one text per entry of `additionalContext`. talia-codex embeds it.
// The texts name upstream's product because the agent gets upstream's words.
import * as fs from "node:fs";
import { bare, crate } from "./upstream.mjs";

const Shared = await bare("@t3tools/provider-core/server/orchestrationInstructions");
const Runtime = await bare("@t3tools/provider-core/server/runtimeInstructions");
fs.writeFileSync(
  `${crate}data/instructions.json`,
  `${JSON.stringify(
    {
      // As in `buildCodexAdditionalContext`. The line on the widget tool goes with
      // the tool: `offered` leaves it out without it.
      orchestration: Shared.t3CodeOrchestrationSections(true, {
        themeRouting: true,
        widgetRouting: true,
      }),
      // With a ChatGPT subscription that is shared, Codex has no agents of its own.
      orchestration_alone: Shared.t3CodeOrchestrationSections(false, {
        themeRouting: true,
        widgetRouting: true,
      }),
      // "MODEL" and "EFFORT" stand for the turn's.
      runtime: Runtime.buildRuntimeInstructions({
        harness: "Codex",
        model: "MODEL",
        reasoningEffort: "EFFORT",
      }),
      feedback: Runtime.AGENT_FEEDBACK_INSTRUCTIONS,
      browser: Shared.T3_CODE_BROWSER_TOOL_INSTRUCTIONS,
      device: Shared.T3_CODE_DEVICE_TOOL_INSTRUCTIONS,
    },
    null,
    2,
  )}\n`,
);
