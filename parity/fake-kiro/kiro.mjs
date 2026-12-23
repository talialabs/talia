// A scripted stand-in for `kiro-cli`: what its status check asks, and its ACP
// agent. What a turn does is decided by a word in the prompt:
//
//   PARITY HOLD   says "Working." and waits for a steer. A steer is queued and
//                 read; one with LOSE is queued and the turn ends before it is
//                 read; one with REFUSE is not queued
//   PARITY SLOW   starts the prompt late and, as Kiro 2.27.1, drops a cancel
//                 that comes before that
//   anything else answer, naming the session and, of a fork, what it was forked at
//
// `_kiro/session/compact` succeeds once and fails after that.
import { createInterface } from "node:readline";

const args = process.argv.slice(2);
const print = (value) => process.stdout.write(`${value}\n`);
if (args[0] === "--version") {
  print("kiro-cli 2.31.0");
  process.exit(0);
}
if (args[0] === "whoami") {
  print(JSON.stringify({ accountType: "BuilderId", email: "a@example.com" }));
  process.exit(0);
}
if (args[0] === "chat") {
  print(JSON.stringify({ default_model: "auto", models: [{ model_id: "auto" }] }));
  process.exit(0);
}

const send = (message) => print(JSON.stringify({ jsonrpc: "2.0", ...message }));
const later = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

let sessions = 0;
let messages = 0;
let compactions = 0;
const forked = new Map();
/** The steer a prompt waits for. */
let waiting;
/** Set while a slow prompt runs and honours a cancel. */
let cancel;

const updates = (sessionId) => {
  const update = (value) => send({ method: "session/update", params: { sessionId, update: value } });
  return {
    plan: () =>
      update({ sessionUpdate: "plan", entries: [{ content: "Think it over", priority: "medium", status: "pending" }] }),
    info: (kiro) => update({ sessionUpdate: "session_info_update", _meta: { kiro } }),
    say: (text) => update({ sessionUpdate: "agent_message_chunk", content: { type: "text", text } }),
  };
};

async function prompt(sessionId, text) {
  const { info, say, plan } = updates(sessionId);
  const started = () => {
    messages += 1;
    info({ kind: "user_message_id_assigned", userMessageId: `user-message-${messages}` });
    info({ kind: "turn_start" });
  };
  if (text.includes("PARITY SLOW")) {
    // Seen by the app, and no sign that the prompt runs.
    plan();
    await later(1500);
    started();
    const cancelled = new Promise((resolve) => (cancel = () => resolve("cancelled")));
    const stopReason = await Promise.race([cancelled, later(5000).then(() => "end_turn")]);
    cancel = undefined;
    return stopReason;
  }
  started();
  if (text.includes("PARITY HOLD")) {
    say("Working. ");
    const steer = await new Promise((resolve) => (waiting = resolve));
    waiting = undefined;
    await later(150);
    if (steer.lost) return "end_turn";
    if (!steer.id) {
      await later(600);
      say("Done alone.");
      return "end_turn";
    }
    info({ kind: "steering_injected", messageId: steer.id });
    say(`Heard: ${steer.message}`);
    // The note Kiro's model ends such a reply with, in pieces.
    say("\n\n[STEER");
    say(`ING ${steer.id}: noted]`);
    return "end_turn";
  }
  say(`Hello from Kiro. ${forked.get(sessionId) ?? ""}`);
  return "end_turn";
}

const config = () => [
  {
    id: "model",
    name: "Model",
    category: "model",
    type: "select",
    currentValue: "auto",
    options: [{ value: "auto", name: "auto" }],
  },
];

let steers = 0;
for await (const line of createInterface({ input: process.stdin })) {
  if (!line.trim()) continue;
  const { id, method, params } = JSON.parse(line);
  if (method === undefined) continue;
  const reply = (result) => send({ id, result });
  if (method === "initialize") {
    reply({
      protocolVersion: 1,
      agentCapabilities: {
        loadSession: true,
        promptCapabilities: { image: true },
        sessionCapabilities: { fork: { _meta: { kiro: { messageId: true } } } },
        _meta: { kiro: { extensionMethods: ["_kiro/session/compact"] } },
      },
      agentInfo: { name: "Kiro", version: "2.31.0" },
      authMethods: [],
    });
  } else if (method === "_kiro/config/template") {
    reply({ configOptions: [] });
  } else if (method === "session/new") {
    sessions += 1;
    reply({ sessionId: `kiro-session-${sessions}`, configOptions: config() });
  } else if (method === "session/load" || method === "session/set_config_option") {
    reply({ configOptions: config() });
  } else if (method === "session/prompt") {
    const text = params.prompt.map((block) => block.text ?? "").join("\n");
    prompt(params.sessionId, text).then((stopReason) => reply({ stopReason }));
  } else if (method === "session/fork") {
    const session = `kiro-fork-of-${params.sessionId}`;
    forked.set(session, `Forked from ${params.sessionId} at ${params._meta?.kiro?.messageId ?? "the head"}.`);
    reply({ sessionId: session, configOptions: config() });
  } else if (method === "_kiro/session/compact") {
    compactions += 1;
    reply({ success: compactions === 1 });
  } else if (method === "session/cancel") {
    cancel?.();
  } else if (method === "_session/steer") {
    if (params.message.includes("REFUSE")) {
      reply({ queued: false });
      waiting?.({});
    } else {
      steers += 1;
      const messageId = `steer-${steers}`;
      reply({ queued: true, messageId });
      waiting?.({ id: messageId, message: params.message, lost: params.message.includes("LOSE") });
    }
  } else if (id !== undefined) {
    reply({});
  }
}
