// The agents' tools: what they answer and what they store.
import { cases, child, create, delegate, finish, finished, message, model, other, parent, project, root, run, running, starting, task } from "./threads.mjs";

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

/** A folder whose own config adds a model to one of the agents. */
const folder = "/work/tree";
const scanned = (extra) => ({
  workspaceSnapshots: [
    { cwd: folder, checkedAt: "1970-01-01T00:00:00.000Z", slashCommands: [], skills: [], ...extra },
  ],
});
const folderCatalog = [
  claude(scanned({ models: [offered("claude-opus-5-5"), offered("claude-of-the-folder")] })),
  codex(scanned({})),
];

const call = (name, args, extra = {}) => ({ catalog, prepare: [...running, later], tool: { name, arguments: args }, ...extra });
const ask = (args = {}, extra) =>
  call("delegate_task", { task: "Look at it", clientRequestId: "1", ...args }, extra);
const asked = (target, extra) => ask({ target }, extra);
const status = (prepare, taskId = task("a"), caller) => {
  const wanted = call("task_status", { taskId }, { prepare: [...prepare, later] });
  return caller === undefined ? wanted : { ...wanted, tool: { ...wanted.tool, caller } };
};
const as = (caller, wanted) => ({ ...wanted, tool: { ...wanted.tool, caller } });

const cancel = (prepare, args = {}) =>
  call("task_cancel", { taskId: task("a"), clientRequestId: "1", ...args }, { prepare: [...prepare, later] });

/** The command, task and child that `ask` makes. */
const command = `command:mcp:${encodeURIComponent("credential:1")}:delegate-task:1`;
const askedChild = `thread:delegated-task:${encodeURIComponent(command)}`;
const starts = [{ work: true }, { emit: ["turnRunning", askedChild] }];
const question = (threadId) => ({
  emit: ["userInputRequest", threadId, { id: "request:1", questions: [{ id: "q", header: "Which", question: "Which one?", options: [] }] }],
});
const approval = (threadId) => ({ emit: ["approvalRequest", threadId, { id: "request:1" }] });

const says = (name, text = `Did ${name}`) => ({ emit: ["assistantMessage", child(name), text] });
const ends = (name) => [{ emit: ["turnCompleted", child(name)] }, { work: true }];
const done = (name, extra) => [...delegate(name, extra), says(name), ...ends(name)];
const parentRow = (fields) => ({
  sql: `UPDATE orchestration_v2_projection_threads SET
    payload_json = json_set(payload_json, ${Object.entries(fields).map(([key, value]) => `'$.${key}', '${value}'`).join(", ")})
    WHERE thread_id = '${parent}'`,
});
const supervised = [...running, parentRow({ runtimeMode: "approval-required" }), later];
const inFolder = [...running, parentRow({ worktreePath: folder }), later];
const toChild = (n) => ({ dispatch: message(n, { threadId: child("a"), text: "And then?" }) });
const queuedInChild = (n, extra) => ({
  dispatch: message(n, { threadId: child("a"), dispatchMode: { type: "queue_after_active" }, ...extra }),
});
/** The child delegates in its turn. */
const nestedRun = run(child("a"), 1);
const nested = delegate("n", { parentThreadId: child("a"), parentRunId: nestedRun, parentNodeId: root(nestedRun) });
/** The child gives a task to a linked environment. */
const nestedThere = {
  dispatch: {
    type: "delegated_task.remote.request",
    commandId: "command:remote:n",
    parentThreadId: child("a"),
    parentRunId: nestedRun,
    parentNodeId: root(nestedRun),
    task: "Do n",
    driver: "remote",
    modelSelection: model,
    remoteChild: { environmentId: "environment-there", threadId: "thread:there:n", label: "Laptop", title: "There n", runId: "run:there:n" },
    completionWake: "settled_only",
  },
};
const nestedThereDone = {
  dispatch: {
    type: "delegated_task.remote.complete",
    commandId: "command:remote-complete:n",
    parentThreadId: child("a"),
    taskId: "node:delegated-task:command%3Aremote%3An",
    status: "completed",
    result: "Did n",
  },
};
const worker = (name, state) => ({
  emit: ["nativeChild", child(name), { child: "thread:native-child", status: state, nativeTaskId: "native:1" }],
});
const mode = select("agent-mode", ["ask", "bypass"], { role: "mode" });
const acp = agent("acp", [offered("small", [select("provider", ["one", "two"], { currentValue: "one" })])], { driver: "acpRegistry" });
const antigravity = agent("antigravity", [offered("gemini-3.8-flash", [select("thinking", ["low", "high"], { role: "reasoning" })])]);
const withAgents = (...agents) => ({
  catalog: [...catalog, ...agents],
  providers: { claudeAgent: {}, codex: {}, ...Object.fromEntries(agents.map(({ instanceId, driver }) => [instanceId, { driver: driver === "antigravity" ? "codex" : "claudeAgent" }])) },
});
const enabled = (instances) => ({ settings: { providerInstances: instances } });

export default cases([
  { name: "tool-delegate", ...ask() },
  { name: "tool-delegate-title", ...ask({ title: "\n  Read [the] C:\\docs_x  \nmore" }) },
  { name: "tool-delegate-role", ...ask({ role: "review" }) },
  { name: "tool-delegate-role-command", ...ask({ role: "review", task: " /review it" }) },
  {
    // The same call again: its command has run, and the child has not begun.
    name: "tool-delegate-again",
    log: true,
    ...asked({ options: { gone: true } }, {
      prepare: [
        ...running,
        { dispatch: { ...delegate("a")[0].dispatch, commandId: command, task: "Look at it", completionWake: "always" } },
        later,
      ],
    }),
  },
  // Which agent, model and options.
  { name: "tool-target-alias", ...asked({ model: "Opus", options: [{ id: "effort", value: "low" }] }) },
  { name: "tool-target-record", ...asked({ model: "claude-opus-5-5", options: { effort: "low", fastMode: true } }) },
  { name: "tool-target-ultracode", ...asked({ options: { effort: "ultracode" } }, { catalog: [claude({ models: [offered(model.model, [effort, { id: "ultracode", label: "Ultracode", type: "boolean" }])] })] }) },
  { name: "tool-target-text", ...ask({ target: JSON.stringify({ providerInstanceId: "codex", model: "gpt-5.5-mini" }) }) },
  { name: "tool-target-driver", ...asked({ driverKind: "codex" }) },
  { name: "tool-target-own-driver", ...asked({ driverKind: "claudeAgent", options: [] }) },
  { name: "tool-target-other-driver", ...asked({ driverKind: "cursor" }) },
  { name: "tool-target-wrong-driver", ...asked({ driverKind: "codex", providerInstanceId: "claudeAgent" }) },
  { name: "tool-target-unknown", ...asked({ providerInstanceId: "cursor" }) },
  { name: "tool-target-unhealthy", ...asked({ providerInstanceId: "codex" }, { catalog: [claude(), codex({ installed: false, status: "error", message: "It is broken", auth: { status: "unauthenticated" } })] }) },
  { name: "tool-target-unhealthy-driver", ...asked({ driverKind: "codex" }, { catalog: [claude(), codex({ enabled: false })] }) },
  { name: "tool-target-switched-off", ...asked({ providerInstanceId: "codex" }, enabled({ codex: { driver: "codex", enabled: false }, claudeAgent: { driver: "claudeAgent", enabled: true } })) },
  { name: "tool-target-switched-off-driver", ...asked({ driverKind: "codex" }, enabled({ codex: { driver: "codex", enabled: false }, claudeAgent: { driver: "claudeAgent", enabled: true } })) },
  { name: "tool-target-starred", ...asked({ providerInstanceId: "codex" }, { settings: { favorites: [{ provider: "codex", model: "gpt-5.5-mini" }] } }) },
  { name: "tool-target-hidden", ...asked({ providerInstanceId: "codex" }, { settings: { providerModelPreferences: { codex: { hiddenModels: [other.model], modelOrder: [] } } } }) },
  { name: "tool-target-ordered", ...asked({ providerInstanceId: "codex" }, { settings: { providerModelPreferences: { codex: { hiddenModels: [], modelOrder: ["gpt-5.5-mini"] } } } }) },
  { name: "tool-target-no-model", ...asked({ providerInstanceId: "codex" }, { catalog: [claude(), agent("codex", [])] }) },
  { name: "tool-target-close-model", ...asked({ model: "anthropic/claude-haiku-5-5" }) },
  { name: "tool-target-unlisted-model", ...asked({ providerInstanceId: "codex", model: "gpt-1" }, { catalog: [claude(), agent("codex", [offered("old", [], { isLegacy: true }), ...Array.from({ length: 9 }, (_, n) => offered(`m${n}`))])] }) },
  { name: "tool-target-newer-model", ...asked({ model: "claude-next" }, { catalog: [claude({ updateRequiredModels: [{ slug: "claude-next", name: "Next", minVersion: "3.0.0" }] })] }) },
  { name: "tool-target-bad-options", ...asked({ options: [{ id: "effort", value: "vast" }, { id: "fastMode", value: "yes" }, { id: "effort", value: "low" }, { id: "size", value: "big" }] }) },
  { name: "tool-target-no-options", ...asked({ model: "claude-haiku-5-5", options: { effort: "low" } }) },
  { name: "tool-target-suffix", ...asked({ providerInstanceId: "antigravity", model: "gemini-3.8-flash-high" }, withAgents(antigravity)) },
  { name: "tool-target-switched-catalog", ...asked({ providerInstanceId: "acp", model: "large", options: { provider: "two" } }, withAgents(acp)) },
  { name: "tool-target-project", ...asked({ projectId: "project:other" }) },
  { name: "tool-target-here", ...asked({ environmentId: "environment:here", projectId: "project:delegation" }) },
  // What the child may do.
  { name: "tool-mode-narrower", ...ask({ runtimeMode: "auto-accept-edits", interactionMode: "plan" }) },
  { name: "tool-mode-inherited", ...ask({ runtimeMode: "inherit", interactionMode: "inherit" }, { prepare: supervised }) },
  { name: "tool-mode-broader", ...ask({ runtimeMode: "full-access" }, { prepare: supervised }) },
  { name: "tool-mode-broader-interaction", ...ask({ interactionMode: "default" }, { prepare: [...running, parentRow({ interactionMode: "plan" }), later] }) },
  { name: "tool-mode-not-offered", ...ask({ runtimeMode: "auto" }, { catalog: [claude({ supportedRuntimeModes: ["approval-required", "full-access"] })] }) },
  { name: "tool-mode-steps-down", ...ask({}, { catalog: [claude({ supportedRuntimeModes: ["approval-required", "auto-accept-edits"] })] }) },
  { name: "tool-mode-of-agent", ...asked({ options: { "agent-mode": "bypass" } }, { prepare: supervised, catalog: [agent("claudeAgent", [offered(model.model, [mode])])] }) },
  // Who may call.
  { name: "tool-caller-may-not", ...as({ capabilities: [] }, ask()) },
  { name: "tool-capabilities-of-folder", ...call("orchestrator_capabilities", {}, { catalog: folderCatalog, prepare: inFolder }) },
  { name: "tool-delegate-model-of-folder", ...asked({ providerInstanceId: "claudeAgent", model: "claude-of-the-folder" }, { catalog: folderCatalog, prepare: inFolder }) },
  // Waiting.
  { name: "tool-wait-result", ...ask({ mode: "wait" }), during: [...starts, later, { emit: ["assistantMessage", askedChild, "Looked"] }, { emit: ["turnCompleted", askedChild] }] },
  { name: "tool-wait-timeout", ...ask({ mode: "wait", timeoutMs: 5000 }), during: [...starts, { advance: 5000 }] },
  { name: "tool-wait-question", ...ask({ mode: "wait" }), during: [...starts, later, question(askedChild)] },
  { name: "tool-wait-approval", ...ask({ mode: "wait" }), during: [...starts, later, approval(askedChild)] },
  // How a task is.
  { name: "tool-status-starting", ...status([...running, delegate("a")[0]]) },
  { name: "tool-status-running", ...status([...running, ...delegate("a")]) },
  { name: "tool-status-question", ...status([...running, ...delegate("a"), question(child("a"))]) },
  { name: "tool-status-approval", ...status([...running, ...delegate("a"), approval(child("a"))]) },
  { name: "tool-status-done", ...status([...running, ...done("a", { completionWake: "always" })]) },
  { name: "tool-status-done-settled-only", ...status([...running, ...done("a", { completionWake: "settled_only" })]) },
  { name: "tool-status-silent", ...status([...running, ...delegate("a"), ...ends("a")]) },
  { name: "tool-status-failed", ...status([...running, ...delegate("a"), { emit: ["turnFailed", child("a"), { message: "It broke" }] }, { work: true }]) },
  { name: "tool-status-disposed", ...status([...running, ...delegate("a"), { dispatch: { type: "delegated_task.completion-delivery.dispose", commandId: "command:dispose", parentThreadId: parent, taskId: task("a") } }]) },
  { name: "tool-status-child-works-on", ...status([...running, ...done("a"), later, toChild(5), { work: true }, { emit: ["turnRunning", child("a")] }]) },
  { name: "tool-status-child-said-more", ...status([...running, ...done("a"), later, toChild(5), { work: true }, { emit: ["turnRunning", child("a")] }, later, says("a", "And that"), ...ends("a")]) },
  { name: "tool-status-waits-for-worker", ...status([...running, ...delegate("a"), worker("a", "running"), says("a"), ...ends("a")]) },
  { name: "tool-status-unknown", ...status([...running, ...delegate("a", { title: "First" }), ...delegate("b")], "node:none") },
  { name: "tool-status-unknown-only", ...status(running, "node:none") },
  { name: "tool-status-foreign", ...status([...running, ...delegate("a")], task("a"), { threadId: child("a") }) },
  // Cancelling one.
  { name: "tool-cancel-running", ...cancel([...running, ...delegate("a")]) },
  { name: "tool-cancel-reason", ...cancel([...running, ...delegate("a", { completionWake: "always" })], { reason: "Not needed" }) },
  { name: "tool-cancel-starting", ...cancel([...running, delegate("a")[0]]) },
  { name: "tool-cancel-done", ...cancel([...running, ...done("a", { completionWake: "always" })]) },
  { name: "tool-cancel-disposed", ...cancel([...running, ...done("a"), { dispatch: { type: "delegated_task.completion-delivery.dispose", commandId: "command:dispose", parentThreadId: parent, taskId: task("a") } }]) },
  { name: "tool-cancel-working-on", ...cancel([...running, ...done("a"), later, toChild(5), { work: true }, { emit: ["turnRunning", child("a")] }]) },
  { name: "tool-cancel-queue", ...cancel([...running, ...delegate("a"), queuedInChild(5, { createdBy: "agent", creationSource: "mcp", senderThreadId: parent }), queuedInChild(6)]) },
  { name: "tool-cancel-worker", ...cancel([...running, ...delegate("a"), worker("a", "running"), says("a"), ...ends("a")]) },
  { name: "tool-cancel-nested", ...cancel([...running, ...delegate("a"), ...nested]) },
  { name: "tool-cancel-nested-waiting", ...cancel([...running, ...delegate("a"), ...nested, says("a"), ...ends("a")]) },
  { name: "tool-cancel-nested-there", ...cancel([...running, ...delegate("a"), nestedThere]) },
  { name: "tool-cancel-nested-there-done", ...cancel([...running, ...delegate("a"), nestedThere, nestedThereDone]) },
  { name: "tool-cancel-above", ...cancel([...running, ...delegate("a"), parentRow({ runtimeMode: "auto" })]) },
  { name: "tool-cancel-unknown", ...cancel(running) },
]);
