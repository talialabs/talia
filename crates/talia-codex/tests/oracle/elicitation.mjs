// Records into tests/fixtures/elicitation.json how upstream describes and
// answers what an MCP server asks; `src/oracle_tests.rs` compares.
import * as fs from "node:fs";
import { crate, load } from "./upstream.mjs";

const { describeMcpElicitation, persistableCodexMcpTool, toMcpElicitationResponse } = await load(
  "apps/server/src/provider/CodexMcpElicitation.ts",
);

const asks = (more) => ({ mode: "form", serverName: "notes", message: "May I?", _meta: null, ...more });
const form = (properties, more = {}) =>
  asks({ requestedSchema: { type: "object", properties, ...more } });
const choice = (values) => ({ type: "string", enum: values });
const tool = (more) => ({ codex_approval_kind: "mcp_tool_call", tool_name: "t3_thread_list", persist: ["session", "always"], ...more });

const inputs = [
  asks({}),
  asks({ mode: "url", url: "https://example.org", elicitationId: "one" }),
  asks({ message: "Allow ChatGPT to use Slack?" }),
  asks({ message: "allow chatgpt to use My App?", _meta: { connector_name: "Other" } }),
  asks({ _meta: { app_name: "First", appName: "Second" } }),
  asks({ _meta: { app_name: null, target: { name: "Target" }, connectorName: "Connector" } }),
  asks({ _meta: { tool_params: { app: "Params" } } }),
  // One value of the wrong kind, and the whole of it says nothing.
  asks({ _meta: { app_name: "First", persist: 3 } }),
  asks({ _meta: { app_name: "First", target: "x" } }),
  asks({ _meta: { persist: "always" } }),
  asks({ _meta: { persist: ["session"] } }),
  asks({ _meta: { persist: ["session", "FOREVER", "once"] } }),
  asks({ _meta: { allowPersistentApproval: true } }),
  asks({ _meta: { allowPersistentApproval: false, persist: null } }),
  form({}),
  form({ name: { type: "string" } }),
  form({ name: { type: "string" } }, { required: ["name"] }),
  form({ name: { type: "string", default: "me" }, age: { type: "number", default: 0 }, ok: { type: "boolean", default: false }, no: { type: "string", default: null } }, { required: ["name"] }),
  form({ how: choice(["once", "session", "always"]) }, { required: ["how"] }),
  form({ how: choice(["Allow once only", "Allow this time", "for this session", "Permanently"]) }),
  form({ how: { ...choice(["accept", "accept_always"]), enumNames: ["Yes", "Yes, and stop asking"] } }),
  form({ how: { type: "string", oneOf: [{ const: "approve", title: "Yes" }, { const: "approve_session", title: "For now" }, { const: "approve_always", title: null }] } }),
  form({ how: { ...choice(["session"]), oneOf: [] } }, { required: ["how"] }),
  form({ how: choice(["maybe", "session"]) }, { required: ["how"] }),
  form({ remember: { type: "boolean", title: "Always do this" } }),
  form({ persist: { type: "boolean" } }),
  form({ again: { type: "boolean", description: "Keep it for the session" } }, { required: ["again"] }),
  form({ keep: { type: "boolean" }, persistent: { type: "string" } }),
  form({ odd: { type: 3 } }, { required: ["odd"] }),
  form({ odd: { type: "string", enum: [1] } }),
  form({}, { required: ["gone"] }),
  asks({ requestedSchema: "x" }),
  form({}, { required: null }),
  { ...form({}), _meta: tool() },
  { ...form({}), _meta: tool({ persist: ["session"] }) },
  { ...form({}), _meta: tool({ persist: "always" }) },
  { ...form({}), _meta: tool({ tool_name: "a tool" }) },
  { ...form({}), _meta: tool({ tool_name: "tool\n" }) },
  { ...form({}), _meta: tool({ codex_approval_kind: "other" }) },
  { ...form({ how: choice(["once"]) }), _meta: tool() },
  { ...form({}, { required: ["x"] }), _meta: tool() },
  asks({ _meta: tool() }),
];
const decisions = ["accept", "acceptForSession", "acceptAlways", "decline", "cancel"];
const cases = inputs.map((input) => ({
  input,
  output: {
    ...describeMcpElicitation(input),
    tool: persistableCodexMcpTool(input) ?? null,
    answers: decisions.map((decision) => toMcpElicitationResponse(input, decision)),
  },
}));
fs.writeFileSync(`${crate}/tests/fixtures/elicitation.json`, `${JSON.stringify(cases, null, 1)}\n`);
