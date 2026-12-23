// A scripted stand-in for GitHub Copilot as an ACP agent. What a turn does is
// decided by a word in the prompt:
//
//   PARITY SUBS   two subagents, one waited for and one in the background, both
//                 over before the reply is
//   PARITY LATE   a background subagent that fails after the reply is over
//   PARITY HOLD   the reply is over and the prompt stays open, as with an
//                 async shell (github/copilot-cli#5293)
//   PARITY WAKE   a background agent finishes after the reply, which wakes the
//                 thread
//   PARITY COMPACT  the history is summarised
//   PARITY WHAT   says whether the prompt came with instructions around it
//   anything else answer
//
// Its subagents are named as the real one names them: a call starts each, the
// text and calls come on the thread's own session, and notifications it sends
// when asked say whose they are.
import { createInterface } from "node:readline";

const send = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
const later = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const META = "github.com/copilot";

if (process.argv.includes("--version")) {
  process.stdout.write("1.0.114\n");
  process.exit(0);
}

let sessions = 0;
let turns = 0;

async function prompt(sessionId, text) {
  turns += 1;
  const update = (value) => send({ method: "session/update", params: { sessionId, update: value } });
  const event = async (type, data, agentId) => {
    send({
      method: `${META}/sessionEvent`,
      params: { sessionId, type, data, ...(agentId ? { agentId } : {}) },
    });
  };
  const chunk = (words, agentId, messageId = `message-${turns}`) =>
    update({
      sessionUpdate: "agent_message_chunk",
      messageId,
      content: { type: "text", text: words },
      ...(agentId ? { _meta: { [META]: { agentId } } } : {}),
    });
  // The piece is told twice: by the notification, which says whose, and then
  // in the update.
  const say = async (words, { task, agentId, messageId } = {}) => {
    await event(
      "assistant.message_delta",
      { deltaContent: words, ...(task ? { parentToolCallId: task } : {}) },
      agentId,
    );
    chunk(words, agentId, messageId);
  };
  // Apart in time, so that both servers keep things in one order.
  const pause = () => later(150);
  const launch = async (toolCallId, description, mode) => {
    update({
      sessionUpdate: "tool_call",
      toolCallId,
      title: description,
      kind: "other",
      status: "pending",
      rawInput: { description, prompt: `${description}.`, agent_type: "explore", mode, model: "mini" },
    });
    await pause();
  };
  const done = async (toolCallId, content) => {
    update({ sessionUpdate: "tool_call_update", toolCallId, status: "completed", rawOutput: { content } });
    await pause();
  };
  const call = async (toolCallId, title, kind, status, agentId) => {
    update({
      sessionUpdate: "tool_call",
      toolCallId,
      title,
      kind,
      status,
      rawInput: { path: "a.txt" },
      _meta: { [META]: { agentId } },
    });
    await pause();
  };

  await event("assistant.turn_start", {});
  if (text.includes("PARITY SUBS")) {
    await say("Launching. ");
    await pause();
    await launch("task-a", "Describe a.txt", "sync");
    await launch("task-bg", "List the directory", "background");
    await event("subagent.started", { toolCallId: "task-a" }, "agent-a");
    await event("subagent.started", { toolCallId: "task-bg" }, "agent-bg");
    await done("task-bg", "Agent started in background with agent_id: agent-bg.");
    await call("view-a", "Viewing a.txt", "read", "completed", "agent-a");
    await event("tool.execution_start", { toolCallId: "grep-a", toolName: "grep" }, "agent-a");
    await call("grep-a", "Searching a.txt", "read", "completed", "agent-a");
    await say("a.txt says", { task: "task-a", messageId: "a-1" });
    await pause();
    await say(" hello.", { task: "task-a", messageId: "a-1" });
    await pause();
    await done("task-a", "a.txt says hello.");
    await event("subagent.completed", { toolCallId: "task-a" }, "agent-a");
    await call("view-bg", "Viewing b.txt", "read", "in_progress", "agent-bg");
    await say("Two files.", { agentId: "agent-bg", messageId: "bg-1" });
    await pause();
    await event("subagent.completed", { toolCallId: "task-bg" }, "agent-bg");
    await pause();
    await say("All done.");
  } else if (text.includes("PARITY LATE")) {
    await launch("task-late", "Watch the build", "background");
    await event("subagent.started", { toolCallId: "task-late" }, "agent-late");
    await done("task-late", "Agent started in background with agent_id: agent-late.");
    await say("It runs in the background.");
    await pause();
    setTimeout(() => event("subagent.failed", { toolCallId: "task-late", error: "The build broke." }, "agent-late"), 1500);
  } else if (text.includes("PARITY HOLD")) {
    update({
      sessionUpdate: "tool_call",
      toolCallId: "shell-1",
      title: "sleep 120",
      kind: "execute",
      status: "completed",
      rawInput: { command: "sleep 120", mode: "async" },
    });
    await pause();
    await say("It serves.");
    await pause();
    await event("assistant.idle", {});
    return new Promise(() => {});
  } else if (text.includes("PARITY WAKE")) {
    await say("Agents are still working.");
    setTimeout(async () => {
      turns += 1;
      await event("assistant.turn_start", {});
      await pause();
      update({
        sessionUpdate: "tool_call",
        toolCallId: "read-agent-1",
        title: "read_agent",
        kind: "other",
        status: "completed",
        rawInput: { agent_id: "agent-1" },
      });
      await pause();
      await say("Agent 1 finished.");
      await pause();
      await event("assistant.idle", {});
    }, 1500);
  } else if (text.includes("PARITY COMPACT")) {
    await say("Summarised.");
    await pause();
    await event("session.compaction_complete", { success: true, outcome: "applied" });
  } else if (text.includes("PARITY WHAT")) {
    await say(text.startsWith("PARITY WHAT") ? "Without instructions." : "With instructions.");
  } else {
    await say("Hello from Copilot.");
  }
  await event("assistant.idle", {});
  return "end_turn";
}

const config = () => [
  {
    id: "model",
    name: "Model",
    category: "model",
    type: "select",
    currentValue: "gpt-6",
    options: [{ value: "gpt-6", name: "GPT 6" }],
  },
];

for await (const line of createInterface({ input: process.stdin })) {
  if (!line.trim()) continue;
  const { id, method, params } = JSON.parse(line);
  if (method === undefined) continue;
  const reply = (result) => send({ id, result });
  if (method === "initialize") {
    reply({
      protocolVersion: 1,
      agentCapabilities: { loadSession: true, mcpCapabilities: { http: true } },
      agentInfo: { name: "Copilot", version: "1.0.114" },
      authMethods: [],
    });
  } else if (method === "session/new") {
    sessions += 1;
    reply({ sessionId: `copilot-session-${sessions}`, configOptions: config() });
  } else if (method === "session/load") {
    reply({ configOptions: config() });
  } else if (method === "session/set_config_option") {
    reply({ configOptions: config() });
  } else if (method === "session/prompt") {
    const text = params.prompt.map((block) => block.text ?? "").join("\n");
    prompt(params.sessionId, text).then((stopReason) => reply({ stopReason }));
  } else if (id !== undefined) {
    reply({});
  }
}
