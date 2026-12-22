// Writes tests/fixtures/subagents.json: which tool calls of `agy` upstream takes
// to start subagents, and what it reads from them.
import * as fs from "node:fs";
import * as path from "node:path";
import { adapters, crate, exposing, load } from "./upstream.mjs";

exposing(`${adapters}/AntigravityAdapter.ts`, ["extractAntigravitySubagentUpdate"]);
const Adapter = await load(`${adapters}/AntigravityAdapter.ts`);

const call = (title, more = {}, data = {}) => ({
  toolCallId: "call-1",
  title,
  kind: "other",
  status: "in_progress",
  data: { toolCallId: "call-1", ...data },
  ...more,
});
const input = (rawInput, more = {}) => ({ rawInput, ...more });
const invoke = (rawInput, more, data) => call("Running invoke_subagent", more, input(rawInput, data));
const swarm = (rawInput, data) => call("Run swarm", {}, input({ action: "add", ...rawInput }, data));
const one = { Role: "Reviewer", Prompt: "Read the diff." };
const two = { Subagents: [one, { Role: "Tester", Prompt: "Run the tests." }] };

const cases = [
  invoke(two),
  invoke({ Subagents: [one] }, { status: "pending" }),
  invoke(one, { status: "completed" }),
  invoke(one, { status: undefined, kind: undefined }),
  invoke(one, { status: "failed" }, { rawOutput: "  It broke.  " }),
  invoke(one, {}, { rawOutput: "Started." }),
  invoke(one, { status: "failed" }, { rawOutput: { error: "no" } }),
  invoke({ Subagents: [] }),
  invoke({ Subagents: [], Role: "r", Prompt: "p" }),
  invoke({ Subagents: [{ Role: 1, Prompt: "p" }] }),
  invoke({ Role: "", Prompt: "" }),
  invoke(undefined),
  invoke(undefined, {}, { rawOutput: "  Two subagents started.  " }),
  invoke(undefined, {}, { rawOutput: "x".repeat(9000) }),
  invoke(undefined, { detail: "the detail" }),
  invoke(undefined, {}, { rawOutput: "   ", model: "no" }),
  invoke({ ...one, model: " gemini-x " }),
  invoke({ ...one, model: "asked" }, {}, { rawOutput: { model: " ran ", conversation_id: " c-1 " } }),
  invoke(one, {}, { rawOutput: { model: "  ", conversation_id: "  " } }),
  invoke(one, { kind: "execute" }),
  invoke(one, {}, { meta: { is_mcp_tool_call: true } }),
  invoke(one, {}, { meta: null, _meta: { is_mcp_tool_call: true } }),
  call("Run invoke_subagent?", {}, input(one)),
  call("Run invoke_subagent", {}, input(one)),
  call("Running start_subagent"),
  call("Run start_subagent?"),
  call("Running invoke_subagent ", {}, input(one)),
  call("Running send_message", {}, input(one)),
  call(undefined, {}, input(one)),
  swarm({}),
  swarm({ name: "@scout", role: "reviewer", brief: " Look around. ", n: 3, tasks: ["a", " b "] }),
  swarm({ name: " scout ", role: "worker", tasks: ["only the task"] }),
  swarm({ brief: "only the brief", role: " " }),
  swarm({ brief: "both", tasks: ["parts"], role: " worker " }),
  swarm({ n: 2.9, brief: "b" }),
  swarm({ n: -4 }),
  swarm({ n: 1e9, brief: "b" }),
  swarm({ n: null }),
  swarm({ name: null }),
  swarm({ tasks: ["a", 2] }),
  swarm({ action: " ADD " }),
  swarm({ action: "status" }),
  call("Run swarm?", {}, input({ action: "add" })),
  call(" Running swarm ", {}, input({ action: "add" })),
  call("Run swarm", { kind: "execute" }, input({ action: "add" })),
  call("Run swarm", {}, input({ action: "add" }, { meta: { is_mcp_tool_call: true } })),
  call("Add 2 workers", {}, input({ action: "add", n: 2 }, { meta: { antigravity: { swarm: { tool: "swarm" } } } })),
  call("Anything", {}, input({}, { meta: { antigravity: { swarm: { tool: "swarm", action: " add " } } } })),
  call("Run swarm", {}, input({ action: "add" }, { meta: { antigravity: { swarm: { tool: "swarm", action: "" } } } })),
  call("Running invoke_subagent", {}, input(one, { meta: { antigravity: { swarm: { tool: "read_board" } } } })),
  call("Run post_message", {}, input({ action: "add" })),
  call("Run read_board", { kind: "read" }, input({ action: "add" })),
];

const out = cases.map((given) => ({
  call: given,
  report: Adapter.extractAntigravitySubagentUpdate(given) ?? null,
}));
fs.writeFileSync(
  path.join(crate, "tests/fixtures/subagents.json"),
  `${JSON.stringify(out, null, 1)}\n`,
);
