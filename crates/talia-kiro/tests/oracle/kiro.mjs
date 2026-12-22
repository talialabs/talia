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
  }),
);
process.exit(0);
