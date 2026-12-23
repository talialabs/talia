// Writes tests/fixtures/devin.json: what upstream's `devinAcp.ts` makes of
// Devin's updates, calls and messages.
import * as fs from "node:fs";
import { crate, load } from "./upstream.mjs";

const devin = await load("packages/provider-acp-registry/src/server/devinAcp.ts");

const context = (parentAgentId) => ({ "cognition.ai/subagent_context": { parentAgentId } });
const message = (id) => ({ "cognition.ai/streamingMessageId": id });
const chunk = (_meta, sessionUpdate = "agent_message_chunk", more = {}) => ({
  sessionUpdate,
  content: { type: "text", text: "word" },
  ...(_meta === undefined ? {} : { _meta }),
  ...more,
});
const updates = [
  chunk(),
  chunk(null),
  chunk([]),
  chunk(context("root")),
  chunk(context("child")),
  chunk(context("")),
  chunk(context(7)),
  chunk({ "cognition.ai/subagent_context": "child" }),
  chunk(message("m1")),
  chunk(message("m1"), "agent_thought_chunk", { messageId: "own" }),
  chunk(message("m1"), "user_message_chunk"),
  chunk(message(4)),
  chunk({ ...message("m2"), ...context("child") }),
  { sessionUpdate: "tool_call", toolCallId: "c", title: "Tool", _meta: context("child") },
  { sessionUpdate: "plan", entries: [], _meta: { ...context("child"), ...message("m3") } },
].map((update) => {
  const params = { sessionId: "s", update };
  return { params, becomes: devin.normalizeDevinSessionUpdate(structuredClone(params)) };
});

const name = { "cognition.ai/inferenceToolName": "exec" };
const titles = [];
for (const title of [undefined, "", "Tool", "tool", "Read a file"]) {
  for (const meta of [undefined, name, { "cognition.ai/inferenceToolName": 3 }]) {
    const tool = { toolCallId: "t", ...(title === undefined ? {} : { title }), data: { meta } };
    titles.push({
      title: title ?? null,
      meta: meta ?? null,
      becomes: devin.normalizeDevinToolCall(tool).title ?? null,
    });
  }
}

const started = (more) => ({ "cognition.ai/subagent_started": more });
const completed = (more) => ({ "cognition.ai/subagent_completed": more });
const calls = [
  undefined,
  {},
  started({}),
  started("child"),
  started({ agentId: "child" }),
  started({ agentId: "child", title: "Look", task: "Look.", model: "SWE", depth: 1 }),
  started({ agentId: "child", title: 1, task: 2, model: 3 }),
  completed({ agentId: "child" }),
  completed({ agentId: "child", success: true, summary: "Seen." }),
  completed({ agentId: "child", success: false, summary: "Lost." }),
  completed({ agentId: "child", success: 0, summary: 5 }),
  completed({ success: true }),
  { ...started({ agentId: "a", title: "A", task: "Do." }), ...completed({ agentId: "b" }) },
  { ...started({ agentId: "a", title: "A", task: "Do." }), ...completed({}) },
].map((meta) => ({
  meta: meta ?? null,
  report: devin.extractDevinSubagentUpdate({ toolCallId: "t", data: { meta } }) ?? null,
}));

const skills = ["review", "deploy:prod"];
const texts = [
  "$review this",
  "please $review, then $deploy:prod.",
  "$other and $review",
  "costs $20 or a$review",
  "**$review** (€review)",
  "/review",
  "$review$review",
  "$Review",
  "",
].map((text) => ({ text, becomes: devin.rewriteDevinSkillMentions(text, new Set(skills)) }));

fs.writeFileSync(
  `${crate}tests/fixtures/devin.json`,
  `${JSON.stringify({ updates, titles, calls, skills, texts }, null, 1)}\n`,
);
