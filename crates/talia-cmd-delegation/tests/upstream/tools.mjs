// The agents' tools: what they answer and what they store.
import { cases, child, delegate, finish, model, other, parent, running, task } from "./threads.mjs";

const later = { advance: 1000 };
const select = (id, choices, extra = {}) => ({
  id,
  label: id,
  type: "select",
  options: choices.map((choice) => ({ id: choice, label: choice })),
  ...extra,
});
const effort = select("effort", ["low", "high", "xhigh"], { currentValue: "high" });
const fast = { id: "fastMode", label: "Fast", type: "boolean" };
const offered = (slug, options = [effort, fast], extra = {}) => ({
  slug,
  name: slug,
  isCustom: false,
  capabilities: { optionDescriptors: options },
  ...extra,
});
const agent = (instanceId, models, extra = {}) => ({
  instanceId,
  driver: instanceId,
  enabled: true,
  installed: true,
  version: "2.0.0",
  status: "ready",
  auth: { status: "authenticated" },
  checkedAt: "1970-01-01T00:00:00.000Z",
  models,
  slashCommands: [],
  skills: [],
  ...extra,
});
const claude = (extra) =>
  agent("claudeAgent", [offered("claude-opus-5-5", undefined, { aliases: ["opus"] }), offered("claude-haiku-5-5", [])], extra);
const codex = (extra) => agent("codex", [offered(other.model), offered("gpt-5.5-mini")], extra);
const catalog = [claude(), codex()];

const call = (name, args, extra = {}) => ({ catalog, tool: { name, arguments: args }, ...extra });
const ask = (args = {}, extra) =>
  call("delegate_task", { task: "Look at it", clientRequestId: "1", ...args }, extra);
const says = (name) => ({ emit: ["assistantMessage", child(name), `Did ${name}`] });
const done = (name) => [says(name), { emit: ["turnCompleted", child(name)] }, { work: true }];

export default cases([
  { name: "tool-delegate", prepare: [...running, later], ...ask() },
]);
