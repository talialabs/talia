// Writes data/instructions.json: what an ACP agent is told in its prompts, as
// it has no other place for instructions. talia-acp embeds it. The texts name
// upstream's product because the agent gets upstream's words.
import * as fs from "node:fs";
import { bare, crate, exposing, load } from "./upstream.mjs";

const module = "packages/provider-core/src/server/orchestrationInstructions.ts";
exposing(module, [
  "T3_CODE_ACP_DEFAULT_MODE_INSTRUCTIONS",
  "T3_CODE_ACP_PLAN_MODE_INSTRUCTIONS",
  "T3_CODE_ACP_DEFERRED_PROXY_INSTRUCTIONS",
  "T3_CODE_ACP_MCP_FALLBACK_INSTRUCTIONS",
]);
const Shared = await load(module);
const Runtime = await load("packages/provider-core/src/server/runtimeInstructions.ts");
const texts = {
  default: Shared.T3_CODE_ACP_DEFAULT_MODE_INSTRUCTIONS,
  plan: Shared.T3_CODE_ACP_PLAN_MODE_INSTRUCTIONS,
  browser: Shared.T3_CODE_BROWSER_TOOL_INSTRUCTIONS.trim(),
  device: Shared.T3_CODE_DEVICE_TOOL_INSTRUCTIONS,
  orchestration: Shared.T3_CODE_ORCHESTRATION_INSTRUCTIONS.trim(),
  proxy: Shared.T3_CODE_ACP_DEFERRED_PROXY_INSTRUCTIONS,
  linking: Runtime.PULL_REQUEST_LINKING_INSTRUCTIONS,
  feedback: Runtime.AGENT_FEEDBACK_INSTRUCTIONS,
};
fs.writeFileSync(`${crate}data/instructions.json`, `${JSON.stringify(texts, null, 2)}\n`);

// The composed texts, as fixtures.
const cases = [];
for (const interactionMode of ["default", "plan"]) {
  for (const hasT3Mcp of [false, true]) {
    for (const tools of [false, true]) {
      const state = {
        interactionMode,
        hasT3Mcp,
        hasDeviceTools: tools,
        hasBrowserTools: tools,
        ...(tools ? { toolExposure: "deferred-proxy" } : {}),
      };
      const text = Shared.t3AcpPromptWithInstructions({ prompt: "Do it", state });
      // talia has no `acp-mcp-call`, so the text about it is left out.
      const fallback = `\n\n${Shared.T3_CODE_ACP_MCP_FALLBACK_INSTRUCTIONS}`;
      cases.push({ state, text: text.replace(fallback, "") });
    }
  }
}
const runtime = [
  { harness: "Antigravity", model: "gemini-3-pro", reasoningEffort: "high", agentFeedback: "auto" },
  { harness: "Antigravity", model: "auto", agentFeedback: "off", pullRequestLinking: false },
  {
    harness: "Antigravity",
    model: "a  b",
    reasoningEffort: "Default",
    agentFeedback: "on-request",
    runtimePolicy: {
      cwd: "/work/a",
      workspace: { folders: [{ name: "a", path: "/work/a", isGitRepository: true }], extraRoots: [] },
    },
  },
].map((input) => ({ input, text: Runtime.buildRuntimeInstructions(input) }));
fs.mkdirSync(`${crate}tests/fixtures`, { recursive: true });
fs.writeFileSync(
  `${crate}tests/fixtures/instructions.json`,
  `${JSON.stringify({ prompts: cases, runtime }, null, 2)}\n`,
);
process.exit(0);
