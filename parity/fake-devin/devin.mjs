// A scripted stand-in for Devin as an ACP agent, which has its client run its
// commands. What a turn does is decided by a word in the prompt:
//
//   PARITY RUN    asks for a command, runs it if it may, and once more
//   PARITY RUSH   has a command run without asking first
//   PARITY HOLD   the same as RUN, with a command that goes on until it is ended
//   PARITY PLAN   asks for a plan; the first answer it offers ends the asking
//   PARITY CREW   has a subagent do something, and says a message in pieces meanwhile
//   PARITY LATE   starts a subagent that works on after the answer
//   anything else answer; a skill is told back as it was named
//
// `registry.json` is the index of the ACP Registry that both servers find.
import { createInterface } from "node:readline";

if (process.argv.includes("--version")) {
  process.stdout.write("1.0.0\n");
  process.exit(0);
}

const send = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
// Apart in time, so that both servers keep things in one order.
const pause = (ms = 150) => new Promise((resolve) => setTimeout(resolve, ms));

let sessions = 0;
let turns = 0;
let asked = 0;
let cancelled = false;
/** The terminal whose command runs. */
let current;
const waiting = new Map();
const ask = (method, params) =>
  new Promise((resolve) => {
    asked += 1;
    waiting.set(`ask-${asked}`, resolve);
    send({ id: `ask-${asked}`, method, params });
  });

/** What Devin itself says of a subagent, on the session of its thread. */
const of = (sessionId, agentId) => {
  const context = { "cognition.ai/subagent_context": { parentAgentId: agentId } };
  const update = (value) => send({ method: "session/update", params: { sessionId, update: value } });
  return {
    state: (status, meta) =>
      update({ sessionUpdate: "tool_call_update", toolCallId: `launch-${agentId}`, status, _meta: meta }),
    // The parent's own words have no `agent`.
    say: (words, message, own = false) =>
      update({
        sessionUpdate: "agent_message_chunk",
        content: { type: "text", text: words },
        _meta: { "cognition.ai/streamingMessageId": message, ...(own ? context : {}) },
      }),
    call: (sessionUpdate, more, meta = {}) => update({ sessionUpdate, ...more, _meta: { ...context, ...meta } }),
  };
};

async function launch(sessionId, agentId) {
  of(sessionId, agentId).state("in_progress", {
    "cognition.ai/subagent_started": {
      agentId,
      title: "Map the code",
      task: "Look, then reply ONE.",
      model: "SWE",
      isBackground: true,
    },
  });
  await pause();
}

async function finish(sessionId, agentId, success) {
  const { say, state } = of(sessionId, agentId);
  say("Looking ", `${agentId}-words`, true);
  await pause();
  say("around.", `${agentId}-words`, true);
  await pause();
  state(success ? "completed" : "failed", {
    "cognition.ai/subagent_completed": { agentId, success, summary: success ? "Found ONE." : "Found nothing." },
  });
}

async function crew(sessionId, agentId) {
  const { say, call } = of(sessionId, agentId);
  await launch(sessionId, agentId);
  const command = { toolCallId: `${agentId}-pwd`, title: "Tool", kind: "execute" };
  call("tool_call", { ...command, status: "in_progress", rawInput: { command: "echo seen" } });
  await pause();
  const terminal = { sessionId, ...(await ask("terminal/create", { sessionId, command: "echo seen" })).result };
  await ask("terminal/wait_for_exit", terminal);
  call("tool_call_update", {
    toolCallId: command.toolCallId,
    status: "completed",
    content: [{ type: "terminal", terminalId: terminal.terminalId }],
  });
  await ask("terminal/release", terminal);
  await pause();
  say("Mapping (command", `${agentId}-reply`);
  await pause();
  call(
    "tool_call",
    { toolCallId: `${agentId}-find`, title: "Tool", kind: "other", status: "completed", rawInput: { name: "main" } },
    { "cognition.ai/inferenceToolName": "find_symbol" },
  );
  await pause();
  say(" -> event).", `${agentId}-reply`);
  // Long enough for both servers to write what they hold back.
  await pause(2000);
  await finish(sessionId, agentId, true);
  await pause();
}

async function prompt(sessionId, text) {
  turns += 1;
  cancelled = false;
  const update = (value) => send({ method: "session/update", params: { sessionId, update: value } });
  const say = (words) =>
    update({
      sessionUpdate: "agent_message_chunk",
      messageId: `message-${turns}`,
      content: { type: "text", text: words },
    });

  /** Has a command run and shows it. `false` when it may not. */
  const run = async (toolCallId, command) => {
    const created = await ask("terminal/create", { sessionId, command });
    if (created.error) {
      update({
        sessionUpdate: "tool_call_update",
        toolCallId,
        status: "failed",
        content: [{ type: "content", content: { type: "text", text: created.error.message } }],
      });
      await pause();
      say(`It did not run: ${created.error.message}`);
      return;
    }
    const terminal = { sessionId, terminalId: created.result.terminalId };
    current = terminal;
    const content = [{ type: "terminal", terminalId: terminal.terminalId }];
    // What it writes at once is there.
    await pause();
    update({ sessionUpdate: "tool_call_update", toolCallId, status: "in_progress", content });
    const ended = (await ask("terminal/wait_for_exit", terminal)).result;
    current = undefined;
    const output = (await ask("terminal/output", terminal)).result;
    await ask("terminal/release", terminal);
    if (cancelled) {
      update({ sessionUpdate: "tool_call_update", toolCallId, status: "failed", content });
      await pause();
      return;
    }
    update({
      sessionUpdate: "tool_call_update",
      toolCallId,
      status: ended.exitCode === 0 ? "completed" : "failed",
      content,
    });
    await pause();
    say(`It ended: ${JSON.stringify(ended)} ${JSON.stringify(output)}`);
  };
  const call = async (toolCallId, command) => {
    update({
      sessionUpdate: "tool_call",
      toolCallId,
      title: command,
      kind: "execute",
      status: "pending",
      rawInput: { command },
    });
    await pause();
  };
  const permission = async (toolCall, options) => {
    const answer = await ask("session/request_permission", { sessionId, toolCall, options });
    return answer.result?.outcome?.optionId ?? "nothing";
  };
  const COMMAND = [
    { optionId: "always", kind: "allow_always", name: "Always allow" },
    { optionId: "once", kind: "allow_once", name: "Allow once" },
    { optionId: "no", kind: "reject_once", name: "Reject" },
  ];
  const id = (what) => `${what}-${turns}`;

  if (text.includes("PARITY RUN") || text.includes("PARITY HOLD")) {
    const command = text.includes("PARITY RUN")
      ? "printf 'one\\ntwo\\n'; pwd | sed 's/.*\\///'; exit 3"
      : "echo begun; exec sleep 300";
    await call(id("command"), command);
    const answer = await permission({ toolCallId: id("command"), title: command, kind: "execute" }, COMMAND);
    await pause();
    // Also when it was told not to: the client is to know better.
    await run(id("command"), command);
    if (text.includes("PARITY RUN") && answer !== "no") {
      await pause();
      await call(id("second"), "echo again");
      await run(id("second"), "echo again");
    }
  } else if (text.includes("PARITY RUSH")) {
    await call(id("command"), "echo unasked");
    await run(id("command"), "echo unasked");
  } else if (text.includes("PARITY PLAN")) {
    const answer = await permission({ toolCallId: id("plan"), title: "Leave plan mode", kind: "switch_mode" }, [
      { optionId: "plan_bypass", kind: "allow_once", name: "Yes, and do not ask again" },
      { optionId: "plan_accept_edits", kind: "allow_once", name: "Yes" },
      { optionId: "plan_reject", kind: "reject_once", name: "No" },
    ]);
    say(`The plan: ${answer}`);
  } else if (text.includes("PARITY CREW")) {
    await crew(sessionId, id("crew"));
  } else if (text.includes("PARITY LATE")) {
    await launch(sessionId, id("late"));
    say("It works on.");
    setTimeout(() => finish(sessionId, id("late"), false), 1500);
  } else if (text.includes("review")) {
    say(`A skill: ${text}`);
  } else {
    say("Hello from Devin.");
  }
  await pause();
  return cancelled ? "cancelled" : "end_turn";
}

for await (const line of createInterface({ input: process.stdin })) {
  if (!line.trim()) continue;
  const message = JSON.parse(line);
  const { id, method, params } = message;
  if (method === undefined) {
    waiting.get(id)?.(message);
    waiting.delete(id);
    continue;
  }
  const reply = (result) => send({ id, result });
  if (method === "initialize") {
    reply({
      protocolVersion: 1,
      agentCapabilities: { loadSession: true, mcpCapabilities: { http: true } },
      agentInfo: { name: "devin", version: "1.0.0" },
      authMethods: [],
    });
  } else if (method === "session/new") {
    sessions += 1;
    // Each thread has a process of its own.
    const sessionId = `devin-${process.env.T3CODE_THREAD_ID ?? "no-thread"}-${sessions}`;
    reply({ sessionId });
    const availableCommands = [
      { name: "review", description: "Reviews.", _meta: { "cognition.ai/category": "Skills" } },
      { name: "status", description: "Says how it is." },
    ];
    send({
      method: "session/update",
      params: { sessionId, update: { sessionUpdate: "available_commands_update", availableCommands } },
    });
  } else if (method === "session/load") {
    reply({});
  } else if (method === "session/cancel") {
    cancelled = true;
    // Upstream leaves that to the agent.
    if (current) ask("terminal/kill", current);
  } else if (method === "session/prompt") {
    const text = params.prompt.map((block) => block.text ?? "").join("\n");
    prompt(params.sessionId, text).then((stopReason) => reply({ stopReason }));
  } else if (id !== undefined) {
    reply({});
  }
}
