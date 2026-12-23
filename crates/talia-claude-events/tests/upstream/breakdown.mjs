// Records what the redesign's Claude adapter makes of `get_context_usage`
// replies (`claudeContextBreakdown`) into breakdown.json. Run it with Node 24
// and TALIA_REDESIGN naming a checkout of the redesigned upstream.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { stripTypeScriptTypes } from "node:module";

const upstream = process.env.TALIA_REDESIGN ?? path.join(os.homedir(), "code/t3code-base");
const source = fs.readFileSync(
  path.join(upstream, "apps/server/src/orchestration-v2/Adapters/ClaudeAdapter.ts"),
  "utf8",
);
const from = source.indexOf("const CLAUDE_CONTEXT_CATEGORY_KINDS");
const to = source.indexOf("// message_delta usage", from);
if (from < 0 || to < 0) throw new Error("claudeContextBreakdown has moved");
const split = new Function(
  `${stripTypeScriptTypes(source.slice(from, to))}; return claudeContextBreakdown;`,
)();

const used = (id, tokens) => ({ ...(id === undefined ? {} : { id }), tokens, kind: "used" });
const tool = (serverName, tokens, isLoaded) => ({
  name: "t",
  serverName,
  tokens,
  ...(isLoaded === undefined ? {} : { isLoaded }),
});
const all = [
  used("system_prompt", 3100.4),
  used("system_tools", 12000.5),
  used("mcp_tools", 900),
  used("memory_files", 400),
  used("skills", 0),
  used("custom_agents", 0.2),
  used("messages", 51000),
  used("something_new", 40),
  used(undefined, 2),
  { id: "autocompact_buffer", tokens: 33000, kind: "buffer" },
  { id: "free_space", tokens: 90000, kind: "free" },
  { id: "system_tools_deferred", tokens: 5000, kind: "deferred" },
];
const replies = [
  { categories: all, mcpTools: [] },
  { categories: all, mcpTools: [tool("t3-code", 300.6), tool("t3-code", 100, true), tool("other", 50)] },
  { categories: all, mcpTools: [tool("t3-code", 5000)] },
  { categories: all, mcpTools: [tool("t3-code", 300, false)] },
  { categories: [used("messages", 10)], mcpTools: [tool("t3-code", 300)] },
  { categories: [used(undefined, 10)], mcpTools: [] },
  { categories: [used("messages", -4)], mcpTools: [] },
  { categories: [], mcpTools: [] },
  { categories: [used("other_one", 1), used("messages", 2), used("system_prompt", 3)], mcpTools: [] },
];
const cases = replies.map((reply) => ({ reply, breakdown: split(reply) ?? null }));
fs.writeFileSync(new URL("./breakdown.json", import.meta.url), `${JSON.stringify(cases, null, 1)}\n`);
