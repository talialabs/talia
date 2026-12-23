// An ACP agent of version 2 that is added by its command, and does what the
// words of a prompt ask for. It says itself when it works and is idle.
//
//   PARITY TERMINAL   a command in a terminal of its own, shown in pieces
//   PARITY LEAVE      the reply is over with a terminal left running, which
//                     exits a little later
//   PARITY WAKE       after the reply it goes on by itself
//   PARITY CHILD      a subagent in a session of its own, which works on after
//                     the reply and asks for a turn again
//   PARITY TASKS      Claude's own way with subagents: `Agent` and `Task` calls
//   PARITY HELPER     a subagent that works on until the turn is cancelled
//   PARITY CARRY      that subagent ends, with a call it leaves open
//   PARITY MORE       that subagent, over by now, is given more
import { createInterface } from "node:readline";

const send = (message) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...message })}\n`);
const later = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const base64 = (text) => Buffer.from(text).toString("base64");
let turns = 0;
// The session whose turn waits for its cancel.
let held;

async function prompt(sessionId, content) {
  const turn = ++turns;
  const text = content.map((block) => block.text ?? "").join("\n");
  // Each on its own, a little apart: what a server makes of updates that come
  // together depends on how they arrive.
  let apart = 120;
  let written = Promise.resolve();
  const write = (session, value) => {
    written = written.then(async () => {
      send({ method: "session/update", params: { sessionId: session, update: value } });
      await later(apart);
    });
  };
  const update = (value) => write(sessionId, value);
  const say = (words, messageId) =>
    update({ sessionUpdate: "agent_message_chunk", messageId, content: { type: "text", text: words } });
  const idle = (more = {}) =>
    update({ sessionUpdate: "state_update", state: "idle", stopReason: "end_turn", ...more });
  update({ sessionUpdate: "user_message", messageId: `u${turn}`, content });
  update({ sessionUpdate: "state_update", state: "running" });
  await later(100);

  const helper = "parity-helper";
  const help = (value) => write(helper, value);
  const words = (messageId, more) =>
    help({ sessionUpdate: "agent_message_chunk", messageId, content: { type: "text", text: more } });
  // Gives the helper work: its card, what it is asked, and the parent's mirror of that.
  const give = (task) => {
    const delegated = {
      sessionUpdate: "session_message",
      messageId: `h${turn}`,
      senderSessionId: sessionId,
      recipientSessionId: helper,
      content: [{ type: "text", text: task }],
    };
    update({ sessionUpdate: "subagent_update", sessionId: helper, title: "Helper", state: { state: "running" } });
    help(delegated);
    update(delegated);
  };
  const helped = () => {
    const over = { state: "idle", stopReason: "end_turn" };
    help({ sessionUpdate: "state_update", ...over });
    update({ sessionUpdate: "subagent_update", sessionId: helper, state: over });
  };

  if (text.includes("PARITY CARRY")) {
    words("count", "Twelve.");
    helped();
    say("The helper is done.", `m${turn}`);
    idle();
  } else if (text.includes("PARITY MORE")) {
    give("Count them again.");
    // Under the id of its first words.
    words("count", "Still twelve.");
    helped();
    say("It counted again.", `m${turn}`);
    idle();
  } else if (text.includes("PARITY HELPER")) {
    give("Count the files.");
    words("count", "Counting. ");
    help({ sessionUpdate: "tool_call_update", toolCallId: "count", kind: "execute", title: "ls",
      status: "in_progress" });
    say("The helper counts.", `m${turn}`);
    held = sessionId;
  } else if (text.includes("PARITY TASKS")) {
    const call = (toolCallId, more) => update({ sessionUpdate: "tool_call_update", toolCallId, ...more });
    // The call is told of before its input is.
    call("task-1", { name: "Agent", kind: "think", title: "Task", status: "pending" });
    await later(100);
    call("task-1", {
      status: "in_progress",
      rawInput: { prompt: "Count the files.", description: "Count files" },
    });
    await later(100);
    call("task-1", {
      status: "completed",
      content: [{ type: "content", content: { type: "text", text: "Twelve." } }],
    });
    call("task-2", { name: "Task", kind: "think", title: "Task", status: "pending" });
    call("task-2", {
      status: "completed",
      rawInput: { prompt: "Watch the build.", model: "haiku", run_in_background: true },
    });
    // One whose input never comes is a call like any other.
    call("task-3", { name: "Agent", kind: "think", title: "Task", status: "pending" });
    call("task-3", { status: "failed" });
    say("Both are on their way.", `m${turn}`);
    idle();
  } else if (text.includes("PARITY CHILD")) {
    const child = "parity-child";
    const childUpdate = (value) => write(child, value);
    const state = (more) =>
      update({ sessionUpdate: "subagent_update", sessionId: child, state: more });
    const delegated = {
      sessionUpdate: "session_message",
      messageId: `d${turn}`,
      senderSessionId: sessionId,
      recipientSessionId: child,
      content: [{ type: "text", text: "Read the sources and report." }],
    };
    update({
      sessionUpdate: "subagent_update",
      sessionId: child,
      title: "Reader",
      state: { state: "running" },
    });
    childUpdate(delegated);
    // The parent's session mirrors it.
    update(delegated);
    childUpdate({
      sessionUpdate: "tool_call_update",
      toolCallId: "read",
      kind: "read",
      title: "Read the sources",
      status: "completed",
    });
    childUpdate({
      sessionUpdate: "agent_message_chunk",
      messageId: "c1",
      content: { type: "text", text: "Half read." },
    });
    await later(300);
    say("The reader is at it.", `m${turn}`);
    idle();
    await later(2500);
    childUpdate({
      sessionUpdate: "agent_message_chunk",
      messageId: "c2",
      content: { type: "text", text: "All read: nothing is wrong." },
    });
    childUpdate({ sessionUpdate: "state_update", state: "idle", stopReason: "end_turn" });
    state({ state: "idle", stopReason: "end_turn" });
  } else if (text.includes("PARITY TERMINAL")) {
    // A running command is told again with every piece of its output, and a
    // client that is behind gets only the newest of one thing. Both servers
    // drop a running snapshot from the live stream so (within 50 ms; talia also
    // while the last chunk is on its way), and on a loaded machine either did.
    apart = 400;
    update({
      sessionUpdate: "tool_call_update",
      toolCallId: "build",
      kind: "execute",
      title: "Build",
      status: "in_progress",
      content: [{ type: "terminal", terminalId: "t-build" }],
    });
    update({
      sessionUpdate: "terminal_update",
      terminalId: "t-build",
      command: "make all",
      cwd: process.cwd(),
    });
    update({ sessionUpdate: "terminal_output_chunk", terminalId: "t-build", data: base64("compiling\n") });
    await later(300);
    update({ sessionUpdate: "terminal_output_chunk", terminalId: "t-build", data: base64("linked\n") });
    update({ sessionUpdate: "terminal_update", terminalId: "t-build", exitStatus: { exitCode: 0 } });
    update({ sessionUpdate: "tool_call_update", toolCallId: "build", status: "completed" });
    // One that no call names, and a call whose output comes in pieces.
    update({
      sessionUpdate: "terminal_update",
      terminalId: "t-lint",
      command: "make lint",
      output: { data: base64("two warnings\n") },
      exitStatus: { exitCode: 2 },
    });
    update({
      sessionUpdate: "tool_call_update",
      toolCallId: "search",
      kind: "search",
      title: "Search",
      status: "in_progress",
    });
    for (const found of ["one match", " and another"]) {
      update({
        sessionUpdate: "tool_call_content_chunk",
        toolCallId: "search",
        content: { type: "content", content: { type: "text", text: found } },
      });
    }
    update({ sessionUpdate: "tool_call_update", toolCallId: "search", status: "completed" });
    say("Built.", `m${turn}`);
    idle({ usage: { totalTokens: 30, inputTokens: 20, outputTokens: 10 } });
  } else if (text.includes("PARITY LEAVE")) {
    update({ sessionUpdate: "terminal_update", terminalId: "t-serve", command: "make serve" });
    say("The server is up.", `m${turn}`);
    idle({ background: [{ type: "terminal", terminalId: "t-serve" }] });
    await later(2500);
    update({ sessionUpdate: "terminal_update", terminalId: "t-serve", exitStatus: { exitCode: 0 } });
  } else if (text.includes("PARITY WAKE")) {
    say("I will look again.", `m${turn}`);
    idle();
    await later(3000);
    update({ sessionUpdate: "state_update", state: "running" });
    // A paragraph of its own, which upstream writes at once: a half line is
    // written only if nothing follows for 800 ms, which a loaded server makes
    // chance. The pause keeps both halves from reaching it together.
    say("I looked.\n\n", `w${turn}`);
    await later(6000);
    say("all is well.", `w${turn}`);
    idle();
  } else {
    say(`You said: ${text.split("\n").at(-1)}`, `m${turn}`);
    idle();
  }
}

createInterface({ input: process.stdin }).on("line", (line) => {
  const { id, method, params } = JSON.parse(line);
  const reply = (result) => send({ id, result });
  if (method === "initialize") {
    reply({ protocolVersion: 2, info: { name: "parity-v2", version: "1" }, capabilities: { session: {} } });
  } else if (method === "session/new") {
    reply({ sessionId: "parity-session", configOptions: [] });
  } else if (method === "session/resume") {
    reply({ configOptions: [] });
  } else if (method === "session/set_config_option") {
    reply({ configOptions: [] });
  } else if (method === "session/prompt") {
    reply({});
    void prompt(params.sessionId, params.prompt);
  } else if (method === "session/cancel" && held !== undefined) {
    const update = { sessionUpdate: "state_update", state: "idle", stopReason: "cancelled" };
    send({ method: "session/update", params: { sessionId: held, update } });
    held = undefined;
  } else if (id !== undefined && method !== undefined) {
    reply({});
  }
});
