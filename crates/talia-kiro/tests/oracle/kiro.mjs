// Writes data/capabilities.json and tests/fixtures/kiro.json: what upstream's Kiro
// driver offers, what its status check says of a stand-in `kiro-cli`, how it
// answers permission requests and which tool calls it takes for a subagent.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { bare, crate, exposing, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Layer = await bare("effect/Layer");
const Schema = await bare("effect/Schema");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const NodeCrypto = await bare("@effect/platform-node/NodeCrypto");
exposing("packages/provider-kiro/src/server/adapter.ts", [
  "extractKiroSubagentUpdate",
  "normalizeKiroSessionUpdate",
  "makeKiroCloudConfigFilter",
  "makeKiroSteeringNoteFilter",
  "kiroSteering",
  "kiroCompactSession",
  "kiroForkFromTurn",
  "isKiroPromptActivity",
]);
const adapter = await load("packages/provider-kiro/src/server/adapter.ts");
const status = await load("packages/provider-kiro/src/server/status.ts");
const support = await load("packages/provider-kiro/src/server/acpSupport.ts");
const constants = await load("packages/provider-kiro/src/server/constants.ts");
const settings = await load("packages/provider-kiro/src/settings.ts");
const runtimeModel = await load("packages/provider-acp/src/server/runtimeModel.ts");

const json = (value) => `${JSON.stringify(value, null, 1)}\n`;
fs.writeFileSync(path.join(crate, "data/capabilities.json"), json(constants.KiroProviderCapabilities));

// The stand-in: a shell script that answers the four things talia asks of
// `kiro-cli`, in the ways the case says.
const quoted = (text) => `'${text.replaceAll("'", "'\\''")}'`;
const printed = (text, code = 0) => `printf '%s\\n' ${quoted(text)}; exit ${code}`;
const template = {
  configOptions: [
    {
      id: "mode",
      type: "select",
      currentValue: "kiro_default",
      options: [
        { value: "kiro_default", name: "Default" },
        { value: "planner", name: " ", description: "Plans first. " },
        { value: " ", name: "Blank" },
      ],
    },
    { id: "autopilot", type: "boolean" },
  ],
};
const listed = {
  default_model: "claude-sonnet-5.5",
  models: [
    { model_id: "auto" },
    { model_id: "claude-sonnet-5.5", model_name: "Claude Sonnet 5.5" },
    { model_id: "claude-opus-4.6", model_name: "Claude Opus 4.6" },
    { model_id: "gpt-5.6-sol" },
    { model_id: "other-model", model_name: "Other" },
  ],
};
const script = ({
  version = printed("kiro-cli 2.31.0"),
  whoami = printed('{"accountType":"BuilderId","email":"a@example.com"}'),
  models = printed(JSON.stringify(listed)),
  agents = template,
}) => `#!/bin/sh
case "$1" in
  --version) ${version} ;;
  whoami) ${whoami} ;;
  chat) ${models} ;;
  acp)
    while IFS= read -r line; do
      id=$(printf '%s' "$line" | sed -n -E 's/.*"id":("[^"]*"|[0-9]+).*/\\1/p')
      case "$line" in
        *'"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentCapabilities":{}}}\\n' "$id" ;;
        *'_kiro/config/template'*) printf '{"jsonrpc":"2.0","id":%s,"result":%s}\\n' "$id" ${quoted(JSON.stringify(agents))} ;;
      esac
    done ;;
esac
`;

const cases = [
  { name: "signed in", cli: {} },
  { name: "not installed", cli: null },
  { name: "version fails", cli: { version: printed("broken", 3) } },
  { name: "signed out", cli: { whoami: printed('{"account":null}', 1) } },
  { name: "whoami fails otherwise", cli: { whoami: printed("boom", 2) } },
  { name: "api key account", cli: { whoami: printed('{"accountType":"ApiKey"}') } },
  { name: "api key in the environment", cli: {}, env: { KIRO_API_KEY: "key" } },
  {
    name: "identity center",
    cli: {
      whoami: printed('{"accountType":"IamIdentityCenter","email":""}\nProfile:\n  a'),
    },
  },
  { name: "unreadable list and one agent", cli: { models: printed("nope"), agents: { configOptions: [] } } },
  {
    name: "a default that is not listed",
    cli: { models: printed(JSON.stringify({ models: [{ model_id: "one" }] })) },
  },
  {
    name: "custom models",
    cli: {},
    config: { customModels: ["mine", "claude-sonnet-5.5", " spaced "] },
  },
  { name: "disabled", cli: {}, config: { enabled: false } },
];

const home = fs.mkdtempSync(path.join(os.tmpdir(), "kiro-oracle-"));
const layer = Layer.mergeAll(NodeServices.layer, NodeCrypto.layer);
const decode = Schema.decodeUnknownSync(settings.KiroSettings);
const recorded = [];
for (const [index, one] of cases.entries()) {
  const program = path.join(home, `kiro-${index}`);
  if (one.cli !== null) {
    fs.writeFileSync(program, script(one.cli), { mode: 0o755 });
  }
  const config = { enabled: true, ...one.config, binaryPath: program };
  const env = { PATH: process.env.PATH, HOME: home, ...one.env };
  const snapshot = await Effect.runPromise(
    status.checkKiroProviderStatus(decode(config), env).pipe(Effect.scoped, Effect.provide(layer)),
  );
  const initial = await Effect.runPromise(status.buildInitialKiroProviderSnapshot(decode(config)));
  for (const shown of [snapshot, initial]) {
    delete shown.checkedAt;
    delete shown.versionAdvisory?.checkedAt;
  }
  recorded.push({
    name: one.name,
    script: one.cli === null ? null : script(one.cli),
    config: { enabled: true, ...one.config },
    env: one.env ?? {},
    snapshot,
    initial,
  });
}
fs.rmSync(home, { recursive: true, force: true });

const option = (optionId, kind) => ({ optionId, kind, name: optionId });
const requests = [
  { options: [option("a", "allow_once"), option("b", "allow_always"), option("c", "reject_once")] },
  { options: [option("b", "allow_always"), option("c", "reject_once")] },
  { options: [option(" ", "allow_once")] },
  {
    options: [option("a", "allow_once")],
    _meta: {
      kiro: {
        type: "turn_approval",
        files: ["file:///w/a.txt", { path: "/w/a.txt" }, { path: "/w/b.txt" }, " ", 3],
      },
    },
  },
  { options: [option("a", "allow_once")], _meta: { kiro: { type: "turn_approval", files: [] } } },
  {
    options: [option("a", "allow_once")],
    _meta: { kiro: { consent: { resource: "/w/x", capability: "fs_write" } } },
  },
  {
    options: [option("a", "allow_once")],
    _meta: { kiro: { toolId: "fs_read", consent: { resource: "/w/x" } } },
  },
  {
    options: [option("a", "allow_once")],
    toolCall: { toolCallId: "c1", kind: "execute", rawInput: { command: "ls" } },
    _meta: { kiro: { consent: { resource: "ls -la" } } },
  },
  {
    options: [option("a", "allow_once")],
    toolCall: { toolCallId: "c2", kind: "read", locations: [{ path: "/w/y" }] },
    _meta: { kiro: { consent: { resource: "/w/y" } } },
  },
  {
    options: [option("a", "allow_once")],
    toolCall: { toolCallId: "c3", kind: "fetch" },
    _meta: { kiro: { consent: { resource: "https://example.com" } } },
  },
].map((request) => ({ sessionId: "s", toolCall: { toolCallId: "c" }, ...request }));
const policies = [
  { runtimeMode: "full-access" },
  { runtimeMode: "full-access", approvalPolicy: "on-request" },
  { runtimeMode: "approval-required" },
  { runtimeMode: "auto-accept-edits" },
];
const permissions = requests.map((request) => {
  const parsed = runtimeModel.parsePermissionRequest(request);
  return {
    request,
    options: support.kiroApprovalOptions(request),
    presentation: support.kiroApprovalPresentation(request, parsed) ?? null,
    dispositions: policies.map((policy) =>
      support.kiroPermissionDisposition({ cwd: "/w", ...policy }, request),
    ),
  };
});

const subtask = (kind) => ({ kiro: { agentSubtaskId: "sub-1", ...(kind ? { kind } : {}) } });
const call = (data, more = {}) => ({ toolCallId: "t1", status: "inProgress", data, ...more });
const calls = [
  call({ meta: subtask("agent-subtask"), rawInput: { name: "Explorer", prompt: "Look" } }),
  call(
    { meta: subtask("agent-subtask"), rawInput: {}, rawOutput: "Done" },
    { status: "completed", title: "invoke" },
  ),
  call({ meta: subtask("agent-subtask") }, { status: "failed" }),
  call({ meta: subtask("other") }),
  call({}),
];
const notification = (update) => ({ sessionId: "root", update });
const updates = [
  { sessionUpdate: "tool_call", toolCallId: "x", _meta: subtask() },
  { sessionUpdate: "tool_call", toolCallId: "x", _meta: subtask("agent-subtask") },
  { sessionUpdate: "tool_call", toolCallId: "cloud", _meta: { kiro: { toolId: "fetch_cloud_config" } } },
  { sessionUpdate: "tool_call_update", toolCallId: "cloud" },
  { sessionUpdate: "tool_call_update", toolCallId: "cloud", status: "completed" },
  { sessionUpdate: "tool_call_update", toolCallId: "cloud" },
  { sessionUpdate: "agent_message_chunk", content: { type: "text", text: "hi" } },
].map(notification);
const hidden = adapter.makeKiroCloudConfigFilter();

// The note about a steer, cut into pieces in several ways, in a session where a
// steer was read, before that, after it was cleared and beside another one.
const kind = (sessionId, value) => ({
  sessionId,
  update: { sessionUpdate: "session_info_update", _meta: { kiro: value } },
});
const piece = (sessionId, text) => ({
  sessionId,
  update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text } },
});
const written =
  "Done é. \n\t[STEERING steer-7: do [it]] More [STEERINGx] [ST [STEERING steer-8: a\nb]\u3000[STEER";
const cut = (size) => Array.from({ length: Math.ceil(written.length / size) }, (_, at) =>
  written.slice(at * size, (at + 1) * size),
);
const injected = kind("root", { kind: "steering_injected", messageId: "m1" });
const streams = [
  ...[1, 2, 5, 13, 200].map((size) => [injected, ...cut(size).map((text) => piece("root", text))]),
  [piece("root", written), injected, piece("other", written), piece("root", "a [STEERING steer-1")],
  [injected, piece("root", "a [STEE"), injected, piece("root", "RING steer-1: x] b")],
  [
    injected,
    piece("root", "a [STEERING steer-1"),
    kind("root", { kind: "steering_cleared" }),
    piece("root", ": x] b"),
  ],
  [
    injected,
    piece("root", "a ["),
    { sessionId: "root", update: { sessionUpdate: "agent_thought_chunk", content: { type: "text", text: "[STEERING steer-1: t]" } } },
    { sessionId: "root", update: { sessionUpdate: "agent_message_chunk", content: { type: "image", data: "", mimeType: "image/png" } } },
    piece("root", "b"),
  ],
  [kind("root", { kind: 3 }), piece("root", "x [STEERING steer-1: y]")],
];
const notes = streams.map((stream) => {
  const strip = adapter.makeKiroSteeringNoteFilter();
  return stream.map((one) => ({ params: one, shown: strip(one) }));
});

const infos = [
  { kind: "steering_injected", messageId: "m1" },
  { kind: "steering_injected" },
  { kind: "steering_injected", messageId: 4 },
  { kind: "steering_cleared", messageId: "m1" },
  { kind: "turn_start" },
  { kind: "user_message_id_assigned", userMessageId: "u1" },
  {},
];
const seen = [
  ...infos.map((kiro) => ({ sessionUpdate: "session_info_update", _meta: { kiro } })),
  { sessionUpdate: "session_info_update" },
  ...[
    "agent_message_chunk",
    "agent_message",
    "agent_thought_chunk",
    "agent_thought",
    "tool_call",
    "tool_call_update",
    "tool_call_content_chunk",
    "plan_update",
    "plan",
    "usage_update",
    "user_message_chunk",
    "available_commands_update",
  ].map((sessionUpdate) => ({ sessionUpdate, _meta: { kiro: { kind: "steering_injected", messageId: "no" } } })),
].map((update) => ({
  update,
  injected: adapter.kiroSteering.injectedSteerId(notification(update)) ?? null,
  started: adapter.isKiroPromptActivity(update),
}));
const queued = [
  { queued: true, messageId: "m1" },
  { queued: true, messageId: "" },
  { queued: true },
  { queued: false, messageId: "m1" },
  { queued: "true", messageId: "m1" },
  {},
  null,
];
const answers = [];
for (const answer of queued) {
  let asked;
  const runtime = {
    request: (method, params) => {
      asked = { method, params };
      return Effect.succeed(answer);
    },
  };
  const id = await Effect.runPromise(
    adapter.kiroSteering.send(runtime, "s", "more").pipe(
      Effect.map((id) => ({ id })),
      Effect.catch((error) => Effect.succeed({ code: error.code, error: error.errorMessage })),
    ),
  );
  answers.push({ answer, asked, ...id });
}

const listed_methods = (extensionMethods) => ({ _meta: { kiro: { extensionMethods } } });
const greetings = [
  listed_methods(["_kiro/session/compact"]),
  listed_methods(["_other", "_kiro/session/compact"]),
  listed_methods(["_kiro/session/compact", 3]),
  listed_methods(["_other"]),
  listed_methods("_kiro/session/compact"),
  { _meta: { kiro: {} } },
  {},
].map((agentCapabilities) => {
  const initialize = { protocolVersion: 1, agentCapabilities };
  return { initialize, compacts: adapter.kiroCompactSession.supported(initialize) };
});
const compactions = [];
for (const answer of [{ success: true }, { success: false }, { success: "true" }, {}, null]) {
  let asked;
  const runtime = {
    request: (method, params) => {
      asked = { method, params };
      return Effect.succeed(answer);
    },
  };
  const failed = await Effect.runPromise(
    adapter.kiroCompactSession.compact(runtime, "s").pipe(
      Effect.map(() => ({ error: null })),
      Effect.catch((error) => Effect.succeed({ code: error.code, error: error.errorMessage })),
    ),
  );
  compactions.push({ answer, asked, ...failed });
}

const forks = [
  { fork: { _meta: { kiro: { messageId: true } } } },
  { fork: { _meta: { kiro: { messageId: false } } } },
  { fork: { _meta: { kiro: { messageId: "true" } } } },
  { fork: {} },
  {},
].map((sessionCapabilities) => {
  const initialize = { protocolVersion: 1, agentCapabilities: { sessionCapabilities } };
  return { initialize, forks: adapter.kiroForkFromTurn.supported(initialize) };
});
const turnIds = [
  { kind: "user_message_id_assigned", userMessageId: "u1" },
  { kind: "user_message_id_assigned" },
  { kind: "user_message_id_assigned", userMessageId: 2 },
  { kind: "turn_start", userMessageId: "u1" },
  {},
]
  .map((kiro) => ({ sessionUpdate: "session_info_update", _meta: { kiro } }))
  .concat({ sessionUpdate: "agent_message_chunk", _meta: { kiro: { kind: "user_message_id_assigned", userMessageId: "u1" } } })
  .map((update) => ({
    update,
    id: adapter.kiroForkFromTurn.nativeTurnId(notification(update)) ?? null,
  }));

fs.writeFileSync(
  path.join(crate, "tests/fixtures/kiro.json"),
  json({
    status: recorded,
    policies,
    permissions,
    subagents: calls.map((tool) => ({
      call: tool,
      report: adapter.extractKiroSubagentUpdate(tool) ?? null,
    })),
    updates: updates.map((one) => ({
      update: one.update,
      dropped: hidden(one),
      session: adapter.normalizeKiroSessionUpdate(one).sessionId,
    })),
    notes,
    seen,
    answers,
    greetings,
    compactions,
    forks,
    turnIds,
    forkMeta: adapter.kiroForkFromTurn.forkMeta("u1"),
  }),
);
process.exit(0);
