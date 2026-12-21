import { errors, orchestrator as o, policy, restart } from "../modules.mjs";
import { chance, many, pick } from "../harness.mjs";
import {
  decodeRecords, emptyThread, runJson, runStatuses, subagentStatuses, threadJson, times,
} from "../scenarios.mjs";


const ids = (runs) => runs.map((run) => run.id);
const id = (run) => run?.id ?? null;

export default (g, scenarios) => {
  const each = (name, make) => g.each(scenarios, name, make);
  each("next_run_ordinal", (r) => [{}, o.nextRunOrdinal(r)]);
  each("is_active_run", (r) => [{}, ids(r.runs.filter(policy.isActiveRun))]);
  each("is_live_run", (r) => [{}, ids(r.runs.filter(o.isLiveRun))]);
  each("has_live_run", (r) => [{}, o.hasLiveRun(r)]);
  each("never_started", (r) => [{}, ids(r.runs.filter(restart.neverStarted))]);
  each("cancelled_before_start", (r) => [{}, ids(r.runs.filter(restart.cancelledBeforeStart))]);
  each("run_ran_after", (r) => [
    {},
    r.runs.map((a) => r.runs.map((b) => errors.runRanAfter(a, b))),
  ]);
  each("latest_executed_run", (r) => [{}, id(errors.latestExecutedRun(r.runs))]);
  each("follow_up_owner_run", (r) => [{}, id(policy.followUpOwnerRun(r.runs))]);
  each("latest_started_run", (r) => [{}, id(o.latestStartedRun(r.runs))]);
  each("latest_stable_run", (r) => [{}, id(o.latestStableRun(r))]);
  each("is_handoff_source_run", (r) => [{}, ids(r.runs.filter(o.isHandoffSourceRun))]);
  each("thread_has_unfinished_work", (r) => [{}, o.threadHasUnfinishedWork(r)]);
  each("worktree_setup_pending", (r) => [{}, o.worktreeSetupPending(r)]);
  each("worktree_pending", (r) => [
    {},
    errors.orchestrationV2WorktreePending(r.thread.worktreePath, r.runs),
  ]);
  // Threads that wait for a worktree are too rare among the random ones.
  for (let index = 0; index < 80; index++) {
    const preparing = (position) =>
      runJson(position, {
        status: pick(["preparing", "failed", "interrupted", "completed", "queued", "cancelled"]),
        startedAt: chance(0.8) ? null : times[1],
        workspacePreparation: chance(0.8) ? { type: "worktree", baseRef: "main" } : { type: "root" },
      });
    const json = {
      ...emptyThread(),
      thread: threadJson({ worktreePath: chance(0.8) ? null : "/work/tree" }),
      runs: many(1, 3, preparing),
    };
    const thread = g.thread(json);
    const r = decodeRecords(json);
    g.add("worktree_setup_pending", thread, {}, o.worktreeSetupPending(r));
    g.add(
      "worktree_pending",
      thread,
      {},
      errors.orchestrationV2WorktreePending(r.thread.worktreePath, r.runs),
    );
  }
  for (const status of runStatuses) {
    g.add("delegated_task_terminal_status", null, { status }, o.delegatedTaskTerminalStatus(status));
  }
  for (const status of subagentStatuses) {
    g.add(
      "is_terminal_delegated_task_status",
      null,
      { status },
      o.isTerminalDelegatedTaskStatus(status),
    );
  }
};
