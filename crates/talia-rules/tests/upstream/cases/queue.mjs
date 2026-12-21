import { DateTime, below, chance, encode, many, pick } from "../harness.mjs";
import { orchestrator as o, queue } from "../modules.mjs";
import {
  attemptJson,
  decodeRecords,
  emptyThread,
  messageJson,
  nodeJson,
  runJson,
} from "../scenarios.mjs";

const id = (record) => record?.id ?? null;
const ids = (records) => records.map((record) => record.id);

export const eventSchemas = {
  "run.updated": "OrchestrationV2Run",
  "run-attempt.updated": "OrchestrationV2RunAttempt",
  "node.updated": "OrchestrationV2ExecutionNode",
};

/** A thread whose queue has several kinds of message in it. */
function queuedThread() {
  const runs = many(2, 5, (index) =>
    runJson(index, {
      ...(chance(0.8)
        ? {
            status: "queued",
            ...(chance(0.6) ? { queuePosition: pick([1, 2, 3, 3, null]) } : {}),
            ...(chance(0.2) ? { queueHeld: true } : {}),
          }
        : {}),
    }),
  );
  return {
    ...emptyThread(),
    runs,
    messages: runs.map((run, index) => messageJson(index, { id: run.userMessageId })),
    nodes: many(0, 4, nodeJson),
    attempts: many(0, 4, attemptJson),
  };
}

export default (g, scenarios) => {
  const queued = Array.from({ length: 150 }, () => {
    const json = queuedThread();
    return { json, records: decodeRecords(json), index: g.thread(json) };
  });
  const at = "2026-01-01T03:00:00.000Z";
  const now = DateTime.makeUnsafe(at);
  for (const { records: r, index } of queued) {
    g.add("is_automatic_completion_run", index, {}, r.runs.map((run) => queue.isAutomaticCompletionRun(r, run)));
    g.add("queued_runs_in_delivery_order", index, {}, ids(queue.queuedRunsInDeliveryOrder(r)));
    g.add("next_queued_run", index, {}, id(o.nextQueuedRun(r)));
    g.add("follows_current_conversation", index, {}, [undefined, ...r.messages].map(o.followsCurrentConversation));
    g.add("queued_run_model_selection", index, {},
      r.runs.map((run) => encode("ModelSelection", o.queuedRunModelSelection(r, run))));
    g.add("queue_tail_model_selection", index, {}, encode("ModelSelection", o.queueTailModelSelection(r)));
    const run = r.runs[below(r.runs.length)];
    g.add("queued_run_cancellation_events", index, { run: run.id, now: at },
      o.queuedRunCancellationEvents(r, run, now).map((event) => ({
        type: event.type,
        threadId: event.threadId,
        runId: event.runId ?? null,
        nodeId: event.nodeId ?? null,
        providerInstanceId: event.providerInstanceId ?? null,
        payload: encode(eventSchemas[event.type], event.payload),
      })));
  }
};
