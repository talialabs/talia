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
];
