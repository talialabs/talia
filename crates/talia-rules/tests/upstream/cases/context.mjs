// Fresh starts, compaction, forks, handoffs and the model switch divider.
import { DateTime, below, chance, decode, encode, many, pick } from "../harness.mjs";
import { boundary as b, modelSwitch as m, orchestrator as o } from "../modules.mjs";
import {
  decodeRecords,
  emptyThread,
  instances,
  messageJson,
  modelSelection,
  providerThreadIds,
  providerThreadJson,
  runJson,
  threadJson,
  transferJson,
  turnItemJson,
  providerTurnJson,
  attemptIds,
} from "../scenarios.mjs";

const id = (record) => record?.id ?? null;
const ids = (records) => records.map((record) => record.id);

/** A thread with a history: fresh starts, schedules, compactions and several provider threads. */
function historyThread() {
  const runs = many(1, 5, (index) =>
    runJson(index, {
      ...(chance(0.6) ? { status: "completed" } : {}),
      ...(chance(0.35) ? { freshContext: true } : {}),
      providerThreadId: pick(providerThreadIds),
    }),
  );
  const prompts = runs.filter(() => chance(0.8)).map((run, index) => {
    const item = turnItemJson(index);
    for (const key of ["failure", "driver", "subagentId", "origin", "providerInstanceId", "childThreadId", "prompt", "result", "toolName", "input", "monitor", "streaming"]) delete item[key];
    return {
      ...item,
      id: `prompt-${index + 1}`,
      type: "user_message",
      createdBy: "user",
      creationSource: "web",
      runId: chance(0.85) ? run.id : null,
      messageId: chance(0.9) ? run.userMessageId : "async-answer:1",
      inputIntent: pick(["turn_start", "turn_start", "queued_turn", "steer"]),
      ...(chance(0.4) ? { scheduledTaskId: pick(["schedule-1", "schedule-2"]) } : {}),
      text: pick(["hello", "/compact", "go"]),
      attachments: [],
    };
  });
  const compactions = many(0, 3, (index) => {
    const item = turnItemJson(index);
    for (const key of Object.keys(item)) {
      if (["failure", "messageId", "inputIntent", "text", "attachments", "createdBy", "creationSource", "scheduledTaskId", "subagentId", "origin", "providerInstanceId", "childThreadId", "prompt", "result", "toolName", "input", "monitor", "streaming"].includes(key)) delete item[key];
    }
    return {
      ...item,
      id: `compaction-${index + 1}`,
      type: "compaction",
      driver: "claudeAgent",
      runId: pick(runs).id,
      providerThreadId: pick(providerThreadIds),
      status: pick(["completed", "completed", "running"]),
    };
  });
  const providerThreads = providerThreadIds.filter(() => chance(0.8)).map((ptId) =>
    providerThreadJson(providerThreadIds.indexOf(ptId), {
      appThreadId: chance(0.85) ? "thread-1" : "thread-2",
      ownerNodeId: chance(0.9) ? null : "node-1",
      providerInstanceId: pick(instances.slice(0, 2)),
      firstRunOrdinal: chance(0.8) ? 1 + below(4) : null,
      lastRunOrdinal: chance(0.8) ? 1 + below(5) : null,
    }),
  );
  return {
    ...emptyThread(),
    thread: threadJson({ activeProviderThreadId: chance(0.85) ? pick(providerThreadIds) : null }),
    runs,
    turnItems: [...prompts, ...compactions],
    providerThreads,
    providerTurns: many(0, 4, (index) => providerTurnJson(index, { runAttemptId: pick(attemptIds) })),
    messages: runs.map((run, index) => messageJson(index, { id: run.userMessageId })),
    contextTransfers: many(0, 3, (index) => transferJson(index)),
  };
}

export default (g, scenarios) => {
  const histories = Array.from({ length: 300 }, () => {
    const json = historyThread();
    return { json, records: decodeRecords(json) };
  });
  for (const history of histories) history.index = g.thread(history.json);
  // The shared random threads too.
  const all = [...histories, ...scenarios.map((scenario, index) => ({ ...scenario, index }))];
  for (const { records: r, index } of all) {
    const add = (name, out, args = {}) => g.add(name, index, args, out);
    add("scheduled_run_task_id", r.runs.map((run) => b.scheduledRunTaskId(run, r.turnItems) ?? null));
    add("is_scheduled_fresh_run", r.runs.map((run) => b.isScheduledFreshRun(run, r.turnItems)));
    add("context_boundary_ordinal", b.contextBoundaryOrdinal(r));
    const since = b.turnItemsSinceContextBoundary(r);
    add("turn_items_since_context_boundary", [since.boundary, ids(since.turnItems)]);
    const compactions = r.turnItems.filter((item) => item.type === "compaction");
    const retired = b.providerThreadsRetiredByCompaction(r, compactions);
    add("provider_threads_retired_by_compaction", ids(r.providerThreads).filter((i) => retired.has(i)));
    add("provider_thread_predates_boundary",
      r.providerThreads.map((thread) => [0, 1, 3].map((n) => o.providerThreadPredatesBoundary(thread, n))));
    add("conversation_provider_thread", id(o.conversationProviderThread(r)));
    add("dispatch_provider_thread",
      r.messages.map((message) => [false, true].map((fresh) => id(o.dispatchProviderThread(r, message, fresh)))));
    add("root_provider_threads_for_provider",
      instances.map((instance) => ids(o.rootProviderThreadsForProvider(r, instance, retired))));
    add("last_delivered_run_for_provider_thread",
      providerThreadIds.map((ptId) => id(o.lastDeliveredRunForProviderThread(r, ptId))));
    add("context_source_point_for_run",
      r.runs.map((run) => encode("OrchestrationV2ContextSourcePoint", o.contextSourcePointForRun(r, run))));
    add("pending_fork_transfer", id(o.pendingForkTransferForThread(r)));
    add("pending_merge_back_transfers", ids(o.pendingMergeBackTransfersForThread(r)));
    add("latest_context_transfer", id(o.latestContextTransfer(r.contextTransfers)));
    if (r.contextTransfers.length > 0) {
      const at = "2026-01-01T03:00:00.000Z";
      const event = o.forkTransferSupersededEvent(r.contextTransfers[0], "run-1", "codex", DateTime.makeUnsafe(at));
      add("fork_transfer_superseded_event", {
        type: event.type,
        threadId: event.threadId,
        runId: event.runId,
        nodeId: null,
        providerInstanceId: event.providerInstanceId,
        payload: encode("OrchestrationV2ContextTransfer", event.payload),
      }, { now: at });
    }
    add("is_shown_user_message_item", r.turnItems.map((item) => m.isShownUserMessageItem(item)));
    add("is_model_switch_candidate", r.runs.map((run) => m.isModelSwitchCandidate(run)));
    const shown = new Set(r.turnItems.filter(m.isShownUserMessageItem).map((item) => item.messageId));
    add("anchors_model_switch", r.runs.map((run) => m.anchorsModelSwitch(run, shown)));
    const to = modelSelection();
    const baseline = chance(0.5) ? modelSelection() : null;
    const decoded = (json) => (json === null ? undefined : decode("ModelSelection", json));
    const change = m.modelSwitchSince(r, decoded(to), decoded(baseline)).modelSwitch;
    add("model_switch_since",
      change === undefined ? null : { from: encode("ModelSelection", change.from), to: encode("ModelSelection", change.to) },
      { to, baseline });
  }
  for (const historyOrigin of [null, "v1_import", "native"]) {
    for (const hasNativeHistory of [false, true]) {
      for (const hasCompletedRun of [false, true]) {
        for (const legacyImportItemCount of [0, 2]) {
          const args = { historyOrigin, hasNativeHistory, hasCompletedRun, legacyImportItemCount };
          if (historyOrigin === "native") continue;
          g.add("should_prepare_legacy_import_handoff", null, args,
            o.shouldPrepareLegacyImportHandoff({ ...args, historyOrigin: historyOrigin ?? undefined }));
        }
      }
    }
  }
  const handoffs = ["handoff-1", "handoff-2", "handoff-3"];
  for (let count = 0; count < 60; count++) {
    const list = many(0, 3, () => pick(handoffs));
    const added = chance(0.8) ? pick(handoffs) : null;
    g.add("append_context_handoff_id", null, { list, added }, o.appendContextHandoffId(list, added));
  }
};
