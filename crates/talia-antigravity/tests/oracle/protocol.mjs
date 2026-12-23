// Writes tests/fixtures/protocol.json: what upstream makes of updates, tool
// calls, approvals and settings of `agy`.
import * as fs from "node:fs";
import * as path from "node:path";
import { crate, load } from "./upstream.mjs";

const Protocol = await load("apps/server/src/provider/acp/AntigravityProtocol.ts");
const Support = await load("apps/server/src/provider/acp/AntigravityAcpSupport.ts");
const Edit = await load("apps/server/src/provider/acp/AntigravityEditLocation.ts");
const Model = await load("packages/provider-acp/src/server/runtimeModel.ts");

const S = "11111111-1111-4111-8111-111111111111";
const long = "abcdefghij".repeat(900);
const update = (fields) => ({ sessionId: S, update: { sessionUpdate: "tool_call_update", toolCallId: "c1", ...fields } });
const updates = [
  update({ title: long, rawInput: { CommandLine: long, note: long } }),
  update({ status: "completed", rawInput: { CommandLine: long } }),
  update({ rawInput: { path: long, filePath: `/x/${"y".repeat(9000)}`, file_path: "/a" } }),
  update({ rawOutput: { combinedOutput: long, formatted_output: long, exitCode: 0 } }),
  update({ rawOutput: { type: "image", data: "aGFsbG8=", mimeType: "image/png" } }),
  update({ rawOutput: { type: "image", data: "not base64", blob: "x" } }),
  update({ rawOutput: { text: "data:image/png;base64,xx", list: [1, null, "a", { b: true }] } }),
  update({ title: "Run mcp_t3-code_t3_thread_read", rawInput: { threadId: "x", toolSummary: "s" } }),
  update({ title: "Run mcp_other_tool", rawInput: { a: 1, toolSummary: "s" } }),
  update({ title: "MCP Tool t3_thread_read", rawInput: { ServerName: "t3-code", ToolName: "t3_thread_read", Arguments: { threadId: "x", toolSummary: "s" }, toolSummary: "s" } }),
  update({ rawInput: { name: "x", arguments: { a: 1, toolSummary: "s" }, toolSummary: "s" } }),
  update({ content: [{ type: "content", content: { type: "text", text: long } }] }),
  update({ content: [{ type: "diff", path: "/a", oldText: "a", newText: "b" }] }),
  update({ content: [{ type: "diff", path: long, oldText: "a", newText: "b" }, { type: "strange" }] }),
  update({ content: Array.from({ length: 6 }, (_, at) => ({ type: "diff", path: `/f${at}`, oldText: long, newText: long })) }),
  update({ _meta: { deep: { a: 1 } }, content: null }),
  update({ _meta: null }),
  { sessionId: S, update: { sessionUpdate: "agent_message_chunk", content: { type: "text", text: long } } },
];

const call = (fields) => ({ toolCallId: "c1", data: {}, ...fields });
const chunk = (TargetContent, ReplacementContent, more) => ({ TargetContent, ReplacementContent, ...more });
const diff = { type: "diff", path: "/nowhere/a.txt", oldText: "a", newText: "b" };
const calls = [
  call({ title: "Running run_command", kind: "execute", status: "in_progress", data: { rawInput: { CommandLine: " ls -l ", Cwd: "/w" } } }),
  call({ kind: "execute", status: "completed", data: { rawInput: { CommandLine: "false" }, rawOutput: { combinedOutput: "no\n", exitCode: 1, workingDir: "/w" } } }),
  call({ kind: "execute", status: "completed", data: { rawOutput: { commandLine: "true", combined_output: long, exit_code: 0 } } }),
  call({ status: "pending", command: "`x`", data: { rawInput: {} }, approvalCommand: "x y z" }),
  call({ status: "pending", data: { rawInput: { command: `abc\n\n[Command truncated]` } }, approvalCommand: "abcdef" }),
  call({ status: "pending", data: { rawInput: { other: 1 } }, approvalCommand: "abcdef" }),
  call({ status: "completed", data: { rawInput: { CommandLine: long } }, approvalCommand: long }),
  call({ status: "pending", data: { rawInput: { CommandLine: long } } }),
  call({ status: "completed", kind: "other", data: { rawInput: { exitCode: "x" }, rawOutput: { exitCode: "one", combinedOutput: "a" } } }),
  call({ status: "completed", kind: "other", title: "Image", detail: long, data: { rawOutput: { imagePath: " /tmp/x.png " } } }),
  call({ status: "completed", kind: "other", data: { rawOutput: { imagePath: "file:///tmp/a%20b.png" } } }),
  call({ status: "completed", kind: "other", data: { rawOutput: { imagePath: "https://x.y/z.png" } } }),
  call({ status: "completed", kind: "edit", data: { rawInput: { path: "/a" } } }),
  call({ status: "failed", kind: "edit", data: { content: [{ type: "diff", patch: { format: "omitted" } }, { type: "content", content: { type: "text", text: "no" } }] } }),
  call({ status: "pending", kind: "edit", data: { content: [diff], rawInput: chunk("a", "b", { StartLine: 3 }) } }),
  call({ status: "pending", kind: "edit", data: { content: [diff], rawInput: { replacement_chunks: [chunk("a\n", "b\n"), chunk("c\nd\n", "")] } } }),
  call({ status: "pending", kind: "edit", data: { content: [diff], rawInput: chunk("a\n", "b") } }),
  call({ status: "pending", kind: "edit", data: { content: [{ ...diff, patch: { text: "kept" } }] } }),
  call({ status: "pending", kind: "edit", data: { content: [diff] } }),
  // The swarm tools, as a release that only names them sends them.
  ...[
    { action: "add", name: " @reviewer " },
    { action: " ADD ", name: "w", n: 3 },
    { action: "add", tasks: ["a", "b"] },
    { action: "add", n: 1.9 },
    { action: "add" },
    { action: "kill", name: "@w" },
    { action: "kill" },
    { action: "status" },
    { action: "models" },
    { action: "model", name: "w", model: " m-2 " },
    { action: "model", name: "w" },
    { action: "model", model: "m-2" },
    { action: "model" },
    { action: "title", title: " Review " },
    { action: "title" },
    { action: "channel", op: "open", channel: "#notes" },
    { action: "channel", op: "list" },
    { action: "channel" },
    { action: "join", swarm: "s-1" },
    { action: "join" },
    { action: "" },
    {},
  ].map((rawInput) => call({ title: "Running swarm", kind: "other", status: "in_progress", data: { rawInput } })),
  ...[{}, { channel: "main" }, { channel: " #notes " }, { status: true }, { channel: "*" }].flatMap((rawInput) =>
    ["Run post_message?", "Run read_board"].map((title) => call({ title, data: { rawInput } })),
  ),
  call({ title: " Running swarm_wait ", kind: "think", data: {} }),
  call({ title: "Running swarm", kind: "read", data: { rawInput: { action: "status" } } }),
  call({ title: "Running read_board", kind: "read", data: { rawInput: {}, meta: { other: 1, antigravity: { kept: 2 } } } }),
  call({ title: "Add a worker", data: { meta: { antigravity: { swarm: { tool: "swarm", action: "add" } } } } }),
  call({ title: "Run swarm?", data: { meta: { antigravity: { swarm: { tool: "post_message" } } }, rawInput: { action: "add" } } }),
  call({ title: "Run swarm", data: { meta: { is_mcp_tool_call: true }, rawInput: { action: "status" } } }),
  call({ title: "Running swarm", data: { _meta: { antigravity: { swarm: { action: "kill" } } }, rawInput: { action: "status", name: "w" } } }),
];

const request = (toolCall, more) => ({ sessionId: S, options: [], toolCall: { toolCallId: "c1", ...toolCall }, ...more });
const cards = [
  { request: request({ kind: "execute", title: "Run ls?", rawInput: { CommandLine: "ls\n -l" } }) },
  { request: request({ kind: "execute", rawInput: {} }), tracked: { ...call({}), approvalCommand: "whole" } },
  { request: request({ kind: "execute", rawInput: { command: "wh\n\n[Command truncated]" } }), tracked: { ...call({}), approvalCommand: "whole" } },
  { request: request({ kind: "edit", rawInput: { TargetFile: "/a/b" } }) },
  { request: request({ kind: "edit", rawInput: { TargetFile: "/a/b" }, locations: [{ path: "/a/c" }] }) },
  { request: request({ kind: "read", rawInput: { AbsolutePath: "/a/b" } }) },
  { request: request({ kind: "fetch", rawInput: { Path: "/a/b" } }) },
];

const policies = [];
for (const runtimeMode of ["approval-required", "auto-accept-edits", "auto", "full-access"]) {
  for (const extra of [{}, { approvalPolicy: "never" }, { approvalPolicy: "on-request" }]) {
    for (const asked of [
      request({ kind: "other", title: "Run mcp_t3-code_t3_thread_read?", rawInput: { threadId: "x" } }),
      request({ kind: "other", title: "MCP Tool tool_call", rawInput: { ServerName: "t3-code", ToolName: "tool_call", Arguments: { name: "t3_thread_read" } } }),
      request({ kind: "other", title: "MCP Tool tool_call", rawInput: { ServerName: "t3-code", ToolName: "tool_call", Arguments: { name: "nothing" } } }),
      request({ kind: "other", title: "MCP Tool t3_thread_read", rawInput: { ServerName: "other", ToolName: "t3_thread_read" } }),
      request({ kind: "other", title: "Run mcp_t3-code_tool_search?", rawInput: { CommandLine: "x" } }),
      request({ kind: "execute", title: "Run ls?", rawInput: { CommandLine: "ls" } }),
      request({ kind: "read", title: "Read a", locations: [{ path: "/w/a" }] }),
    ]) {
      policies.push({ policy: { runtimeMode, cwd: "/w", ...extra }, request: asked });
    }
  }
}

const file = "one\ntwo\r\nthree\nfour\ntwo\nfive\nsix\nseven\neight\nnine\n";
const edits = [
  { rawInput: chunk("three", "3") },
  { rawInput: chunk("two", "2") },
  { rawInput: chunk("two", "2", { StartLine: 3 }) },
  { rawInput: chunk("two", "2", { StartLine: 1, EndLine: 3 }) },
  { rawInput: chunk("two", "2"), locations: [{ line: 4 }] },
  { rawInput: { ReplacementChunks: [chunk("eight\n", "8\n8.5\n"), chunk("one\n", "")] } },
  { rawInput: { ReplacementChunks: [chunk("eight\n", "8\n"), chunk("nothing\n", "x\n")] } },
  { rawInput: chunk("hre", "x") },
  { rawInput: chunk("three", "") },
  { rawInput: chunk("three\n", "a\nb\nc\n") },
  { rawInput: chunk("a", "b") },
  { rawInput: { target_content: "six", replacement_content: "6\n7", start_line: "4" } },
  { rawInput: chunk("three\r\n", "three\n") },
  { rawInput: chunk("same", "same") },
  { rawInput: { TargetContent: 1 } },
];

const versions = ["1.6.1", "1.5.26", "1.5.25", "1.5.0", "1.4.9", "", "agy_acp_server_1.5.30-x"];
const initialized = (version, append) => ({
  agentInfo: { name: "agy", version },
  agentCapabilities: { _meta: { antigravity: { systemPrompt: { append } } } },
});

const omitted = (value) => (typeof value === "symbol" ? { omitted: true } : value);
const fixture = {
  updates: updates.map((input) => ({ input, output: Protocol.normalizeAntigravitySessionUpdate(input) })),
  signIns: ["oauth-personal", "oauth-business", "api-key"].flatMap((method) =>
    [undefined, [], [{ id: "oauth-personal" }], [{ id: "oauth-business" }, { id: "oauth-personal" }]].map((authMethods) => ({
      method,
      initialized: { protocolVersion: 1, authMethods },
      output: Support.antigravityAuthMethodId(method, { protocolVersion: 1, authMethods }),
    })),
  ),
  calls: calls.map((input) => ({ input, output: Protocol.normalizeAntigravityToolCall(input, () => undefined) })),
  cards: cards.map(({ request, tracked }) => ({
    request,
    tracked,
    output: Protocol.antigravityApprovalPresentation(request, Model.parsePermissionRequest(request), tracked),
  })),
  policies: policies.map((it) => ({ ...it, output: Support.antigravityPermissionDisposition(it.policy, it.request) })),
  file,
  edits: edits.map((it) => ({
    ...it,
    output: omitted(Edit.antigravityEditPatch({ path: "/w/a.txt", ...it, readPreEditFile: () => file })),
  })),
  meta: versions.flatMap((version) =>
    [true, false].map((append) => ({
      version,
      append,
      steers: Support.antigravitySteersWithPrompt(initialized(version, append)),
      output: Support.antigravitySessionMeta(initialized(version, append), "WORDS", ["t3-code"]),
    })),
  ),
};
const out = path.join(crate, "tests/fixtures/protocol.json");
fs.mkdirSync(path.dirname(out), { recursive: true });
// The test writes these runs out again.
const packed = JSON.stringify(fixture, null, 1).replace(
  /(?:abcdefghij){20,}|y{20,}/g,
  (run) => `<<${run.startsWith("y") ? `y ${run.length}` : `a ${run.length / 10}`}>>`,
);
fs.writeFileSync(out, `${packed}\n`);
