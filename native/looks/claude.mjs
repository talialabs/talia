// A scripted `claude` for the pictures: what a turn does is the list of steps turns.mjs has for its
// prompt. It speaks the stream-JSON protocol as parity/fake-claude does. `{ wait: seconds }` moves
// the server's clock forward, so that a turn takes as long as it says.
import { randomUUID } from "node:crypto";
import { closeSync, openSync, readFileSync, readSync, writeFileSync, writeSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";

import { BOARD, MEDIA, THREADS } from "./turns.mjs";

const args = process.argv.slice(2);
const flag = (name) => {
  const inline = args.find((a) => a.startsWith(`${name}=`));
  if (inline) return inline.slice(name.length + 1);
  const index = args.indexOf(name);
  return index < 0 ? undefined : args[index + 1];
};
if (args.includes("--version") || args[0] === "version") {
  console.log("2.1.300 (Claude Code)");
  process.exit(0);
}
if (args[0] === "auth") {
  if (args[1] === "status") console.log(JSON.stringify({ loggedIn: true, authMethod: "claude.ai" }));
  process.exit(0);
}
const send = (frame) => process.stdout.write(`${JSON.stringify(frame)}\n`);

// Titles and branch names are written by a call of their own.
if (flag("--output-format") === "json" && flag("--json-schema")) {
  let asked = "";
  for await (const chunk of process.stdin) asked += chunk;
  const thread = [BOARD, MEDIA, ...THREADS].find(({ prompt }) => asked.includes(prompt));
  const schema = JSON.parse(flag("--json-schema"));
  const output = {};
  for (const name of Object.keys(schema.properties ?? {})) output[name] = thread?.title ?? "Harbour work";
  send({ type: "result", subtype: "success", is_error: false, structured_output: output });
  process.exit(0);
}

const session = flag("--session-id") ?? flag("--resume") ?? randomUUID();
let model = flag("--model") ?? "claude-opus-5-5";
let permissionMode = flag("--permission-mode") ?? "default";
let initialized = false;
let count = 0;
let held = false;
const pending = new Map();
const usage = { input_tokens: 2, cache_creation_input_tokens: 0, cache_read_input_tokens: 0, output_tokens: 8 };
const envelope = (frame) => send({ ...frame, session_id: session, uuid: frame.uuid ?? randomUUID() });
const system = (subtype, fields) => envelope({ type: "system", subtype, ...fields });
const stream = (event) => envelope({ type: "stream_event", event, parent_tool_use_id: null });
const nextId = (prefix) => `${prefix}_${session.slice(0, 8)}_${(count += 1)}`;
// The server records the parts of a turn side by side: a pause keeps their order.
const beat = () => delay(120);

// What a CLI says that hands on the apps of the person's MCP servers.
const APPS = ["mcp_tool_ui_meta_v1", "mcp_read_resource_v1", "mcp_call_result_not_for_model_v1"];
const BOARD_SERVER = {
  name: "board",
  status: "connected",
  tools: [
    { name: "show", annotations: { readOnly: true }, _meta: { ui: { resourceUri: "ui://board/page" } } },
    { name: "tide", annotations: { readOnly: true } },
  ],
};
let board = false;

/** How the agent of this thread reaches the server's tools, for agent.mjs. */
let thread;
let mcpServers;
function tellTools() {
  if (process.env.LOOKS_AGENT && thread && mcpServers)
    writeFileSync(join(process.env.LOOKS_AGENT, `${thread}.json`), JSON.stringify({ mcpServers }), { mode: 0o600 });
}

/** Moves the server's clock (clock.c reads the same file). */
function advance(seconds) {
  const path = process.env.LOOKS_CLOCK;
  if (!path) return;
  const file = openSync(path, "r+");
  const bytes = Buffer.alloc(8);
  readSync(file, bytes, 0, 8, 0);
  bytes.writeBigInt64LE(bytes.readBigInt64LE() + BigInt(seconds));
  writeSync(file, bytes, 0, 8, 0);
  closeSync(file);
}

/** One assistant message with one block, streamed and then whole. */
async function block(content, deltas, stopReason) {
  const id = nextId("msg");
  const empty =
    content.type === "text" ? { type: "text", text: "" } : content.type === "thinking" ? { type: "thinking", thinking: "" } : { ...content, input: {} };
  stream({ type: "message_start", message: { model, id, type: "message", role: "assistant", content: [], stop_reason: null, stop_sequence: null, usage } });
  stream({ type: "content_block_start", index: 0, content_block: empty });
  for (const delta of deltas) stream({ type: "content_block_delta", index: 0, delta });
  const message = { model, id, type: "message", role: "assistant", content: [content], stop_reason: null, stop_sequence: null, usage };
  envelope({ type: "assistant", message, parent_tool_use_id: null });
  stream({ type: "content_block_stop", index: 0 });
  stream({ type: "message_delta", delta: { stop_reason: stopReason, stop_sequence: null }, usage });
  stream({ type: "message_stop" });
  await beat();
}
const use = (tool) => {
  const id = nextId("toolu");
  const content = { type: "tool_use", id, name: tool.name, input: tool.input };
  return block(content, [{ type: "input_json_delta", partial_json: JSON.stringify(tool.input) }], "tool_use").then(() => id);
};
const toolResult = (id, content, isError) => {
  const message = { role: "user", content: [{ type: "tool_result", tool_use_id: id, content, is_error: isError }] };
  envelope({ type: "user", message, parent_tool_use_id: null });
};
function request(body) {
  const request_id = randomUUID();
  send({ type: "control_request", request_id, request: body });
  return new Promise((resolve) => pending.set(request_id, resolve));
}
function finish(result, error) {
  envelope({
    type: "result",
    subtype: error ? "error_during_execution" : "success",
    is_error: Boolean(error),
    ...(error ? { errors: [error] } : { result }),
    duration_ms: 100,
    duration_api_ms: 50,
    num_turns: 1,
    stop_reason: error ? null : "end_turn",
    total_cost_usd: 0.001,
    usage,
    modelUsage: {},
    permission_denials: [],
  });
  system("session_state_changed", { state: "idle" });
}

async function turn(prompt) {
  const script = [BOARD, MEDIA, ...THREADS].find((thread) => thread.prompt === prompt);
  thread = script?.id;
  tellTools();
  board ||= script === BOARD;
  await beat();
  system("session_state_changed", { state: "running" });
  if (!initialized) {
    system("init", { cwd: process.cwd(), tools: ["Bash", "Read", "Edit"], mcp_servers: [], model, permissionMode, slash_commands: [], apiKeySource: "none", claude_code_version: "2.1.300", ...(script === BOARD ? { capabilities: APPS } : {}), output_style: "default", agents: [], skills: [], plugins: [] });
    initialized = true;
  }
  await beat();
  let said = "";
  for (const step of script?.steps ?? [{ say: "I have no script for that." }]) {
    if (step.say) {
      said = step.say;
      await block({ type: "text", text: step.say }, [{ type: "text_delta", text: step.say }], "end_turn");
    } else if (step.think) {
      await block({ type: "thinking", thinking: step.think, signature: "x" }, [{ type: "thinking_delta", thinking: step.think }], null);
    } else if (step.wait) {
      advance(step.wait);
      await beat();
    } else if (step.tool) {
      const id = await use(step.tool);
      await beat();
      toolResult(id, step.result, Boolean(step.error));
      await beat();
    } else if (step.ask) {
      const id = await use(step.ask);
      await request({ subtype: "can_use_tool", tool_name: step.ask.name, display_name: step.ask.name, input: step.ask.input, description: step.ask.input.description, tool_use_id: id });
      return;
    } else if (step.hold) {
      held = true;
      return;
    } else if (step.fail) {
      finish("", step.fail);
      return;
    }
  }
  finish(said);
}

function control(frame) {
  const { subtype } = frame.request;
  let response = {};
  if (subtype === "initialize") {
    response = {
      commands: [],
      agents: [],
      output_style: "default",
      available_output_styles: ["default"],
      models: [{ value: "default", displayName: "Default", description: "The model of the pictures" }],
      account: { email: "keeper@example.com", subscriptionType: "max", apiProvider: "firstParty" },
      pid: process.pid,
    };
  } else if (subtype === "set_permission_mode") {
    permissionMode = frame.request.mode;
    response = { mode: permissionMode };
  } else if (subtype === "set_model") {
    model = frame.request.model ?? model;
  } else if (subtype === "mcp_set_servers") {
    mcpServers = frame.request.servers;
    tellTools();
    response = { added: Object.keys(frame.request.servers ?? {}), removed: [], errors: {} };
  } else if (subtype === "mcp_status") {
    response = { mcpServers: board ? [BOARD_SERVER] : [] };
  } else if (subtype === "mcp_read_resource" && board) {
    const text = readFileSync(new URL("board.html", import.meta.url), "utf8");
    response = { contents: [{ uri: frame.request.uri, mimeType: "text/html;profile=mcp-app", text }] };
  } else if (subtype === "mcp_call" && board) {
    response = { content: [{ type: "text", text: "high water at noon" }] };
  } else if (subtype === "list_permission_rules" && board) {
    response = { state: { rules: [] } };
  } else if (subtype === "interrupt") {
    response = { still_queued: [] };
  }
  send({ type: "control_response", response: { subtype: "success", request_id: frame.request_id, response } });
  if (subtype === "interrupt" && held) {
    held = false;
    finish("", "interrupted");
  }
}

let turns = Promise.resolve();
for await (const line of createInterface({ input: process.stdin })) {
  const frame = JSON.parse(line);
  if (frame.type === "control_request") control(frame);
  else if (frame.type === "control_response") {
    pending.get(frame.response.request_id)?.(frame.response);
    pending.delete(frame.response.request_id);
  } else if (frame.type === "user") {
    const content = frame.message.content;
    const prompt = typeof content === "string" ? content : content.filter((part) => part.type === "text").map((part) => part.text).join("\n");
    turns = turns.then(() => turn(prompt)).catch((error) => console.error(error));
  }
}
process.exit(0);
