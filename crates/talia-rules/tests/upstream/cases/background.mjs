// Work that outlives a run, the idle compaction window and the interrupt row.
import { DateTime, below, chance, encode, many, pick } from "../harness.mjs";
import { background as b, compaction, ids as allocator, interrupt } from "../modules.mjs";
import {
  decodeRecords,
  emptyThread,
  nodeIds,
  nodeJson,
  providerThreadIds,
  providerThreadJson,
  providerTurnJson,
  runIds,
  runJson,
  messageJson,
  requestJson,
  threadJson,
  times,
  transferJson,
  turnItemJson,
} from "../scenarios.mjs";

const idsOf = (records) => records.map((record) => record.id);

const toolNames = [
  "mcp__t3-code__t3_thread_wait", "mcp__T3_Code__delegate_task", "mcp__other__t3_thread_wait",
  "t3-code.t3_thread_wait", "t3-code · delegate_task", "t3_code:delegate_task", "T3 Code/t3_thread_wait",
  "mcp_t3_code_delegate_task", "t3code-t3_thread_wait", "t3-code-abc_def_delegate_task",
  "t3_thread_wait", "delegate_task completed", "  t3_thread_wait  ", "Read", "x_t3_thread_wait",
  "mcp__t3-code__t3_thread_read", "t3-code-direct.delegate_task",
];

const task = () => ({
  taskId: pick(["task-1", "task-2", "native-1", "node-1", "node-2", "item-1"]),
  kind: pick(["subagent", "subagent", "command", "monitor", "background_task"]),
  ...(chance(0.6) ? { description: pick(["watch", "build"]) } : {}),
  ...(chance(0.4) ? { childThreadId: pick(["thread-2", "thread-3"]) } : {}),
  ...(chance(0.2) ? { awaited: true } : {}),
  ...(chance(0.3) ? { needsUserAction: true } : {}),
});

const link = () => ({
  host: pick(["github.com", "GitHub.com"]),
  repository: pick(["acme/app", "Acme/Lib"]),
  number: 1 + below(2),
  url: "https://github.com/acme/app/pull/1",
  source: pick(["manual", "agent", "stack-dismissed"]),
  linkedAt: times[0],
  snapshot: chance(0.5)
    ? {
        state: pick(["open", "closed", "merged"]),
        title: "A change",
        headBranch: "feature",
        baseBranch: "main",
        isDraft: false,
        updatedAt: null,
        syncedAt: times[1],
      }
    : null,
  stack: null,
  ...(chance(0.8)
    ? {
        watch: {
          startedAt: times[1],
          headSha: null,
          failedChecks: [],
          passed: false,
          passedChecks: [],
          remarksThrough: times[0],
          remarkIds: [],
          conflicting: false,
          wakes: 0,
          ...(chance(0.6) ? { checksPending: chance(0.3) } : {}),
          ...(chance(0.2) ? { until: "merged" } : {}),
        },
      }
    : {}),
});

/** A row of one of the types that can stay running. */
function workItem(index, runs) {
  const item = turnItemJson(index);
  for (const key of ["failure", "messageId", "inputIntent", "text", "attachments", "createdBy", "creationSource", "scheduledTaskId", "subagentId", "origin", "providerInstanceId", "childThreadId", "prompt", "result", "toolName", "input", "monitor", "streaming", "driver", "remoteChild"]) delete item[key];
  const base = {
    ...item,
    runId: chance(0.85) ? pick(runs).id : null,
    status: pick(["pending", "running", "running", "waiting", "completed"]),
    nativeItemRef: chance(0.3) ? { driver: "codex", nativeId: pick(["native-1", "task-1", null]), strength: "weak" } : null,
  };
  switch (pick(["command_execution", "dynamic_tool", "dynamic_tool", "subagent", "subagent", "compaction", "web_search"])) {
    case "command_execution":
      return { ...base, type: "command_execution", input: pick([" sleep 1 ", "  "]), ...(chance(0.3) ? { monitor: chance(0.7) } : {}) };
    case "dynamic_tool":
      return {
        ...base,
        type: "dynamic_tool",
        toolName: chance(0.85) ? pick(toolNames).trim() : null,
        input: pick([{}, { mode: "wait" }, { mode: "wait" }, { mode: "async" }, { persistent: true }, { persistent: "yes" }, [], "text", null]),
      };
    case "subagent":
      return {
        ...base,
        type: "subagent",
        subagentId: pick(nodeIds),
        origin: pick(["provider_native", "app_owned"]),
        driver: "claudeAgent",
        providerInstanceId: "claudeAgent",
        childThreadId: chance(0.5) ? pick(["thread-2", "thread-3"]) : null,
        ...(chance(0.25) ? { remoteChild: { environmentId: "env-1", environmentLabel: "other", label: "other", threadId: pick(["thread-2", "thread-3"]) } } : {}),
        prompt: pick(["  look  ", "  "]),
        result: null,
      };
    case "compaction":
      return { ...base, type: "compaction", driver: "claudeAgent" };
    default:
      return { ...base, type: "web_search", patterns: ["a"], results: [] };
  }
}

function workThread() {
  const runs = many(1, 3, (index) =>
    runJson(index, {
      status: pick(["completed", "completed", "completed", "failed", "waiting", "running", "rolled_back", "cancelled", "interrupted", "starting"]),
    }),
  );
  return {
    ...emptyThread(),
    thread: threadJson({
      activeProviderThreadId: chance(0.5) ? pick(providerThreadIds) : null,
      ...(chance(0.6) ? { pullRequests: many(0, 2, link) } : {}),
    }),
    runs,
    providerThreads: many(0, 2, (index) =>
      providerThreadJson(index, chance(0.8) ? { pendingBackgroundTasks: many(0, 3, task) } : {})),
    turnItems: many(0, 6, (index) => workItem(index, runs)),
  };
}

/** A thread that should compact, with a few things that can stop it. */
function idleThread() {
  const off = () => chance(0.035);
  const runs = many(1, 3, (index) =>
    runJson(index, {
      status: off() ? pick(["running", "cancelled", "failed"]) : "completed",
      completedAt: off() ? null : times[2],
      startedAt: off() ? null : times[1],
      providerThreadId: off() ? "pt-2" : "pt-1",
      providerInstanceId: off() ? "codex" : "claudeAgent",
      modelSelection: { instanceId: "claudeAgent", model: off() ? "model-b" : "model-a" },
    }),
  );
  return {
    ...emptyThread(),
    thread: threadJson({
      providerInstanceId: "claudeAgent",
      modelSelection: { instanceId: "claudeAgent", model: "model-a" },
      activeProviderThreadId: off() ? null : "pt-1",
      lineage: { parentThreadId: null, relationshipToParent: off() ? "subagent" : null, rootThreadId: "thread-1" },
      archivedAt: off() ? times[1] : null,
      deletedAt: null,
      settledAt: off() ? times[1] : null,
      settledOverride: off() ? "settled" : null,
      snoozedUntil: off() ? pick([times[0], times[5]]) : null,
    }),
    runs,
    messages: runs.map((run, index) =>
      messageJson(index, { id: run.userMessageId, text: off() ? "  /Compact " : "hello" })),
    providerThreads: [
      providerThreadJson(0, {
        driver: off() ? "codex" : "claudeAgent",
        providerInstanceId: "claudeAgent",
        pendingBackgroundTasks: off() ? [{ taskId: "t", kind: "command" }] : [],
      }),
    ],
    providerTurns: many(1, 3, (index) =>
      providerTurnJson(index, {
        providerThreadId: off() ? "pt-2" : "pt-1",
        tokenUsage: {
          usedTokens: pick([200000, 500000, 500000, 199999]),
          updatedAt: pick(times),
          ...(chance(0.9) ? { promptCacheExpiresAt: pick([times[4], times[5], times[4], "never", times[2]]) } : {}),
        },
      })),
    runtimeRequests: off() ? [requestJson(0, { status: "pending" })] : [],
    turnItems: off() ? [workItem(0, runs)] : [],
    contextTransfers: off() ? [transferJson(0, { type: "merge_back", targetThreadId: "thread-1", status: "pending" })] : [],
  };
}

export default (g) => {
  for (let count = 0; count < 200; count++) {
    const json = workThread();
    const r = decodeRecords(json);
    const index = g.thread(json);
    const latestRun = chance(0.9) ? r.runs.at(-1) : null;
    const args = {
      latestRun: latestRun?.id ?? null,
      active: chance(0.8),
      hasRuns: chance(0.8),
      hasActiveRun: chance(0.15) ? chance(0.5) : null,
    };
    const owned = chance(0.3);
    const input = {
      latestRun,
      providerThreads: r.providerThreads,
      turnItems: owned
        ? r.turnItems.map((item) => (item.type === "subagent" ? { ...item, owningProviderInstanceId: "codex" } : item))
        : r.turnItems,
      activeProviderThreadId: args.active ? r.thread.activeProviderThreadId : null,
      ...(args.hasRuns ? { runs: r.runs } : {}),
      ...(args.hasActiveRun === null ? {} : { hasActiveRun: args.hasActiveRun }),
      pullRequests: r.thread.pullRequests,
    };
    const tasks = b.derivePendingBackgroundWork(input);
    g.add("pending_background_work", index, { ...args, owned },
      tasks.map((t) => encode("OrchestrationV2PendingBackgroundTask", t)));
    g.add("running_subagent_count", index, args, b.deriveRunningSubagentCount(input));
    g.add("has_pending_background_subagent", index, { ...args, owned },
      [null, "claudeAgent", "codex"].map((instance) => b.hasPendingBackgroundSubagent(tasks, instance ?? undefined)));
    g.add("background_work_holds_completion", index, { ...args, owned }, b.backgroundWorkHoldsCompletion(tasks));
    g.add("background_work_needs_user_action", index, { ...args, owned }, b.backgroundWorkNeedsUserAction(tasks));
    g.add("monitor_holds_wake_completion", index, { ...args, owned },
      [false, true].map((latestRunBackgroundWake) =>
        b.monitorHoldsWakeCompletion({ latestRunBackgroundWake, pendingBackgroundTasks: tasks })));
    g.add("pending_background_turn_items", index, {}, idsOf(b.pendingBackgroundTurnItems({ turnItems: r.turnItems, runs: r.runs })));
    g.add("turn_item_update_can_end_background_work", index, {}, r.turnItems.map(b.turnItemUpdateCanEndBackgroundWork));
    g.add("blocked_on_thread_wait", index, {},
      r.runs.map((run) => b.deriveBlockedOnThreadWait({ activeRun: run, turnItems: r.turnItems })));
  }
  // One row at a time, so that a waiting row is often the only one.
  for (const toolName of toolNames) {
    for (const mode of ["wait", "async"]) {
      const json = {
        ...emptyThread(),
        runs: [runJson(0, { status: "running" })],
        turnItems: [{
          id: "item-1", threadId: "thread-1", runId: runIds[0], nodeId: null, providerThreadId: null,
          providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: 1, status: "running",
          title: null, startedAt: null, completedAt: null, updatedAt: times[0],
          type: "dynamic_tool", toolName: toolName.trim(), input: { mode },
        }],
      };
      const r = decodeRecords(json);
      g.add("blocked_on_thread_wait", g.thread(json), {},
        r.runs.map((run) => b.deriveBlockedOnThreadWait({ activeRun: run, turnItems: r.turnItems })));
    }
  }
  for (let count = 0; count < 200; count++) {
    const json = idleThread();
    const r = decodeRecords(json);
    const now = pick([times[2], times[3], times[4], times[5]]);
    const window = compaction.idleCompactionWindow(r, Date.parse(now));
    g.add("idle_compaction_window", g.thread(json), { now }, window);
  }
  const at = "2026-01-01T03:00:00.000Z";
  for (let count = 0; count < 12; count++) {
    const json = {
      ...emptyThread(),
      runs: [runJson(below(4))],
      nodes: [nodeJson(0)],
      providerThreads: [providerThreadJson(0)],
    };
    const r = decodeRecords(json);
    const reason = chance(0.6) ? pick(["Out of memory", ""]) : null;
    g.add("interrupt_result_turn_item", g.thread(json), { reason, at },
      encode("OrchestrationV2TurnItem", interrupt.makeInterruptResultTurnItem({
        idAllocator: { derive: allocator.derive },
        run: r.runs[0],
        rootNode: r.nodes[0],
        providerThread: r.providerThreads[0],
        reason: reason ?? undefined,
        completedAt: DateTime.makeUnsafe(at),
      })));
  }
};
