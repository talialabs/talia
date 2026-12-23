// The databases the reads are compared on, as lists of events for upstream's
// projection store: recordings from `verifier/expected`, and one made to hold
// the cases the recordings do not (ties, missing values, every record type).
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

import { Contracts, Schema } from "./lib.mjs";

const expected = NodePath.resolve(
  NodePath.dirname(NodeURL.fileURLToPath(import.meta.url)),
  "../../../verifier/expected",
);

// The recordings write `null` for a key the database leaves out.
const fromRecording = Schema.decodeUnknownSync(
  Schema.toCodecJson(Contracts.OrchestrationV2DomainEvent),
);
const stored = Schema.encodeSync(Contracts.OrchestrationV2DomainEventJson);

/** The events of one recording, in the form the database keeps them. */
export function recording(path) {
  const { result } = JSON.parse(NodeFS.readFileSync(NodePath.join(expected, path), "utf8"));
  return result.storedEvents.map(({ event }) => stored(fromRecording(event)));
}

const templates = new Map();

/** The first recorded record of one kind, to take the required fields from. */
function template(path, eventType, itemType) {
  const key = `${path} ${eventType} ${itemType}`;
  if (!templates.has(key)) {
    const found = recording(path).find(
      (event) =>
        event.type === eventType && (itemType === undefined || event.payload.type === itemType),
    );
    if (!found) throw new Error(`no ${eventType} ${itemType ?? ""} in ${path}`);
    templates.set(key, found.payload);
  }
  return structuredClone(templates.get(key));
}

const SUBAGENT = "claudeAgent/subagent.json";

const at = (seconds) => new Date(Date.UTC(2026, 0, 1) + seconds * 1000).toISOString();

const threadRecord = (id, over) => {
  const thread = template(SUBAGENT, "thread.created");
  delete thread.historyOrigin;
  return {
    ...thread,
    id,
    projectId: "project:reads",
    title: id,
    lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: id },
    forkedFrom: null,
    activeProviderThreadId: null,
    createdAt: at(0),
    updatedAt: at(0),
    ...over,
  };
};

const run = (threadId, ordinal, over) => ({
  ...template(SUBAGENT, "run.updated"),
  id: `run:${ordinal}`,
  threadId,
  ordinal,
  providerThreadId: "pt:1",
  userMessageId: `msg:u${ordinal}`,
  rootNodeId: `node:r${ordinal}`,
  activeAttemptId: `att:${ordinal}`,
  status: "completed",
  requestedAt: at(ordinal * 100),
  startedAt: at(ordinal * 100 + 1),
  completedAt: at(ordinal * 100 + 50),
  checkpointId: null,
  contextHandoffId: null,
  ...over,
});

const attempt = (id, runId, attemptOrdinal, over) => ({
  ...template(SUBAGENT, "run-attempt.updated"),
  id,
  runId,
  attemptOrdinal,
  rootNodeId: runId.replace("run:", "node:r"),
  providerThreadId: "pt:1",
  status: "completed",
  ...over,
});

const node = (threadId, id, runId, over) => ({
  ...template(SUBAGENT, "node.updated"),
  id,
  threadId,
  runId,
  parentNodeId: null,
  rootNodeId: id,
  kind: "root_turn",
  status: "completed",
  providerThreadId: null,
  checkpointScopeId: null,
  startedAt: at(1),
  completedAt: at(2),
  ...over,
});

const subagent = (threadId, id, runId, over) => ({
  ...template(SUBAGENT, "subagent.updated"),
  id,
  threadId,
  runId,
  parentNodeId: runId.replace("run:", "node:r"),
  origin: "app_owned",
  providerThreadId: null,
  childThreadId: null,
  status: "completed",
  startedAt: at(1),
  completedAt: at(2),
  ...over,
});

const session = (id, over) => ({
  ...template(SUBAGENT, "provider-session.attached"),
  id,
  ...over,
});

const providerThread = (id, appThreadId, over) => ({
  ...template(SUBAGENT, "provider-thread.updated"),
  id,
  appThreadId,
  providerSessionId: null,
  ownerNodeId: null,
  status: "idle",
  firstRunOrdinal: null,
  lastRunOrdinal: null,
  ...over,
});

const providerTurn = (id, providerThreadId, runAttemptId, ordinal, over) => ({
  ...template(SUBAGENT, "provider-turn.updated"),
  id,
  providerThreadId,
  runAttemptId,
  nodeId: "node:r1",
  nativeTurnRef: { driver: "claudeAgent", nativeId: id, strength: "weak" },
  ordinal,
  status: "completed",
  ...over,
});

const message = (threadId, id, runId, seconds, over) => ({
  ...template(SUBAGENT, "message.updated"),
  id,
  threadId,
  runId,
  nodeId: null,
  text: `text of ${id}`,
  createdAt: at(seconds),
  updatedAt: at(seconds),
  ...over,
});

const ITEM_SOURCES = {
  user_message: SUBAGENT,
  assistant_message: SUBAGENT,
  reasoning: "claudeAgent/thread_rollback.json",
  command_execution: "claudeAgent/command_output_streaming.json",
  error: "acpRegistry/stop_background_work_after_failed_turn.json",
  notification: "claudeAgent/claude_background_monitor_wake.json",
  todo_list: "acpRegistry/todo_list.json",
  run_interrupt_request: "acpRegistry/stop_background_work_after_failed_turn.json",
  approval_request: "claudeAgent/tool_call_restricted_granular.json",
  file_change: "claudeAgent/claude_auto_mode.json",
  web_search: "claudeAgent/web_search.json",
};

/** A turn item of `type`; `ordinal` also dates it. */
const item = (threadId, type, id, runId, ordinal, over) => ({
  ...template(ITEM_SOURCES[type], "turn-item.updated", type),
  id,
  threadId,
  runId,
  nodeId: null,
  providerThreadId: "pt:1",
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal,
  status: "completed",
  startedAt: at(ordinal),
  completedAt: at(ordinal),
  updatedAt: at(ordinal),
  ...over,
});

const userItem = (threadId, id, runId, ordinal, messageId, over) =>
  item(threadId, "user_message", id, runId, ordinal, {
    messageId,
    text: `text of ${messageId}`,
    inputIntent: "turn_start",
    attachments: [],
    ...over,
  });

const plan = (threadId, id, runId, over) => ({
  ...template("acpRegistry/todo_list.json", "plan.updated"),
  id,
  threadId,
  runId,
  nodeId: "node:r5",
  ...over,
});

const request = (id, createdSeconds, over) => ({
  ...template("claudeAgent/tool_call_restricted_granular.json", "runtime-request.updated"),
  id,
  nodeId: "node:approval",
  providerTurnId: "turn:6b",
  createdAt: at(createdSeconds),
  ...over,
});

const scope = (threadId, id, runId, over) => ({
  ...template(SUBAGENT, "checkpoint-scope.created"),
  id,
  threadId,
  runId,
  nodeId: "node:r1",
  providerThreadId: "pt:1",
  ...over,
});

const checkpoint = (threadId, id, scopeId, runId, ordinalWithinScope, over) => ({
  ...template(SUBAGENT, "checkpoint.captured"),
  id,
  threadId,
  scopeId,
  runId,
  nodeId: "node:r1",
  ordinalWithinScope,
  appRunOrdinal: ordinalWithinScope === 0 ? null : ordinalWithinScope,
  ...over,
});

const handoff = (threadId, id, targetRunId, status, over) => ({
  id,
  threadId,
  targetRunId,
  fromProviderThreadIds: ["pt:1"],
  toProviderThreadId: "pt:2",
  coveredRunOrdinals: { from: 1, to: 2 },
  strategy: "full_thread_summary",
  status,
  summaryMessageId: null,
  summaryText: `summary of ${id}`,
  createdByProviderInstanceId: "claudeAgent",
  createdAt: at(10),
  updatedAt: at(10),
  ...over,
});

const transfer = (id, sourceThreadId, targetThreadId, status, over) => ({
  id,
  type: "fork",
  sourceThreadId,
  targetThreadId,
  sourcePoint: { threadId: sourceThreadId },
  basePoint: null,
  sourceProviderInstanceId: "claudeAgent",
  targetProviderInstanceId: null,
  targetRunId: null,
  status,
  resolution: null,
  createdBy: "user",
  error: null,
  createdAt: at(10),
  updatedAt: at(10),
  consumedAt: null,
  ...over,
});

const MAIN = "thread:main";
const OTHER = "thread:other";

const HISTORY = "thread:history";

/**
 * A long idle thread with a queued run: the case where a queued start leaves
 * out completed runs, and where prompts decide what a model switch is
 * measured from.
 */
function historyEvents(add) {
  const put = (type, payload) => add(type, HISTORY, payload);
  put("thread.created", threadRecord(HISTORY, {}));
  const historyRun = (n, over) =>
    put(
      "run.created",
      run(HISTORY, n, {
        id: `run:h${n}`,
        providerThreadId: "pt:h",
        userMessageId: `msg:h${n}`,
        rootNodeId: `node:h${n}`,
        activeAttemptId: `att:h${n}`,
        requestedAt: at(n * 100),
        startedAt: at(n * 100 + 1),
        completedAt: at(n * 100 + 50),
        ...over,
      }),
    );
  historyRun(1, {});
  historyRun(2, {});
  historyRun(3, {});
  historyRun(4, { status: "cancelled", startedAt: null, activeAttemptId: null });
  historyRun(5, { contextHandoffId: "handoff:h" });
  historyRun(6, {});
  historyRun(7, { status: "failed" });
  historyRun(8, { status: "rolled_back" });
  historyRun(9, {});
  historyRun(10, {
    userMessageId: "async-answer:h10",
    completedAt: at(2000),
  });
  historyRun(11, { userMessageId: "msg:h11" });
  historyRun(12, {
    status: "queued",
    queuePosition: 1,
    startedAt: null,
    completedAt: null,
    activeAttemptId: null,
    rootNodeId: null,
  });
  for (const n of [1, 2, 5, 9, 11]) {
    put("run-attempt.created", attempt(`att:h${n}`, `run:h${n}`, 1, { providerThreadId: "pt:h" }));
    put("provider-turn.updated", providerTurn(`turn:h${n}`, "pt:h", `att:h${n}`, n, {}));
    put("node.updated", node(HISTORY, `node:h${n}`, `run:h${n}`, { startedAt: at(n * 100) }));
  }
  put("provider-thread.updated", providerThread("pt:h", HISTORY, {}));

  const prompt = (n, ordinal, messageId, over) => {
    put("message.updated", message(HISTORY, messageId, `run:h${n}`, n * 100, {}));
    put(
      "turn-item.updated",
      userItem(HISTORY, `item:h${n}`, `run:h${n}`, ordinal, messageId, over),
    );
  };
  prompt(1, 100, "msg:h1", {});
  prompt(2, 200, "msg:h2", {});
  prompt(3, 300, "msg:h3", {});
  // Cancelled before it started: its prompt went into the next run.
  put("message.updated", message(HISTORY, "msg:h4", "run:h5", 400, {}));
  put(
    "turn-item.updated",
    userItem(HISTORY, "item:h4", "run:h5", 400, "msg:h4", { inputIntent: "steer" }),
  );
  prompt(5, 500, "msg:h5", {});
  prompt(6, 600, "msg:h6", { text: "  /Compact\u00a0" });
  prompt(7, 700, "msg:h7", {});
  put(
    "turn-item.updated",
    item(HISTORY, "error", "item:h7e", "run:h7", 701, { status: "failed" }),
  );
  prompt(8, 800, "msg:h8", {});
  prompt(9, 900, "msg:h9", {});
  prompt(10, 1000, "async-answer:h10", {});
  put(
    "message.updated",
    message(HISTORY, "msg:h11", "run:h11", 1100, {
      delegatedCompletion: { parentRunId: "run:h2", generation: 1, taskIds: [] },
    }),
  );
  put("turn-item.updated", userItem(HISTORY, "item:h11", "run:h11", 1100, "msg:h11", {}));
  put("turn-item.updated", item(HISTORY, "assistant_message", "item:h11a", "run:h11", 1101, {
    messageId: "msg:h11a",
  }));
  put(
    "message.updated",
    message(HISTORY, "msg:h11a", "run:h11", 1101, { role: "assistant" }),
  );
  put("message.updated", message(HISTORY, "msg:h12", "run:h12", 1200, {}));
}

/** The events of the made-up database, in the order they are applied. */
export function edgeEvents() {
  const events = [];
  const add = (type, threadId, payload) => {
    events.push({
      id: `event:${events.length + 1}`,
      type,
      threadId,
      occurredAt: at(events.length),
      payload,
    });
  };
  const main = (type, payload) => add(type, MAIN, payload);

  add("thread.created", MAIN, threadRecord(MAIN, {}));
  add("thread.created", OTHER, threadRecord(OTHER, {}));
  add("thread.created", "thread:empty", threadRecord("thread:empty", {}));

  main("provider-session.attached", session("ps:b", { updatedAt: at(5) }));
  main("provider-session.attached", session("ps:a", { updatedAt: at(9) }));
  add("provider-session.attached", OTHER, session("ps:a", { updatedAt: at(9) }));
  add("provider-session.attached", OTHER, session("ps:other", { updatedAt: at(1) }));

  main(
    "provider-thread.updated",
    providerThread("pt:1", MAIN, {
      providerSessionId: "ps:a",
      firstRunOrdinal: 1,
      pendingBackgroundTasks: [
        { taskId: "task:1", kind: "command", description: "sleep", runId: "run:6" },
      ],
    }),
  );
  main(
    "provider-thread.updated",
    providerThread("pt:2", MAIN, { providerSessionId: "ps:b", firstRunOrdinal: 6 }),
  );

  // Runs: an ordinary one, a fresh context, one cancelled before it started, a
  // failed one, one that left work behind, a running one and two queued.
  const delegated = (over) => ({
    disposition: "open",
    nextGeneration: 2,
    delivery: { generation: 1, messageId: "msg:wake", taskIds: ["sub:settled"] },
    ...over,
  });
  main("run.created", run(MAIN, 1, { delegatedCompletion: delegated({ delivery: null }) }));
  main("run.created", run(MAIN, 2, { freshContext: true }));
  main(
    "run.created",
    run(MAIN, 3, { status: "cancelled", startedAt: null, activeAttemptId: null }),
  );
  main("run.created", run(MAIN, 4, { status: "failed" }));
  main("run.created", run(MAIN, 5, { delegatedCompletion: delegated({}) }));
  main(
    "run.created",
    run(MAIN, 6, { status: "running", completedAt: null, activeAttemptId: "att:6b" }),
  );
  main(
    "run.created",
    run(MAIN, 7, {
      status: "queued",
      queuePosition: 1,
      startedAt: null,
      completedAt: null,
      activeAttemptId: null,
      rootNodeId: null,
    }),
  );
  main(
    "run.created",
    run(MAIN, 8, {
      status: "queued",
      queuePosition: 2,
      queueHeld: true,
      startedAt: null,
      completedAt: null,
      activeAttemptId: null,
      rootNodeId: null,
    }),
  );
  add(
    "run.created",
    OTHER,
    run(OTHER, 9, { id: "run:other", ordinal: 1, userMessageId: "msg:other" }),
  );

  main("run-attempt.created", attempt("att:6b", "run:6", 2, { status: "running" }));
  main("run-attempt.created", attempt("att:6a", "run:6", 1, { status: "failed" }));
  for (const n of [1, 2, 4, 5]) main("run-attempt.created", attempt(`att:${n}`, `run:${n}`, 1, {}));

  // Nodes: roots, finished and live leaves of old and live runs, and ties.
  for (const n of [1, 2, 4, 5]) {
    main("node.updated", node(MAIN, `node:r${n}`, `run:${n}`, { startedAt: at(n * 100) }));
  }
  main(
    "node.updated",
    node(MAIN, "node:r6", "run:6", { status: "running", startedAt: at(600), completedAt: null }),
  );
  main(
    "node.updated",
    node(MAIN, "node:old-leaf", "run:1", { kind: "tool_call", rootNodeId: "node:r1" }),
  );
  main(
    "node.updated",
    node(MAIN, "node:live-leaf", "run:6", { kind: "tool_call", rootNodeId: "node:r6" }),
  );
  main(
    "node.updated",
    node(MAIN, "node:live-running", "run:6", {
      kind: "tool_call",
      status: "running",
      rootNodeId: "node:r6",
      completedAt: null,
    }),
  );
  main(
    "node.updated",
    node(MAIN, "node:approval", "run:6", {
      kind: "approval_request",
      status: "waiting",
      parentNodeId: "node:r6",
      runtimeRequestId: "request:pending",
      completedAt: null,
      startedAt: null,
    }),
  );
  main(
    "node.updated",
    node(MAIN, "node:Reason", "run:5", { kind: "reasoning", startedAt: null }),
  );
  main("node.updated", node(MAIN, "node:plain", null, { kind: "system", startedAt: null }));

  // Tasks: settled, live, one the provider runs, and a second one of the same
  // child that was never reported back.
  const delivery = (state) => ({ state, observedByRunId: null });
  const tasks = [
    subagent(MAIN, "sub:settled", "run:1", {
      childThreadId: "thread:child1",
      providerThreadId: "pt:shared",
      completionDelivery: delivery("acknowledged"),
      startedAt: at(11),
    }),
    subagent(MAIN, "sub:running", "run:6", {
      childThreadId: "thread:child2",
      status: "running",
      completedAt: null,
      startedAt: at(12),
    }),
    subagent(MAIN, "sub:native", "run:6", {
      origin: "provider_native",
      childThreadId: "thread:child3",
      providerThreadId: "pt:sub",
      completionDelivery: delivery("delivered"),
      startedAt: at(10),
    }),
    subagent(MAIN, "sub:again", "run:1", {
      childThreadId: "thread:child1",
      completionDelivery: delivery("pending"),
      startedAt: null,
    }),
  ];
  for (const task of tasks) {
    main(
      "node.updated",
      node(MAIN, task.id, task.runId, {
        kind: "subagent",
        status: task.status,
        startedAt: task.startedAt,
      }),
    );
    main("subagent.updated", task);
  }

  main(
    "provider-thread.updated",
    providerThread("pt:owned", "thread:child3", { ownerNodeId: "sub:native" }),
  );
  main("provider-thread.updated", providerThread("pt:sub", null, {}));
  main(
    "provider-thread.updated",
    providerThread("pt:shared", "thread:child1", { providerSessionId: "ps:a" }),
  );
  add(
    "provider-thread.updated",
    OTHER,
    providerThread("pt:other", OTHER, { providerSessionId: "ps:other", firstRunOrdinal: 1 }),
  );

  main("provider-turn.updated", providerTurn("turn:6b", "pt:1", "att:6b", 6, { status: "running" }));
  main("provider-turn.updated", providerTurn("turn:6a", "pt:1", "att:6a", 5, {}));
  // The usage of an old turn is newer than that of a later one.
  const usage = (seconds) => ({ tokenUsage: { usedTokens: 5, updatedAt: at(seconds) } });
  main("provider-turn.updated", providerTurn("turn:1", "pt:1", "att:1", 1, usage(5000)));
  main("provider-turn.updated", providerTurn("turn:2", "pt:1", "att:2", 2, usage(4000)));
  main("provider-turn.updated", providerTurn("turn:5", "pt:2", "att:5", 1, {}));
  main("provider-turn.updated", providerTurn("turn:free", "pt:owned", null, 1, usage(6000)));

  main("runtime-request.updated", request("request:pending", 20, {}));
  main(
    "runtime-request.updated",
    request("request:done", 20, { status: "resolved", resolvedAt: at(21) }),
  );

  // Messages: ties that byte order and `localeCompare` order differently, one
  // queued early whose turn item comes late, and some without items.
  for (const n of [1, 2, 3, 4, 5, 6]) {
    main("message.updated", message(MAIN, `msg:u${n}`, `run:${n}`, n * 100, {}));
  }
  main("message.updated", message(MAIN, "msg:u7", "run:7", 15, {}));
  main("message.updated", message(MAIN, "msg:u8", "run:8", 801, {}));
  for (const n of [1, 2]) {
    main(
      "message.updated",
      message(MAIN, `msg:a${n}`, `run:${n}`, n * 100 + 9, { role: "assistant" }),
    );
  }
  main(
    "message.updated",
    message(MAIN, "msg:a6", "run:6", 609, { role: "assistant", streaming: true }),
  );
  main("message.updated", message(MAIN, "msg:Loose-b", null, 50, { role: "assistant" }));
  main("message.updated", message(MAIN, "msg:loose-a", null, 50, { role: "system" }));
  add("message.updated", OTHER, message(OTHER, "msg:other", "run:other", 1, {}));

  const put = (value) => main("turn-item.updated", value);
  put(userItem(MAIN, "item:u1", "run:1", 100, "msg:u1", {}));
  put(item(MAIN, "command_execution", "item:cmd1", "run:1", 101, { nodeId: "node:old-leaf" }));
  put(item(MAIN, "assistant_message", "item:a1", "run:1", 102, { messageId: "msg:a1" }));
  put(userItem(MAIN, "item:u2", "run:2", 200, "msg:u2", {}));
  put(item(MAIN, "assistant_message", "item:a2", "run:2", 201, { messageId: "msg:a2" }));
  put(item(MAIN, "web_search", "item:search", "run:2", 202, {}));
  put(userItem(MAIN, "item:u3", "run:3", 300, "msg:u3", { status: "cancelled" }));
  put(userItem(MAIN, "item:u4", "run:4", 400, "msg:u4", {}));
  put(item(MAIN, "error", "item:error", "run:4", 401, { status: "failed", nodeId: "node:r4" }));
  put(userItem(MAIN, "item:u5", "run:5", 500, "msg:u5", {}));
  put(item(MAIN, "reasoning", "item:think", "run:5", 501, { nodeId: "node:Reason" }));
  put(item(MAIN, "todo_list", "item:todo", "run:5", 502, { planId: "plan:todo" }));
  put(item(MAIN, "file_change", "item:file", "run:5", 502, {}));
  put(userItem(MAIN, "item:u6", "run:6", 600, "msg:u6", {}));
  put(
    item(MAIN, "command_execution", "item:cmd6", "run:6", 601, {
      input: " \ufeffsleep 100 && echo done  ",
      status: "running",
      nodeId: "node:live-running",
      completedAt: null,
    }),
  );
  put(
    item(MAIN, "command_execution", "item:cmd6b", "run:6", 602, {
      input: "ls -la /tmp",
      nodeId: "node:live-leaf",
    }),
  );
  const notice = (id, ordinal, over) =>
    item(MAIN, "notification", id, "run:6", ordinal, {
      source: { kind: "command" },
      summary: 'Command "sleep 100 &&…" finished (exit 0)',
      outcome: "completed",
      detail: undefined,
      ...over,
    });
  put(notice("item:notice", 603, {}));
  put(notice("item:notice-detail", 604, { detail: "already known" }));
  put(notice("item:notice-blank", 605, { detail: "  ", summary: 'Command "ls…" failed' }));
  put(notice("item:notice-none", 606, { summary: 'Command "cat…" finished' }));
  put(
    item(MAIN, "approval_request", "item:approval", "run:6", 607, {
      requestId: "request:pending",
      status: "waiting",
      nodeId: "node:approval",
    }),
  );
  put(
    item(MAIN, "assistant_message", "item:a6", "run:6", 608, {
      messageId: "msg:a6",
      status: "running",
      streaming: true,
      completedAt: null,
    }),
  );
  put(
    userItem(MAIN, "item:u7", "run:7", 700, "msg:u7", {
      inputIntent: "queued_turn",
      status: "pending",
    }),
  );
  put(item(MAIN, "run_interrupt_request", "item:stop", null, 900, {}));
  add(
    "turn-item.updated",
    OTHER,
    userItem(OTHER, "item:other", "run:other", 1, "msg:other", {}),
  );

  main("plan.updated", plan(MAIN, "plan:todo", "run:5", {}));
  main("plan.updated", plan(MAIN, "plan:Proposed", "run:4", { status: "completed" }));

  main(
    "checkpoint-scope.created",
    scope(MAIN, "scope:manual", "run:2", { kind: "manual", ordinalWithinParent: 1 }),
  );
  main("checkpoint-scope.created", scope(MAIN, "scope:root", "run:1", {}));
  main("checkpoint.captured", checkpoint(MAIN, "cp:2", "scope:root", "run:2", 2, {}));
  main("checkpoint.captured", checkpoint(MAIN, "cp:0", "scope:root", null, 0, {}));
  main("checkpoint.captured", checkpoint(MAIN, "cp:1", "scope:root", "run:1", 1, {}));
  main("checkpoint.captured", checkpoint(MAIN, "cp:m", "scope:manual", "run:2", 1, {}));

  main("context-handoff.updated", handoff(MAIN, "handoff:z", "run:2", "ready", {}));
  main("context-handoff.updated", handoff(MAIN, "handoff:a", "run:6", "pending", {}));

  main("context-transfer.created", transfer("transfer:out", MAIN, OTHER, "pending", {}));
  add(
    "context-transfer.created",
    OTHER,
    transfer("transfer:in", OTHER, MAIN, "consumed", {}),
  );

  historyEvents(add);

  return events;
}

export const edgeOutbox = [
  { effectId: "effect:checkpoint.capture:run:5", threadId: MAIN, type: "checkpoint.capture", status: "pending" },
  { effectId: "effect:checkpoint.capture:run:1", threadId: MAIN, type: "checkpoint.capture", status: "succeeded" },
  { effectId: "effect:restart-continuation:run:4", threadId: MAIN, type: "provider-runtime.continue", status: "running" },
  { effectId: "effect:checkpoint.capture:run:other", threadId: OTHER, type: "checkpoint.capture", status: "failed" },
];

/**
 * One thread for each way a turn start reads: with a native conversation the
 * provider holds it leaves completed runs out, unless something since the last
 * accepted prompt exposes them.
 */
export function turnStartScenario() {
  const events = [];
  const calls = [];
  const add = (type, threadId, payload) => {
    events.push({
      id: `event:${events.length + 1}`,
      type,
      threadId,
      occurredAt: at(events.length),
      payload,
    });
  };

  const make = (name, options = {}) => {
    const threadId = `thread:ts-${name}`;
    const pt = `pt:${name}`;
    const native = `native:${name}`;
    const id = (kind, n) => `${kind}:${name}:${n}`;
    const put = (type, payload) => add(type, threadId, payload);
    put("thread.created", threadRecord(threadId, options.thread?.(id) ?? {}));
    put("provider-session.attached", session(`ps:${name}`, { updatedAt: at(3) }));
    put(
      "provider-thread.updated",
      providerThread(pt, threadId, {
        providerSessionId: `ps:${name}`,
        nativeThreadRef: options.unbounded
          ? null
          : { driver: "claudeAgent", nativeId: native, strength: "strong" },
        firstRunOrdinal: 3,
        ...options.providerThread,
      }),
    );
    const runRecord = (n, over) =>
      run(threadId, n, {
        id: id("run", n),
        providerThreadId: pt,
        userMessageId: id("msg", n),
        rootNodeId: id("node", n),
        activeAttemptId: id("att", n),
        ...over,
      });
    const addRun = (n, over = {}, parts = {}) => {
      put("run.created", runRecord(n, over));
      put(
        "node.updated",
        node(threadId, id("node", n), id("run", n), {
          providerThreadId: pt,
          checkpointScopeId: id("scope", n),
        }),
      );
      put("checkpoint-scope.created", {
        ...scope(threadId, id("scope", n), id("run", n), {
          nodeId: id("node", n),
          providerThreadId: pt,
        }),
      });
      if (parts.attempt !== false) {
        put(
          "run-attempt.created",
          attempt(id("att", n), id("run", n), 1, {
            providerThreadId: pt,
            rootNodeId: id("node", n),
            nativeThreadId: native,
            startedAt: at(n * 100 + 1),
            completedAt: at(n * 100 + 50),
            ...parts.attempt,
          }),
        );
      }
      if (parts.turn !== false) {
        put(
          "provider-turn.updated",
          providerTurn(id("turn", n), pt, id("att", n), n, {
            nodeId: id("node", n),
            ...parts.turn,
          }),
        );
      }
      put("message.updated", message(threadId, id("msg", n), id("run", n), n * 100, parts.message ?? {}));
      put(
        "turn-item.updated",
        userItem(threadId, id("item", n), id("run", n), n * 100, id("msg", n), {
          providerThreadId: pt,
          ...parts.item,
        }),
      );
    };

    const last = options.last ?? {};
    for (let n = 1; n <= 6; n++) {
      const own = options.runs?.[n] ?? (n === 6 ? last : {});
      addRun(n, own.run, own.parts);
    }
    const starting = options.starting ?? 7;
    if (starting === 7) {
      addRun(
        7,
        { status: "starting", completedAt: null, startedAt: null, ...options.start },
        { turn: false, attempt: { status: "running", startedAt: null, completedAt: null } },
      );
    }
    options.more?.({ put, id, addRun, threadId, pt, native });
    for (const runId of [id("run", starting), id("run", 6), "run:none"]) {
      calls.push({ read: "turnStart", threadId, runId });
    }
    return { id, threadId, pt };
  };

  make("plain", {
    // The usage of an old turn is newer than the last one's.
    runs: {
      2: { parts: { turn: { tokenUsage: { usedTokens: 5, updatedAt: at(5000) } } } },
      4: { run: { delegatedCompletion: { disposition: "stopped", nextGeneration: 1, delivery: null } } },
      5: { run: { restartCancelledBackgroundWork: [] } },
    },
  });
  make("manual", {
    last: { run: { status: "interrupted" }, parts: { turn: false } },
    start: { manualContinuationOfRunId: "run:manual:6" },
  });
  make("manual-chain", {
    runs: { 5: { run: { status: "interrupted" }, parts: { turn: false } } },
    last: {
      run: { status: "interrupted", manualContinuationOfRunId: "run:manual-chain:5" },
      parts: { turn: false },
    },
    start: { manualContinuationOfRunId: "run:manual-chain:6" },
  });
  make("manual-restarted", {
    last: { run: { status: "interrupted" } },
    start: { manualContinuationOfRunId: "run:manual-restarted:6" },
    more: ({ put, id, pt }) =>
      put(
        "run-attempt.created",
        attempt(id("att", "6b"), id("run", 6), 2, {
          providerThreadId: pt,
          rootNodeId: id("node", 6),
          reason: "steering_restart",
          status: "interrupted",
        }),
      ),
  });
  make("manual-delivered", {
    last: { run: { status: "interrupted" } },
    start: { manualContinuationOfRunId: "run:manual-delivered:6" },
  });
  make("rolled-back", {
    starting: 8,
    more: ({ addRun }) => {
      addRun(8, { status: "starting", completedAt: null, startedAt: null }, { turn: false });
      addRun(9, { status: "rolled_back", ordinal: 9 });
    },
  });
  make("dropped", { last: { parts: { turn: { promptDropped: true } } } });
  make("turn-failed", { last: { parts: { turn: { status: "failed" } } } });
  make("native", { last: { parts: { attempt: { nativeThreadId: "native:elsewhere" } } } });
  make("unaccepted", { last: { parts: { attempt: { startedAt: null } } } });
  make("unstarted", { last: { run: { startedAt: null } } });
  make("restarted", { last: { run: { restartContinuationOfRunId: "run:restarted:5" } } });
  make("elsewhere", { last: { run: { providerThreadId: "pt:other" } } });
  make("ran-after", { runs: { 2: { run: { completedAt: at(9000) } } } });
  make("earlier", {
    starting: 3,
    runs: { 3: { run: { status: "starting", completedAt: null } } },
  });
  make("slash", {
    runs: { 2: { parts: { message: { text: "\u00a0\t/compact keep" } } } },
    last: { parts: { message: { text: " /help" } } },
  });
  make("slash-path", { last: { parts: { message: { text: "/src/a.ts is wrong" } } } });
  const handoffCase = (name, over) =>
    make(name, {
      more: ({ put, id, threadId, pt }) => {
        put(
          "context-handoff.updated",
          handoff(threadId, id("handoff", 1), id("run", 2), "ready", {
            toProviderThreadId: pt,
            fromProviderThreadIds: ["pt:other"],
            transferId: id("transfer", 1),
            ...over(id),
          }),
        );
        put(
          "context-transfer.updated",
          transfer(id("transfer", 1), "thread:ts-plain", threadId, "consumed", {
            type: "provider_handoff",
          }),
        );
      },
    });
  handoffCase("handoff-ready", () => ({}));
  handoffCase("handoff-injected", () => ({
    delivery: { status: "injected", nativeThreadId: "native:handoff-injected", itemIds: [] },
  }));
  handoffCase("handoff-pending", () => ({
    delivery: { status: "pending", nativeThreadId: "native:handoff-pending", itemIds: [] },
  }));
  handoffCase("handoff-target", (id) => ({
    targetRunId: id("run", 7),
    delivery: { status: "injected", nativeThreadId: "native:handoff-target", itemIds: [] },
  }));
  make("unbounded", { unbounded: true });
  make("fresh", {
    runs: {
      1: { run: { freshContext: true }, parts: { item: { ordinal: 9000 } } },
      3: { run: { freshContext: true } },
    },
    start: { freshContext: true },
  });
  const watch = (stoppedAt) => ({
    startedAt: at(1),
    headSha: null,
    failedChecks: [],
    passed: false,
    passedChecks: [],
    remarksThrough: at(1),
    remarkIds: [],
    conflicting: false,
    wakes: 0,
    stoppedAt,
  });
  const watched = (stoppedAt) => () => ({
    pullRequests: [
      {
        host: "github.com",
        repository: "owner/name",
        number: 1,
        url: "https://github.com/owner/name/pull/1",
        source: "manual",
        linkedAt: at(1),
        snapshot: null,
        stack: null,
        endedWatch: watch(stoppedAt),
      },
    ],
  });
  make("watch-stopped", { thread: watched(at(600)) });
  make("watch-earlier", { thread: watched(at(599)) });

  // Forks: whether the provider thread begins with the source's conversation.
  const fork = (name, resolution, history) => {
    const threadId = `thread:ts-${name}`;
    add(
      "thread.created",
      threadId,
      threadRecord(threadId, {
        forkedFrom: { type: "run", threadId: "thread:ts-plain", runId: "run:plain:1" },
      }),
    );
    add(
      "context-transfer.created",
      threadId,
      transfer(`transfer:${name}`, "thread:ts-plain", threadId, "consumed", { resolution }),
    );
    if (history) {
      add(
        "context-handoff.updated",
        threadId,
        handoff(threadId, `handoff:${name}`, `run:${name}:1`, "ready", { history }),
      );
    }
    add(
      "message.updated",
      threadId,
      message(threadId, `msg:${name}`, `run:${name}:1`, 1, { text: " /COMPACT ", attachments: [] }),
    );
    calls.push({ read: "turnStart", threadId, runId: `run:${name}:1` });
  };
  const portable = (name) => ({
    strategy: "portable_context",
    contextHandoffId: `handoff:${name}`,
  });
  const history = (messages) => ({ messages, coverage: "complete", omittedItems: 0 });
  fork("fork-empty", portable("fork-empty"), history([]));
  fork(
    "fork-history",
    portable("fork-history"),
    history([
      {
        role: "user",
        text: "before",
        threadId: "thread:ts-plain",
        runId: "run:plain:1",
        itemId: "item:plain:1",
        providerThreadId: "pt:plain",
        status: "completed",
        kind: "user_message",
      },
    ]),
  );
  fork("fork-native", {
    strategy: "native_fork",
    providerThreadRef: { driver: "claudeAgent", nativeId: "native:fork", strength: "strong" },
  });
  fork("fork-unresolved", null);

  // Subagents that can still report: provider-native and completed only.
  const routed = make("routable", {});
  const routable = (n, over) =>
    add(
      "subagent.updated",
      routed.threadId,
      subagent(routed.threadId, `sub:routable:${n}`, routed.id("run", 1), {
        origin: "provider_native",
        providerThreadId: routed.pt,
        childThreadId: `thread:child:${n}`,
        ...over,
      }),
    );
  routable(2, {});
  routable(1, { childThreadId: null, providerThreadId: null });
  routable(3, { status: "running" });
  routable(4, { origin: "app_owned" });

  calls.push({ read: "turnStart", threadId: "thread:none", runId: "run:plain:7" });
  return { events, calls };
}

/** A thread with several things open at once, and settled ones next to them. */
function recoveryRich(thread) {
  const rich = thread("rich");
  const { threadId, put } = rich;
  const addRun = (n, over) =>
    put(
      "run.created",
      run(threadId, n, {
        id: `run:rich:${n}`,
        rootNodeId: `node:rich:${n}`,
        userMessageId: `msg:rich:${n}`,
        activeAttemptId: `att:rich:${n}`,
        providerThreadId: "pt:rich:1",
        completedAt: at(n * 100 + 50),
        ...over,
      }),
    );
  addRun(1, { providerThreadId: "pt:rich:lost" });
  addRun(2, { providerThreadId: "pt:rich:lost" });
  // Ended after run 2 and never started, so it owns no work.
  addRun(3, {
    providerThreadId: "pt:rich:lost",
    status: "cancelled",
    startedAt: null,
    completedAt: at(900),
  });
  addRun(4, {});
  addRun(5, { status: "rolled_back" });
  addRun(6, { status: "running", completedAt: null });
  addRun(7, { status: "queued", completedAt: null, startedAt: null, queuePosition: 1 });
  addRun(8, {});
  for (const n of [1, 4, 6, 8]) {
    put(
      "run-attempt.created",
      attempt(`att:rich:${n}`, `run:rich:${n}`, 1, {
        providerThreadId: "pt:rich:1",
        rootNodeId: `node:rich:${n}`,
      }),
    );
    put(
      "provider-turn.updated",
      providerTurn(`turn:rich:${n}`, "pt:rich:1", `att:rich:${n}`, n, {
        nodeId: `node:rich:${n}`,
        status: n === 6 || n === 4 ? "running" : "completed",
      }),
    );
    put("node.updated", node(threadId, `node:rich:${n}`, `run:rich:${n}`, {}));
  }
  const open = (id, runId, over) =>
    put("node.updated", node(threadId, `node:rich:${id}`, runId, { status: "running", ...over }));
  open("root", null, {});
  open("loose", null, { kind: "tool_call" });
  open("active", "run:rich:6", { kind: "tool_call" });
  open("item", "run:rich:4", { kind: "tool_call" });
  open("native", "run:rich:4", { kind: "subagent" });
  open("asked", "run:rich:4", { kind: "user_input_request" });
  open("settled-run", "run:rich:4", { kind: "tool_call" });
  put(
    "provider-turn.updated",
    providerTurn("turn:rich:root", "pt:rich:1", null, 20, {
      nodeId: "node:rich:root",
      status: "running",
    }),
  );

  for (const [id, over] of [
    ["native", { origin: "provider_native", status: "running", providerThreadId: "pt:rich:child" }],
    ["parked", { origin: "provider_native", status: "idle", parked: true }],
    ["idle", { origin: "provider_native", status: "idle" }],
    ["done", { origin: "provider_native", status: "completed" }],
    ["app-active", { status: "running", runId: "run:rich:6" }],
    ["app-settled-run", { status: "running", runId: "run:rich:4" }],
    ["app-item", { status: "running", runId: "run:rich:4" }],
  ]) {
    put(
      "subagent.updated",
      subagent(threadId, `node:rich:${id}`, over.runId ?? "run:rich:4", over),
    );
  }

  const bindSession = (name, over) =>
    put("provider-session.attached", session(`ps:rich:${name}`, over));
  bindSession("ready", { status: "ready", updatedAt: at(9) });
  bindSession("stopped", { status: "stopped", updatedAt: at(8) });
  bindSession("stopped-active", { status: "stopped", updatedAt: at(7) });
  bindSession("error", { status: "error", extensionStatuses: [], updatedAt: at(6) });
  bindSession("detached", { status: "ready", updatedAt: at(5) });
  put("provider-session.detached", { providerSessionId: "ps:rich:detached", detachedAt: at(6) });

  const owned = (id, over, appThreadId = threadId) =>
    put("provider-thread.updated", providerThread(id, appThreadId, over));
  owned("pt:rich:1", { providerSessionId: "ps:rich:stopped-active", firstRunOrdinal: 4 });
  owned("pt:rich:lost", {
    firstRunOrdinal: 1,
    pendingBackgroundTasks: [{ taskId: "task:1", kind: "command", description: "sleep" }],
  });
  owned("pt:rich:active", { status: "active" });
  owned("pt:rich:idle", { status: "idle" });
  owned("pt:rich:item", {});
  owned("pt:rich:run-item", { firstRunOrdinal: 2 });
  owned("pt:rich:owned", { status: "active", ownerNodeId: "node:rich:root" }, null);

  const toolItem = (id, type, runId, ordinal, over) =>
    put("turn-item.updated", item(threadId, type, `item:rich:${id}`, runId, ordinal, over));
  toolItem("command", "command_execution", "run:rich:1", 100, {
    status: "running",
    providerThreadId: "pt:rich:item",
    nodeId: "node:rich:item",
  });
  toolItem("done", "command_execution", "run:rich:6", 600, { status: "completed" });
  toolItem("text", "assistant_message", "run:rich:6", 601, { status: "running" });
  toolItem("old-text", "assistant_message", "run:rich:4", 401, { status: "running" });
  toolItem("loose", "assistant_message", null, 900, {
    status: "running",
    nodeId: "node:rich:root",
  });

  for (const [id, status, kind] of [
    ["ask", "pending", "user_input"],
    ["answered", "resolved", "user_input"],
  ]) {
    put(
      "runtime-request.updated",
      request(`request:rich:${id}`, 1, { status, kind, nodeId: "node:rich:asked" }),
    );
  }

  for (const [id, n, streaming] of [
    ["live", 6, true],
    ["written", 6, false],
    ["old", 4, true],
  ]) {
    put(
      "message.updated",
      message(threadId, `msg:rich:${id}`, `run:rich:${n}`, n * 100, {
        role: "assistant",
        streaming,
      }),
    );
  }
  return threadId;
}

/**
 * One thread for each thing a server process can leave open, and some it
 * cannot; then a family of threads with subagents and side chats.
 */
export function recoveryScenario() {
  const events = [];
  const outbox = [];
  const calls = [];
  const add = (type, threadId, payload) => {
    events.push({
      id: `event:${events.length + 1}`,
      type,
      threadId,
      occurredAt: at(events.length),
      payload,
    });
  };
  let updated = 1000;
  const thread = (name, over = {}) => {
    const threadId = `thread:rc-${name}`;
    // Later threads were updated earlier, so the answer is not in id order.
    updated -= 1;
    add("thread.created", threadId, threadRecord(threadId, { updatedAt: at(updated), ...over }));
    const put = (type, payload) => add(type, threadId, payload);
    const id = (kind) => `${kind}:rc-${name}`;
    const addRun = (status, over = {}) =>
      put(
        "run.created",
        run(threadId, 1, {
          id: id("run"),
          rootNodeId: id("node"),
          userMessageId: id("msg"),
          activeAttemptId: null,
          providerThreadId: null,
          status,
          completedAt: null,
          ...over,
        }),
      );
    return { threadId, put, id, addRun };
  };

  thread("idle");
  thread("done").addRun("completed", { completedAt: at(2) });
  for (const status of ["queued", "preparing", "starting", "running", "waiting"]) {
    thread(status).addRun(status);
  }
  thread("held").addRun("queued", { queueHeld: true, queuePosition: 1 });
  thread("unheld").addRun("queued", { queueHeld: false, queuePosition: 1 });
  thread("deleted", { deletedAt: at(5) }).addRun("running");
  thread("archived", { archivedAt: at(5) }).addRun("running");
  for (const status of ["pending", "resolved"]) {
    const each = thread(`request-${status}`);
    each.put("runtime-request.updated", request(each.id("request"), 1, { status, nodeId: "node:x" }));
  }

  const bound = (name, over) => {
    const each = thread(name);
    each.put("provider-session.attached", session(each.id("ps"), over));
    return each;
  };
  bound("session-ready", { status: "ready" });
  bound("session-stopped", { status: "stopped" });
  bound("session-error", { status: "error", extensionStatuses: [] });
  bound("session-error-status", {
    status: "error",
    extensionStatuses: [{ key: "a", text: "b" }],
  });
  // A second thread bound to the first one's session: one of them is enough.
  thread("session-second").put(
    "provider-session.attached",
    session("ps:rc-session-ready", { status: "ready" }),
  );
  for (const [name, status] of [
    ["detached", "ready"],
    ["detached-error", "error"],
  ]) {
    const each = bound(name, { status, extensionStatuses: [{ key: "a", text: "b" }] });
    each.put("provider-session.detached", {
      providerSessionId: each.id("ps"),
      detachedAt: at(6),
    });
  }

  const owned = (name, over) => {
    const each = thread(name);
    each.put("provider-thread.updated", providerThread(each.id("pt"), each.threadId, over));
    calls.push({
      read: "hasProviderThread",
      threadId: each.threadId,
      providerThreadId: each.id("pt"),
    });
    return each;
  };
  owned("provider-active", { status: "active" });
  owned("provider-idle", { status: "idle" });
  owned("provider-tasks", {
    pendingBackgroundTasks: [{ taskId: "task:1", kind: "command", description: "sleep" }],
  });
  owned("provider-no-tasks", { pendingBackgroundTasks: [] });

  // A provider thread whose owner node, or whose native subagent, is elsewhere.
  const owner = thread("owner-node");
  owner.put("node.updated", node(owner.threadId, owner.id("node"), null, {}));
  const native = thread("native-parent");
  native.put(
    "subagent.updated",
    subagent(native.threadId, native.id("sub"), "run:none", {
      origin: "provider_native",
      providerThreadId: "pt:rc-held-by-child",
      status: "completed",
    }),
  );
  const holder = thread("holder");
  holder.put(
    "provider-thread.updated",
    providerThread("pt:rc-held-by-child", null, {
      status: "active",
      ownerNodeId: owner.id("node"),
    }),
  );

  // A child of a task with its own root node still open and no run.
  for (const [name, over, task] of [
    ["live-child", {}, true],
    ["live-child-run", { runId: "run:x" }, true],
    ["live-no-task", {}, false],
    ["settled-child", { status: "completed" }, true],
  ]) {
    const each = thread(name);
    each.put(
      "node.updated",
      node(each.threadId, each.id("node"), null, { status: "running", ...over }),
    );
    if (task) {
      const parent = thread(`${name}-parent`);
      parent.put(
        "subagent.updated",
        subagent(parent.threadId, parent.id("sub"), "run:none", { childThreadId: each.threadId }),
      );
    }
  }
  for (const [name, origin, status] of [
    ["native-running", "provider_native", "running"],
    ["native-done", "provider_native", "completed"],
    ["app-running", "app_owned", "running"],
  ]) {
    const each = thread(name);
    each.put(
      "subagent.updated",
      subagent(each.threadId, each.id("sub"), "run:none", { origin, status }),
    );
  }

  for (const [name, type, status, runStatus] of [
    ["item-running", "command_execution", "running", "completed"],
    ["item-rolled-back", "command_execution", "running", "rolled_back"],
    ["item-done", "command_execution", "completed", "completed"],
    ["item-message", "assistant_message", "running", "completed"],
  ]) {
    const each = thread(name);
    each.addRun(runStatus, { completedAt: at(2) });
    each.put("turn-item.updated", item(each.threadId, type, each.id("item"), each.id("run"), 1, { status }));
  }

  for (const [index, status] of ["pending", "running", "succeeded", "failed", "cancelled"].entries()) {
    const { threadId } = thread(`effect-${status}`);
    const effectId = `effect:rc:${status}`;
    outbox.push({ effectId, threadId, type: "checkpoint.capture", status, createdAt: at(index * 7) });
    calls.push({ read: "effectCreatedAt", threadId, effectId });
  }
  calls.push({ read: "effectCreatedAt", threadId: "thread:rc-idle", effectId: "effect:none" });

  // One command's effects, of several kinds; stored newest first.
  const commanded = thread("commanded");
  const effect = (name, seconds, status, type, request, attempts) => {
    const effectId = `effect:commanded:${name}`;
    outbox.push({
      effectId,
      commandId: "command:commanded",
      threadId: commanded.threadId,
      type,
      status,
      attempts,
      createdAt: at(seconds),
      request: { type, ...request },
    });
    calls.push({ read: "storedEffect", threadId: commanded.threadId, effectId });
  };
  const provider = {
    providerSessionId: "ps:x",
    providerThreadId: "pt:x",
    providerTurnId: "turn:x",
  };
  effect("late", 30, "cancelled", "provider-turn.start", { runId: "run:x" }, 2);
  effect("stop", 20, "succeeded", "provider-turn.interrupt", {
    ...provider,
    subagent: { id: "node:x", nativeTaskId: "task" },
  });
  effect("answer", 10, "failed", "runtime-request.respond", {
    providerSessionId: "ps:x",
    requestId: "request:x",
    decision: "accept",
    answers: { question: "yes", several: ["a", "b"] },
  });
  effect("go", 10, "pending", "provider-runtime.continue", {
    sourceRunId: "run:x",
    processLossCount: 2,
  });
  effect("title", 40, "running", "provider-session.apply-thread-title", { title: "Title" });
  for (const commandId of ["command:commanded", "command:none"]) {
    calls.push({ read: "commandEffects", threadId: commanded.threadId, commandId });
  }
  calls.push({ read: "storedEffect", threadId: commanded.threadId, effectId: "effect:none" });

  calls.push({ read: "recoveryRecords", threadId: recoveryRich(thread) });
  calls.push({ read: "threadsToRecover", threadId: "thread:rc-idle" });
  calls.push({ read: "hasProviderThread", threadId: "thread:rc-idle", providerThreadId: "pt:none" });
  // Asked from a thread that does not hold it.
  calls.push({
    read: "hasProviderThread",
    threadId: "thread:none",
    providerThreadId: "pt:rc-provider-idle",
  });

  const child = (name, parent, root, over = {}, lineage = {}) =>
    thread(name, {
      lineage: {
        parentThreadId: `thread:rc-${parent}`,
        relationshipToParent: "subagent",
        rootThreadId: `thread:rc-${root}`,
        ...lineage,
      },
      ...over,
    });
  thread("family");
  child("family-sub", "family", "family");
  child("family-grandchild", "family-sub", "family");
  child("family-side", "family", "family", {}, { relationshipToParent: "fork", sideChat: true });
  child("family-fork", "family", "family", {}, { relationshipToParent: "fork" });
  child("family-gone", "family", "family", { deletedAt: at(1) });
  child("family-archived", "family", "family", { archivedAt: at(1) });
  thread("stranger");
  child("stranger-sub", "stranger", "stranger");
  // Threads that work in different folders; sessions that can serve several
  // threads keep the folder of the first and do not count.
  for (const several of [false, true]) {
    const name = several ? "folders-shared" : "folders";
    const each = thread(name, { worktreePath: `/worktrees/${name}` });
    for (const status of ["ready", "error", "stopped"]) {
      const { capabilities } = session("ps:any", {});
      each.put(
        "provider-session.attached",
        session(each.id(`ps-${status}`), {
          status,
          cwd: `/sessions/${name}/${status}`,
          capabilities: {
            ...capabilities,
            sessions: {
              ...capabilities.sessions,
              supportsMultipleProviderThreadsPerSession: several,
            },
          },
        }),
      );
    }
    each.put(
      "checkpoint-scope.created",
      scope(each.threadId, each.id("scope"), null, { cwd: `/scopes/${name}` }),
    );
  }
  for (const each of events.filter((event) => event.type === "thread.created")) {
    calls.push({ read: "recoveryRecords", threadId: each.threadId });
  }
  for (const name of ["family", "family-sub", "family-gone", "family-fork", "stranger", "idle"]) {
    calls.push({ read: "liveNestedThreads", threadId: `thread:rc-${name}` });
  }
  calls.push({ read: "liveNestedThreads", threadId: "thread:none" });

  return { events, outbox, calls };
}

/** Messages that a turn took and may never have read. */
export function unreadSteersScenario() {
  const events = [];
  const outbox = [];
  const calls = [];
  let updated = 1000;
  const thread = (name, type, over, runStatus = "completed", threadOver = {}) => {
    const threadId = `thread:us-${name}`;
    // Later threads were updated earlier, two at a time.
    updated -= 1;
    const add = (type, payload) =>
      events.push({
        id: `event:${events.length + 1}`,
        type,
        threadId,
        occurredAt: at(events.length),
        payload,
      });
    const updatedAt = at(Math.floor(updated / 2));
    add("thread.created", threadRecord(threadId, { updatedAt, ...threadOver }));
    const ended = !["queued", "running", "waiting"].includes(runStatus);
    add(
      "run.created",
      run(threadId, 1, {
        id: `run:us-${name}`,
        status: runStatus,
        completedAt: ended ? at(2) : null,
      }),
    );
    const each = { status: "pending", completedAt: null, ...over };
    const [itemId, runId] = [`item:us-${name}`, `run:us-${name}`];
    add(
      "turn-item.updated",
      type === "user_message"
        ? userItem(threadId, itemId, runId, 1, `msg:us-${name}`, each)
        : item(threadId, type, itemId, runId, 1, each),
    );
    return threadId;
  };
  const steer = { inputIntent: "steer" };
  for (const status of ["completed", "interrupted", "failed", "cancelled", "rolled_back", "running", "waiting"]) {
    thread(status, "user_message", steer, status);
  }
  thread("promoted", "user_message", { inputIntent: "promoted_queued_to_steer" });
  thread("first", "user_message", { inputIntent: "turn_start" });
  thread("read", "user_message", { ...steer, status: "completed" });
  thread("dropped", "user_message", { ...steer, status: "cancelled" });
  thread("deleted", "user_message", steer, "completed", { deletedAt: at(5) });
  thread("archived", "user_message", steer, "completed", { archivedAt: at(5) });
  const notice = (source) => ({ source, summary: "Done", outcome: "completed", detail: undefined });
  thread("launch", "notification", notice({ kind: "system", launchedThreadId: "thread:x" }));
  thread("system", "notification", notice({ kind: "system" }));
  thread("command", "notification", notice({ kind: "command" }));
  thread("todo", "todo_list", {});
  calls.push({ read: "threadsWithUnreadSteers", threadId: "thread:us-completed" });

  const effect = (threadId, name, messageId, more = {}, type = "provider-turn.steer") =>
    outbox.push({
      effectId: `effect:us:${name}`,
      threadId,
      type,
      status: "succeeded",
      attempts: 1,
      // The order of storing counts, not the time.
      createdAt: at(100 - outbox.length),
      request: {
        type,
        providerSessionId: "ps:x",
        providerThreadId: "pt:x",
        providerTurnId: "turn:x",
        messageId,
        ...more,
      },
    });
  const [one, other] = ["thread:us-completed", "thread:us-failed"];
  effect(one, "b1", "msg:b", { steerFollowUpAfterRunOrdinal: 4 });
  effect(one, "a1", "msg:a", {
    modelSelection: { instanceId: "claudeAgent", model: "claude-sonnet-5" },
    steerFollowUpAfterRunOrdinal: 2,
  });
  effect(one, "a2", "msg:a", { steerFollowUpAfterRunOrdinal: 7 });
  effect(one, "old", "msg:old");
  effect(other, "elsewhere", "msg:c");
  for (const messageIds of [["msg:a", "msg:b"], ["msg:old", "msg:c"], ["msg:none"], []]) {
    calls.push({ read: "firstSteers", threadId: one, messageIds });
  }
  return { events, outbox, calls };
}
