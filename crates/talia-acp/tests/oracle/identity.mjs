// Asks upstream which tool of which server a call is: shell commands that run
// `acp-mcp-call` or a program named after a tool, and the ways agents name one.
import { writeFileSync } from "node:fs";
import * as nodePath from "node:path";
import { crate, load } from "./upstream.mjs";

const { extractMcpToolCallIdentity } = await load(
  "packages/provider-acp/src/server/runtimeModel.ts",
);

const run = '"$T3_ACP_MCP_NODE" acp-mcp-call';
const commands = [
  `${run} orchestrator_capabilities {}`,
  `${run} t3_thread_list '{"limit":2}'`,
  `${run} t3_thread_send '{\n  "message": "two\\nlines"\n}'`,
  `${run} t3_thread_list '{"limit":1}'\necho done`,
  `${run} t3_thread_list "{\\"limit\\":1}"`,
  `${run} t3_thread_send - <<'EOF'\n{"message":"from stdin"}\nEOF`,
  `${run} t3_thread_send - <<-END\n\t{"message":"tabbed"}\n\tEND\necho after`,
  `${run} t3_thread_send - <<EOF\n{"message":"never closed"}`,
  `${run} t3_thread_list - <<<'{"limit":3}'`,
  `# ${run} t3_thread_list\ntrue`,
  `cat <<EOF\n${run} t3_thread_list\nEOF`,
  `cat <<EOF\nnotes\nEOF\n${run} t3_thread_list {}`,
  `echo '<<EOF'\n${run} t3_thread_list {}`,
  `grep "acp-mcp-call" notes.txt`,
  `${run} not_a_tool {}`,
  `${run} not_a_tool; ${run} t3_thread_list {}`,
  `${run} "t3_thread_list"`,
  `${run} t3_thread_list; echo`,
  `${run} t3_thread_list $(cat args.json)`,
  `${run} t3_thread_list [1,2]`,
  `CALL=acp-mcp-call t3_thread_list`,
  `my-acp-mcp-call t3_thread_list {}`,
  `${run} tool_call '{"name":"t3_thread_list","arguments":{"limit":4}}'`,
  `${run} tool_call '{"name":"tool_search"}'`,
  `${run} tool_call`,
  `ls -la`,
  `mcp__t3_code_t3_thread_list --limit 2`,
  `  mcp__t3_code__t3_thread_list`,
  `mcp__t3_code_t3_thread_list --help`,
  `mcp__t3_code_tool_call t3_thread_list --arguments '{"limit":6}'`,
  `mcp__t3_code_tool_call t3_thread_list --arguments={"limit":7}`,
  `mcp__t3_code_tool_call tool_search`,
  `mcp__t3_code_tool_call`,
  `mcp__other_t3_thread_list`,
];
const listed = "t3_thread_list";
const data = [
  { meta: { kiro: { serverName: "notes" } }, rawInput: { tool_id: "notes::find" } },
  { meta: { kiro: { serverName: "notes" } }, rawInput: { tool_id: "notes::" } },
  { meta: { kiro: { serverName: "notes" } }, rawInput: { tool_id: "other::find" } },
  { meta: { kiro: { serverName: "" } }, rawInput: { tool_id: "::find" }, title: listed },
  { meta: { goose: { toolCall: { extensionName: "developer", toolName: "shell" } } } },
  { meta: { serverId: "gh", toolName: "mcp__gh__issues" } },
  { meta: { serverId: "gh", toolName: "mcp::gh::issues" } },
  { meta: { serverId: "gh", toolName: "mcp__gh__" } },
  { meta: { serverId: "gh" }, title: listed },
  { meta: { goose: { toolCall: { extensionName: "gh" } } }, title: listed },
  { meta: { serverId: "t3-code", goose: { toolCall: { toolName: listed } } } },
  { meta: { claudeCode: { toolName: `mcp__t3-code__${listed}` } } },
  { meta: { claudeCode: { toolName: "mcp__gh__issues" } } },
  { rawInput: { path: `xd://mcp__t3_code_${listed}`, content: '{"limit":8}' } },
  { rawInput: { path: `xd://mcp__t3_code_${listed}`, content: "not arguments" } },
  { rawInput: { path: `xd://mcp__t3_code_${listed}` } },
  { rawInput: { path: "xd://mcp__t3_code_nothing", content: "{}" } },
  { title: `mcp__editor_t3_code_0a1b2c3d__${listed}` },
  { title: `mcp__editor_t3code_0a1b2c3d__${listed}` },
  { title: `mcp__editor_t3_code_0a1b__${listed}` },
  { title: "mcp__editor_t3_code_0a1b2c3d__not_a_tool" },
];
const calls = [
  ...commands.map((command) => ({ command })),
  { title: `${run} t3_thread_list {"limit":5}` },
  { command: "ls", title: `${run} t3_thread_list` },
  ...data.map((data) => ({ data })),
];
const recorded = calls.map(({ command, title, data }) => {
  const known = data ?? (title === undefined ? {} : { title });
  const identity = extractMcpToolCallIdentity({ toolCallId: "call", command, data: known });
  return { command, title, data, identity: identity ?? null };
});
writeFileSync(
  nodePath.join(crate, "tests/fixtures/identity.json"),
  `${JSON.stringify(recorded, null, 1)}\n`,
);
process.exit(0);
