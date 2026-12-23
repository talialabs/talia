// Writes tests/fixtures/copilot.json: what upstream's Copilot routing
// (`copilotAcp.ts`) makes of notifications, updates and calls, one after the
// other.
import * as fs from "node:fs";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const copilot = await load("packages/provider-acp-registry/src/server/copilotAcp.ts");

const session = "s";
const event = (type, data, agentId) => ({
  event: { sessionId: session, type, data, ...(agentId ? { agentId } : {}) },
});
const update = (value) => ({ update: { sessionId: session, update: value } });
const chunk = (text, kind = "agent_message_chunk") =>
  update({ sessionUpdate: kind, content: { type: "text", text } });
const call = (toolCallId, agentId, more = {}) =>
  update({
    sessionUpdate: "tool_call",
    toolCallId,
    title: "Viewing",
    kind: "read",
    status: "pending",
    ...(agentId ? { _meta: { "github.com/copilot": { agentId } } } : {}),
    ...more,
  });
const delta = (deltaContent, more = {}, agentId) =>
  event("assistant.message_delta", { deltaContent, ...more }, agentId);
const thought = (deltaContent, agentId) => event("assistant.reasoning_delta", { deltaContent }, agentId);

const steps = [
  chunk("before anything is known"),
  call("c0", "nobody"),
  delta("root"),
  chunk("root"),
  delta("named by call", { parentToolCallId: "task-a" }),
  chunk("named by call"),
  chunk("named by call"),
  event("subagent.started", { toolCallId: "task-b" }, "agent-b"),
  delta("named by agent", {}, "agent-b"),
  chunk("named by agent"),
  delta("another text", { parentToolCallId: "task-a" }),
  chunk("not the same"),
  chunk("another text"),
  delta("a reply", { parentToolCallId: "task-a" }),
  chunk("a reply", "agent_thought_chunk"),
  thought("a thought", "agent-b"),
  chunk("a thought", "agent_thought_chunk"),
  call("view", "agent-b"),
  event("tool.execution_start", { toolCallId: "g", toolName: "grep" }, "agent-b"),
  call("g", "agent-b"),
  event("tool.execution_start", { toolCallId: "m", mcpServerName: " files ", mcpToolName: "open" }),
  call("m"),
  update({ sessionUpdate: "tool_call_update", toolCallId: "m", status: "completed" }),
  update({ sessionUpdate: "tool_call_update", toolCallId: "m", status: "completed" }),
  event("tool.execution_start", { toolCallId: "v", toolName: "view" }),
  call("v"),
  event("subagent.completed", { toolCallId: "task-b" }, "agent-b"),
  call("after", "agent-b"),
  event("subagent.failed", { toolCallId: "task-c", error: "it broke" }),
  event("subagent.completed", {}),
  event("assistant.idle", {}),
  event("something.else", { toolCallId: "x" }),
  event("assistant.turn_start", {}),
  event("assistant.turn_start", {}, "agent-b"),
  event("assistant.turn_start", { aborted: true }),
  event("assistant.idle", {}, "agent-b"),
  event("assistant.idle", { aborted: true }),
  event("assistant.idle", { aborted: false }),
  event("session.compaction_complete", { success: true, outcome: "applied" }),
  event("session.compaction_complete", { success: true }),
  event("session.compaction_complete", { success: true, outcome: "rejected" }),
  event("session.compaction_complete", { success: false, outcome: "applied" }),
  event("session.compaction_complete", { success: true }, "agent-b"),
];

const routing = copilot.makeCopilotSubagentRouting();
let handler;
let ended = null;
let noticed = null;
const context = {
  runtime: {
    handleExtNotification: (_method, _schema, handle) => {
      handler = handle;
      return Effect.void;
    },
  },
  finishSubagent: (notice) => Effect.sync(() => (ended = notice)),
  markSessionCompacted: (sessionId) => Effect.sync(() => (noticed = [sessionId, "compacted"])),
  reportForegroundWork: ({ sessionId, state }) =>
    Effect.sync(() => (noticed = [sessionId, state === "running" ? "working" : "idle"])),
};
Effect.runSync(routing.registerExtensions(context));

const routed = steps.map((step) => {
  if (step.event) {
    ended = null;
    noticed = null;
    Effect.runSync(handler(step.event));
    return { event: step.event, ends: ended, notices: noticed };
  }
  return { update: step.update, becomes: routing.normalizeSessionUpdate(structuredClone(step.update)) };
});

const inputs = [
  { agent_type: "explore", prompt: "Look.", description: "Look around", model: "mini", mode: "sync" },
  { agent_type: "explore", prompt: "Look.", mode: "background" },
  { agent_type: "explore" },
  { prompt: "Look." },
  null,
];
const calls = [];
for (const rawInput of inputs) {
  for (const status of ["pending", "inProgress", "completed", "failed"]) {
    const tool = {
      toolCallId: "t",
      status,
      data: { rawInput, rawOutput: { content: "Found it." } },
    };
    calls.push({ status, rawInput, report: copilot.extractCopilotSubagentUpdate(tool) ?? null });
  }
}

fs.writeFileSync(
  `${crate}tests/fixtures/copilot.json`,
  `${JSON.stringify({ meta: copilot.copilotClientCapabilitiesMeta, steps: routed, calls }, null, 1)}\n`,
);
