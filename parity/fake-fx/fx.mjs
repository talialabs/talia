// A scripted stand-in for `fx`: what the status check asks of it, and an ACP
// agent. What a turn does is decided by a word in the prompt, as for the fake
// `claude`:
//
//   PARITY TOOL   ask permission to run a command, then report the answer
//   PARITY SUB    have a subagent do something and report
//   PARITY HOLD   start a command, then wait to be cancelled
//   PARITY STEER  say something, wait for a message into the turn, and answer it
//   anything else answer in two pieces
//
// It is signed in to the gateway and to a Codex subscription. In a parity
// sandbox it keeps what it was asked in `fx.log`.
import { appendFileSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";

const [command] = process.argv.slice(2);
const kept = process.env.PARITY_SANDBOX;
const say = (value) => process.stdout.write(`${JSON.stringify(value)}\n`);
const later = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const LEVELS = ["auto", "low", "medium", "high", "xhigh", "max"];
const backends = {
  gateway: {
    auth: "vercel",
    models: [
      { id: "anthropic/claude-opus-5.5", name: "Claude Opus 5.5", efforts: LEVELS },
      { id: "anthropic/claude-sonnet-5.5", name: "Claude Sonnet 5.5", efforts: ["low", "high"] },
    ],
  },
  codex: { auth: "chatgpt", models: [{ id: "gpt-6.1-sol", name: "GPT 6.1 Sol", efforts: LEVELS }] },
};

if (command === "--version") {
  process.stdout.write("fx 0.0.18\n");
} else if (command === "status") {
  const backend = backends[process.env.FX_PROVIDER ?? "gateway"];
  say({
    auth: backend?.auth ?? "missing",
    model: backend?.models[0].id,
    modes: ["auto", "ask", "full-access"].map((id) => ({ id })),
  });
} else if (command === "models") {
  const models = backends[process.env.FX_PROVIDER ?? "gateway"]?.models ?? [];
  say({ ids: models.map((model) => model.id), models });
} else if (command === "acp") {
  await agent();
} else {
  process.stderr.write(`fake fx: unsupported command ${command}\n`);
  process.exit(2);
}

/** Sessions are numbered across the processes of one sandbox. */
function sessionId() {
  if (!kept) return `fx-session-${process.pid}`;
  const file = join(kept, "fx.sessions");
  const next = existsSync(file) ? Number(readFileSync(file, "utf8")) + 1 : 1;
  writeFileSync(file, String(next));
  return `fx-session-${next}`;
}

async function agent() {
  const send = (message) => say({ jsonrpc: "2.0", ...message });
  const log = (entry) => {
    if (kept) appendFileSync(join(kept, "fx.log"), `${JSON.stringify(entry)}\n`);
  };
  const state = { provider: "gateway", model: backends.gateway.models[0].id, mode: "ask", effort: "auto" };
  const select = (id, category, values) => ({
    id,
    name: id,
    category,
    type: "select",
    currentValue: state[id],
    options: values.map((value) => ({ value, name: value })),
  });
  const config = () => [
    select("provider", "model", Object.keys(backends)),
    select("model", "model", backends[state.provider].models.map((model) => model.id)),
    select("mode", "mode", ["auto", "ask", "full-access"]),
    select("effort", "thought_level", LEVELS),
  ];
  const modes = () => ({
    currentModeId: "ask",
    availableModes: ["auto", "ask", "full-access"].map((id) => ({ id, name: id })),
  });

  const answers = new Map();
  let asked = 0;
  const ask = (method, params) => {
    const id = `ask-${(asked += 1)}`;
    send({ id, method, params });
    return new Promise((resolve) => answers.set(id, resolve));
  };
  let cancel = () => {};
  let steer;
  let turn = 0;
  let running = Promise.resolve();

  async function prompt(session, text) {
    turn += 1;
    const update = (value) => send({ method: "session/update", params: { sessionId: session, update: value } });
    const messageId = `message-${turn}`;
    const tell = (words) =>
      update({ sessionUpdate: "agent_message_chunk", messageId, content: { type: "text", text: words } });
    const content = (words) => [{ type: "content", content: { type: "text", text: words } }];
    const toolCallId = `call-${turn}`;
    if (text.includes("PARITY TOOL")) {
      const toolCall = { toolCallId, title: "touch fx.txt", kind: "execute", rawInput: { command: "touch fx.txt" } };
      update({ sessionUpdate: "tool_call", ...toolCall, status: "pending" });
      const options = [
        { optionId: "once", name: "Allow once", kind: "allow_once" },
        { optionId: "always", name: "Always allow", kind: "allow_always" },
        { optionId: "no", name: "Deny", kind: "reject_once" },
      ];
      const answer = await ask("session/request_permission", { sessionId: session, toolCall, options });
      const allowed = ["once", "always"].includes(answer.result?.outcome?.optionId);
      update({
        sessionUpdate: "tool_call_update",
        toolCallId,
        status: allowed ? "completed" : "failed",
        content: content(allowed ? "done" : "refused"),
      });
      tell(allowed ? "fx ran it." : "fx did not run it.");
    } else if (text.includes("PARITY SUB")) {
      update({
        sessionUpdate: "tool_call",
        toolCallId,
        name: "subagent",
        title: "Subagent · read",
        kind: "other",
        status: "pending",
        rawInput: { action: "run", task: "Read the files" },
      });
      update({ sessionUpdate: "tool_call_update", toolCallId, status: "in_progress" });
      update({
        sessionUpdate: "tool_call_update",
        toolCallId,
        status: "completed",
        content: content(JSON.stringify({ ok: true, result: "Two files read." })),
      });
      tell("The subagent read two files.");
    } else if (text.includes("PARITY HOLD")) {
      tell("fx is holding.");
      // Apart in time, so that both servers keep them in this order.
      await later(200);
      const toolCall = { toolCallId, title: "sleep 600", kind: "execute", rawInput: { command: "sleep 600" } };
      update({ sessionUpdate: "tool_call", ...toolCall, status: "in_progress" });
      await new Promise((resolve) => (cancel = resolve));
      // What Stop does of its own is over before fx says how the command ended.
      await later(300);
      update({ sessionUpdate: "tool_call_update", toolCallId, status: "failed", content: content("Cancelled") });
      await later(300);
      return "cancelled";
    } else if (text.includes("PARITY STEER")) {
      tell("fx is working.");
      const more = await new Promise((resolve) => (steer = resolve));
      tell(`\n\nIt also heard: ${more}`);
    } else {
      tell("Hello from fx.\n\n");
      tell(`It runs ${state.model} on ${state.provider}.`);
    }
    return "end_turn";
  }

  for await (const line of createInterface({ input: process.stdin })) {
    if (!line.trim()) continue;
    const { id, method, params, result, error } = JSON.parse(line);
    if (method === undefined) {
      log({ answer: result ?? error });
      answers.get(id)?.({ result, error });
      continue;
    }
    // MCP servers carry the port and token of this run.
    const { mcpServers: _servers, ...shown } = params ?? {};
    log({ method, params: shown });
    const reply = (value) => send({ id, result: value });
    if (method === "initialize") {
      reply({
        protocolVersion: 1,
        agentCapabilities: {
          loadSession: true,
          promptCapabilities: { image: true, embeddedContext: true },
          mcpCapabilities: { http: true },
          sessionCapabilities: { close: {} },
          _meta: { fx: { steering: true } },
        },
        agentInfo: { name: "fx", title: "fx", version: "0.0.18" },
        authMethods: [],
      });
    } else if (method === "session/new") {
      reply({ sessionId: sessionId(), configOptions: config(), modes: modes() });
    } else if (method === "session/load") {
      reply({ configOptions: config(), modes: modes() });
    } else if (method === "session/set_config_option") {
      state[params.configId] = params.value;
      if (params.configId === "provider") state.model = backends[params.value].models[0].id;
      reply({ configOptions: config() });
    } else if (method === "session/cancel") {
      cancel();
    } else if (method === "session/prompt") {
      const text = params.prompt.map((block) => block.text ?? "").join("\n");
      if (params._meta?.fx?.steer && steer) {
        // A message into the turn is answered when the turn is, after it.
        steer(params.prompt.at(-1).text ?? "");
        steer = undefined;
        running = running.then(() => reply({ stopReason: "end_turn" }));
      } else {
        running = prompt(params.sessionId, text).then((stopReason) => reply({ stopReason }));
      }
    } else if (id !== undefined) {
      reply({});
    }
  }
}
