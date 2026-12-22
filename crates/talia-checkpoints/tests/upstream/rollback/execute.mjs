// What the effect `provider-thread.rollback` does to the thread: upstream's
// effect worker runs it after a rollback that was accepted.
import {
  TABLES,
  base,
  checkpoint,
  checkpointId,
  into,
  keep,
  rollback,
  set,
  text,
  threadId,
  turn,
} from "./threads.mjs";

const codex = { instanceId: "codex", model: "gpt-5.5" };
const both = { claudeAgent: {}, codex: {} };
/** The folder the thread really has, as a worktree of its own. */
const ROOT = "(SELECT workspace_root FROM projection_projects)";
const three = [...base, ...turn(3)];

const effect = (name, prepare, extra = {}, more = {}) => ({
  name,
  prepare: [...prepare, { advance: 1000 }, { dispatch: rollback(extra) }, { advance: 1000 }],
  watch: [{ work: true }],
  agentCalls: true,
  ...more,
});
const on = (selection, step) => ({ dispatch: { ...step.dispatch, modelSelection: selection } });
const switched = (n, selection) =>
  turn(n).map((step) => (step.dispatch === undefined ? step : on(selection, step)));

const planning = (n, ...plans) => [
  ...turn(n).slice(0, 4),
  ...plans.map((plan) => ({ emit: ["plan", threadId, plan] })),
  ...turn(n).slice(4),
];
const todo = (id) => ({
  id,
  kind: "todo_list",
  steps: [{ id: "step:1", text: "Look", status: "completed" }],
});

/** A stored rollback, for a second one after it. */
const once = [
  ...three,
  { advance: 1000 },
  { dispatch: { ...rollback({ ...keep, checkpointId: checkpointId(2) }), commandId: "command:first" } },
  { work: true },
];

export default [
  effect("keeps-files", three, keep),
  effect("restores-files", [...three, ...into(ROOT)]),
  effect("to-the-start", [...three, ...into(ROOT)], { checkpointId: checkpointId(0) }),
  effect("to-the-last", three, { ...keep, checkpointId: checkpointId(3) }),
  effect("a-second-time", once, keep),
  effect("runs-that-were-stopped-or-failed", [
    ...base,
    ...turn(3, threadId, "turnInterrupted"),
    ...turn(4, threadId, "turnFailed"),
  ], keep),
  effect("with-usage-and-another-native-turn", [
    ...three,
    set("provider_threads", "1 = 1", {
      contextUsage: `json('{"usedTokens":1000}')`,
      firstRunOrdinal: "1",
    }),
  ], keep),
  effect("a-checkpoint-already-stale", [...three, checkpoint(3, { status: text("stale") }, "status = 'stale',")], keep),
  effect("with-plans", [
    ...base.slice(0, 2),
    ...planning(1, todo("plan:kept")),
    // Out of order: they are superseded by id.
    ...planning(2, todo("plan:z")),
    ...planning(3, { id: "plan:a", kind: "proposed_plan", markdown: "# Do it" }, todo("plan:m")),
  ], keep),
  effect("never-started", [
    ...three,
    set("provider_threads", "1 = 1", { nativeThreadRef: "null" }),
    set("runs", "ordinal = 1", { status: text("completed") }),
    { sql: `DELETE FROM ${TABLES}_provider_turns` },
  ], { ...keep, checkpointId: checkpointId(0) }),
  // The history went to the second provider with the prompt of the second run.
  effect("a-handoff-in-a-discarded-run", [...base.slice(0, 2), ...turn(1), ...switched(2, codex), ...switched(3, codex)],
    { ...keep, checkpointId: checkpointId(2) }, { providers: both }),
  effect("the-handoff-itself-discarded", [...base.slice(0, 2), ...turn(1), ...switched(2, codex), ...switched(3, codex)],
    { ...keep, checkpointId: checkpointId(0) }, { providers: both }),
  effect("to-the-start-of-a-handoff", [
    ...base.slice(0, 2),
    ...turn(1, threadId, "turnFailed"),
    ...switched(2, codex),
    set("runs", "ordinal = 1", { status: text("failed"), checkpointId: "null" }),
    checkpoint(1, { appRunOrdinal: "null", runId: "null" }, "app_run_ordinal = NULL, run_id = NULL,"),
    {
      sql: `UPDATE ${TABLES}_checkpoints SET payload_json = json_set(payload_json, '$.nodeId',
        (SELECT json_extract(payload_json, '$.rootNodeId') FROM ${TABLES}_runs WHERE ordinal = 2))
        WHERE checkpoint_id = '${checkpointId(1)}'`,
    },
  ], keep, { providers: both }),
];
