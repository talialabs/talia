// What this crate's commands are compared on. `regenerate.sh` runs these
// through upstream's orchestrator (tools/upstream-decide) into `expected/`.
import {
  auto, create, finished, message, other, project, run, running, sonnet, thread, threadId,
} from "../../../talia-cmd-message/tests/upstream/cases.mjs";

export const forkId = "thread:fork";
export const point = (n) => ({ type: "run", runId: run(n) });
export const fork = (over = {}) => ({
  type: "thread.fork",
  commandId: `command:fork:${over.targetThreadId ?? forkId}`,
  sourceThreadId: threadId,
  targetThreadId: forkId,
  sourcePoint: { type: "latest_stable" },
  createdBy: "user",
  creationSource: "web",
  ...over,
});
const ungrouped = { threadGroupsEnabled: false };
const grouped = { threadGroupsEnabled: true };
const patch = (values) => ({
  sql: `UPDATE orchestration_v2_projection_threads SET payload_json = json_patch(payload_json, '${JSON.stringify(values)}') WHERE thread_id = '${threadId}'`,
});
const failed = (n) => [
  ...running(n),
  { emit: ["turnFailed", threadId, { message: "It broke", class: "unknown" }] },
  { work: true },
  { advance: 1000 },
];
const on = (thread, steps) =>
  steps.map((step) => {
    if (step.dispatch) return { dispatch: { ...step.dispatch, threadId: thread } };
    if (step.emit) return { emit: [step.emit[0], thread, ...step.emit.slice(2)] };
    return step;
  });
const inFork = (steps) => on(forkId, steps);
const forkRun = (n) => ({ type: "run", runId: `run:thread:${encodeURIComponent(forkId)}:ordinal:${n}` });
const merge = (over = {}) => ({
  type: "thread.merge_back",
  commandId: "command:merge",
  sourceThreadId: forkId,
  targetThreadId: threadId,
  sourcePoint: { type: "latest_stable" },
  createdBy: "user",
  creationSource: "web",
  ...over,
});
const two = [...thread, ...finished(1), { dispatch: fork() }, ...inFork(finished(2))];
const merged = (name, over = {}) => ({
  name: `merge-${name}`, settings: ungrouped, prepare: two, command: merge(), ...over,
});
const detach = (over = {}) => ({
  type: "provider-session.detach", commandId: "command:detach", threadId,
  providerSessionId: "provider-session:none", ...over,
});
// Drawn from the same stream in every run.
const sessionOf =
  "provider-session:provider-instance:claudeAgent:thread:thread%3Amessage:f2604e9d-55b7-45de-a716-838867faae7e";
const adopt = (projectId, over = {}) => ({
  type: "thread.project.adopt-folder", commandId: "command:adopt", threadId, projectId, ...over,
});
const target = { project: "project:new" };
const rooted = (id, root) => ({
  sql: `UPDATE projection_projects SET workspace_root = '${root}' WHERE project_id = '${id}'`,
});
const gone = (id) => ({
  sql: `UPDATE projection_projects SET deleted_at = '1970-01-01T00:00:01.000Z' WHERE project_id = '${id}'`,
});
const adopted = (name, over = {}) => ({
  name: `adopt-${name}`, prepare: [...thread, target, ...finished(1)],
  command: adopt("project:new"), tables: ["projection_projects"], ...over,
});
const forked = { name: "fork", settings: ungrouped, prepare: [...thread, ...finished(1)], command: fork() };
const named = (name, over) => ({ ...forked, name, ...over });

export default [
  forked,
  named("fork-first-of-two", {
    prepare: [...thread, ...finished(1), ...finished(2, { modelSelection: sonnet })],
    command: fork({ sourcePoint: point(1), title: "Another way" }),
  }),
  named("fork-checkpoint", {
    prepare: [...thread, ...finished(1), ...finished(2)],
    command: fork({ sourcePoint: { type: "checkpoint", checkpointId: "checkpoint:scope:checkpoint-scope%3Athread%3Athread%253Amessage%3Aname%3Aroot:name:1" } }),
  }),
  named("fork-grouped", { settings: grouped }),
  named("fork-grouped-long", {
    settings: grouped,
    prepare: [project, create({ title: `  One\u0007two ${"👩‍👩‍👧".repeat(12)} and the rest of it` }), ...finished(1)],
  }),
  named("fork-group-joins", {
    settings: grouped,
    prepare: [project, create({ group: { id: "group-1", name: "Mine" } }), ...finished(1)],
  }),
  named("fork-group-off", {
    prepare: [project, create(), ...finished(1), patch({ group: { id: "group-1", name: "Mine" } })],
  }),
  named("fork-sheds", {
    // What belongs to the source alone does not go along.
    prepare: [
      ...thread,
      ...finished(1),
      other("thread.pin"),
      other("thread.settle"),
      patch({
        titleRenamed: true,
        workflowRun: { environmentId: "env-1", runId: "wf-1", workflow: "ship", step: "build" },
        movedSubagentBranches: ["feat/a"],
        rollbackRequestId: "command:gone",
        opens: { openedAt: 3, score: 1, picks: [] },
      }),
    ],
  }),
  named("fork-running", { prepare: [...thread, ...running(1)], command: fork({ sourcePoint: point(1) }) }),
  named("fork-behind-running", { prepare: [...thread, ...finished(1), ...running(2)] }),
  named("fork-failed-turn", { prepare: [...thread, ...failed(1)], command: fork({ sourcePoint: point(1) }) }),
  named("fork-nothing-finished", { prepare: thread }),
  named("fork-unknown-run", { command: fork({ sourcePoint: point(9) }) }),
  named("fork-unknown-checkpoint", {
    command: fork({ sourcePoint: { type: "checkpoint", checkpointId: "checkpoint:none" } }),
  }),
  named("fork-onto-existing", {
    prepare: [...thread, ...finished(1), { dispatch: fork() }],
    command: fork({ commandId: "command:fork:again" }),
  }),
  named("fork-deleted", {
    prepare: [...thread, ...finished(1), other("thread.delete")],
    command: fork({ sourcePoint: point(1) }),
  }),
  named("fork-deleted-shown", {
    settings: grouped,
    prepare: [...thread, ...finished(1), { dispatch: fork() }, { advance: 5 }, other("thread.delete")],
    command: fork({ sourcePoint: point(1), targetThreadId: "thread:fork:2" }),
  }),
  named("fork-of-fork", {
    prepare: [
      ...thread,
      ...finished(1),
      { dispatch: fork() },
      { dispatch: { ...message(2, auto), threadId: forkId } },
      { work: true },
      { emit: ["turnRunning", forkId] },
      { emit: ["turnCompleted", forkId] },
      { work: true },
    ],
    command: fork({ sourceThreadId: forkId, targetThreadId: "thread:fork:2" }),
  }),
  named("fork-above-limit", { limit: { runtimeMode: "approval-required", interactionMode: "default" } }),
  named("fork-created-at", { command: fork({ createdAt: "1970-01-01T00:00:09.000Z", createdBy: "agent", creationSource: "mcp" }) }),
  merged("plain"),
  merged("run", {
    prepare: [...two, ...inFork(finished(3))],
    command: merge({ sourcePoint: forkRun(1), createdAt: "1970-01-01T00:00:09.000Z", createdBy: "agent", creationSource: "mcp" }),
  }),
  merged("again", { prepare: [...two, { dispatch: merge() }, { advance: 5 }], command: merge({ commandId: "command:merge:2" }) }),
  merged("side-chat", {
    prepare: [...thread, ...finished(1), { dispatch: fork({ sideChat: true }) }, ...inFork(finished(2))],
  }),
  merged("other-pending", {
    prepare: [
      ...two,
      { dispatch: fork({ targetThreadId: "thread:fork:2" }) },
      { dispatch: merge() },
      ...on("thread:fork:2", finished(3)),
    ],
    command: merge({ commandId: "command:merge:2", sourceThreadId: "thread:fork:2" }),
  }),
  merged("not-a-fork", { command: merge({ sourceThreadId: threadId, targetThreadId: forkId }) }),
  merged("source-deleted", { prepare: [...two, other("thread.delete", { threadId: forkId })] }),
  merged("target-archived", { prepare: [...two, other("thread.archive")] }),
  merged("target-deleted", { prepare: [...two, other("thread.delete")] }),
  merged("target-busy", { prepare: [...two, ...running(4)] }),
  merged("nothing-finished", { prepare: [...thread, ...finished(1), { dispatch: fork() }] }),
  merged("running", {
    prepare: [...thread, ...finished(1), { dispatch: fork() }, ...inFork(running(2))],
    command: merge({ sourcePoint: forkRun(1) }),
  }),
  merged("failed-turn", {
    prepare: [...thread, ...finished(1), { dispatch: fork() }, ...inFork(failed(2))],
    command: merge({ sourcePoint: forkRun(1) }),
  }),
  merged("unknown-run", { command: merge({ sourcePoint: forkRun(9) }) }),
  merged("no-fork-transfer", {
    prepare: [...two, { sql: "DELETE FROM orchestration_v2_projection_context_transfers" }],
  }),
  merged("above-limit", {
    // Its own thread is allowed; the fork copied the modes it had before.
    prepare: [...two, other("thread.runtime-mode.set", { runtimeMode: "approval-required" })],
    limit: { runtimeMode: "approval-required", interactionMode: "default" },
  }),
  { name: "detach", prepare: [...thread, ...finished(1)], command: detach({ providerSessionId: sessionOf, reason: "Enough." }) },
  { name: "detach-running", prepare: [...thread, ...running(1)], command: detach({ providerSessionId: sessionOf }) },
  { name: "detach-unknown", prepare: [...thread, ...finished(1)], command: detach() },
  adopted("plain"),
  adopted("worktree", {
    prepare: [project, create({ branch: "feat/a", worktreePath: "/elsewhere" }), target, rooted("project:new", "/elsewhere")],
  }),
  adopted("other-folder", { prepare: [...thread, target, rooted("project:new", "/elsewhere")] }),
  adopted("missing", { command: adopt("project:none") }),
  adopted("deleted-project", { prepare: [...thread, target, gone("project:new")] }),
  adopted("from-deleted-project", { prepare: [...thread, target, gone("project:message")] }),
  adopted("deleted", { prepare: [...thread, target, other("thread.delete")] }),
  adopted("side-chat", {
    prepare: [...thread, target, ...finished(1), { dispatch: fork({ sideChat: true }) }],
    command: adopt("project:new", { threadId: forkId }),
  }),
  adopted("busy", { prepare: [...thread, target, ...running(1)] }),
];
