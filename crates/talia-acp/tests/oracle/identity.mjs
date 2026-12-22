// Asks upstream which tool of the server a command calls, for shell commands
// that run `acp-mcp-call`.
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
];
const calls = [
  ...commands.map((command) => ({ command })),
  { title: `${run} t3_thread_list {"limit":5}` },
  { command: "ls", title: `${run} t3_thread_list` },
];
const recorded = calls.map(({ command, title }) => ({
  command,
  title,
  identity:
    extractMcpToolCallIdentity({
      toolCallId: "call",
      command,
      data: title === undefined ? {} : { title },
    }) ?? null,
}));
writeFileSync(
  nodePath.join(crate, "tests/fixtures/identity.json"),
  `${JSON.stringify(recorded, null, 1)}\n`,
);
process.exit(0);
