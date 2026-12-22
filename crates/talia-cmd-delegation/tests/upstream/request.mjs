// `delegated_task.request`: a task for a child thread.
import {
  cases,
  delegate,
  finished,
  message,
  other,
  parent,
  request,
  root,
  run,
  running,
  starting,
  worktree,
} from "./threads.mjs";

const interrupt = {
  type: "run.interrupt",
  commandId: "command:interrupt",
  threadId: parent,
  runId: run(parent, 1),
};
const later = { advance: 1000 };
const worker = (status) => ({
  emit: ["nativeChild", parent, { child: "thread:native-child", status, nativeTaskId: "native:1" }],
});

export default cases([
  { name: "request-plain", prepare: [...running, later], command: request() },
  { name: "request-title", prepare: [...running, worktree, later], command: request("a", { title: "Look around" }) },
  {
    name: "request-other-agent",
    prepare: [...running, later],
    command: request("a", {
      modelSelection: { ...other, options: [{ id: "reasoningEffort", value: "high" }] },
      runtimeMode: "approval-required",
      interactionMode: "plan",
      completionWake: "settled_only",
      createdAt: "1970-01-01T00:00:00.500Z",
    }),
  },
  {
    name: "request-worktree",
    prepare: [...running, worktree, later],
    command: request("a", {
      completionWake: "always",
      workspaceStrategy: { type: "worktree", baseRef: "main" },
    }),
  },
  {
    name: "request-long",
    prepare: [...running, later],
    command: request("a", { task: `Read this\nand ${"much more ".repeat(20)}` }),
  },
  { name: "request-second", prepare: [...running, ...delegate("a"), later], command: request("b") },
  { name: "request-before-turn", prepare: starting, command: request() },
  { name: "request-finished", prepare: [...finished, later], command: request() },
  { name: "request-stopping", prepare: [...running, { dispatch: interrupt }], command: request() },
  { name: "request-no-run", prepare: running, command: request("a", { parentRunId: run(parent, 2) }) },
  {
    name: "request-foreign-node",
    prepare: running,
    command: request("a", { parentNodeId: root(run(parent, 2)) }),
  },
  {
    name: "request-unknown-agent",
    prepare: running,
    command: request("a", { modelSelection: { instanceId: "nobody", model: "none" } }),
  },
  { name: "request-no-thread", prepare: running, command: request("a", { parentThreadId: "thread:none" }) },
  {
    name: "request-background-worker",
    prepare: [
      ...running,
      worker("running"),
      { emit: ["turnItem", parent, { id: "item:worker", type: "subagent", status: "running", subagentId: "node:native:worker", origin: "provider_native", driver: "claudeAgent", providerInstanceId: "claudeAgent", childThreadId: "thread:native-child", prompt: "work", result: null }] },
      { emit: ["assistantMessage", parent, "Done"] },
      { emit: ["turnCompleted", parent] },
      { work: true },
      later,
    ],
    command: request(),
  },
  {
    name: "request-user-steered",
    prepare: [
      ...running,
      { dispatch: message(2, { dispatchMode: { type: "queue_after_active" } }) },
      later,
    ],
    command: request(),
  },
]);
