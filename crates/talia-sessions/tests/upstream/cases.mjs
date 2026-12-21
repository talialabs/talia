// The cases of record.mjs. `stored` is what the thread holds before the first
// step. Every case ends with a shutdown.
const at = "1969-12-31T23:59:00.000Z";
const driver = "codex";
const native = (nativeId) => ({ driver, nativeId, strength: "strong" });

let count = 0;
const event = (threadId, type, payload, more = {}) => ({
  id: `event:seed-${(count += 1)}`,
  threadId,
  ...more,
  occurredAt: at,
  type,
  payload,
});

const thread = (id) =>
  event(id, "thread.created", {
    createdBy: "user",
    creationSource: "web",
    id,
    projectId: "project:1",
    title: "A thread",
    providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5.4" },
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    activeProviderThreadId: null,
    lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: id },
    forkedFrom: null,
    createdAt: at,
    updatedAt: at,
    archivedAt: null,
    settledOverride: null,
    settledAt: null,
    lastVisitedAt: null,
    deletedAt: null,
  });

const providerThread = (id, appThreadId, providerSessionId, more = {}) =>
  event(appThreadId, "provider-thread.updated", {
    id,
    driver,
    providerInstanceId: "codex",
    providerSessionId,
    appThreadId,
    ownerNodeId: null,
    nativeThreadRef: native(id),
    nativeConversationHeadRef: null,
    status: "active",
    firstRunOrdinal: 1,
    lastRunOrdinal: 1,
    handoffIds: [],
    forkedFrom: null,
    // Upstream's store answers these even if they were not stored.
    contextUsage: null,
    nativeMetadata: null,
    goal: null,
    createdAt: at,
    updatedAt: at,
    ...more,
  });

const run = (id, threadId, providerThreadId, more = {}) =>
  event(threadId, "run.created", {
    id,
    threadId,
    ordinal: 1,
    providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5.4" },
    providerThreadId,
    userMessageId: `message:${id}`,
    rootNodeId: `node:${id}`,
    activeAttemptId: `attempt:${id}`,
    status: "running",
    requestedAt: at,
    startedAt: at,
    completedAt: null,
    checkpointId: null,
    contextHandoffId: null,
    ...more,
  });

const node = (id, threadId, kind, more = {}) =>
  event(threadId, "node.updated", {
    id,
    threadId,
    runId: null,
    parentNodeId: null,
    rootNodeId: id,
    kind,
    status: "running",
    countsForRun: false,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    runtimeRequestId: null,
    checkpointScopeId: null,
    startedAt: at,
    completedAt: null,
    ...more,
  });

let ordinal = 0;
const item = (id, threadId, type, more) =>
  event(threadId, "turn-item.updated", {
    id,
    threadId,
    runId: null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: (ordinal += 1),
    status: "running",
    title: null,
    startedAt: at,
    completedAt: null,
    updatedAt: at,
    type,
    ...more,
  });

const request = (id, threadId, kind, providerSessionId, more = {}) =>
  event(threadId, "runtime-request.updated", {
    id,
    nodeId: `node:${id}`,
    providerTurnId: null,
    nativeRequestRef: native(id),
    kind,
    status: "pending",
    responseCapability: { type: "live", providerSessionId },
    createdAt: at,
    resolvedAt: null,
    ...more,
  });

const question = (id, threadId, kind, session, more) => [
  node(`node:${id}`, threadId, kind === "user_input" ? "user_input_request" : "approval_request", {
    status: "waiting",
    runtimeRequestId: id,
  }),
  request(id, threadId, kind, session, more),
  kind === "user_input"
    ? item(`item:${id}`, threadId, "user_input_request", {
        nodeId: `node:${id}`,
        status: "waiting",
        requestId: id,
        questions: [],
      })
    : item(`item:${id}`, threadId, "approval_request", {
        nodeId: `node:${id}`,
        status: "waiting",
        requestId: id,
        requestKind: "command",
      }),
];

const subagent = (id, threadId, runId, more = {}) =>
  event(threadId, "subagent.updated", {
    id,
    threadId,
    runId,
    parentNodeId: `node:${runId}`,
    origin: "provider_native",
    createdBy: "agent",
    driver,
    providerInstanceId: "codex",
    providerThreadId: null,
    childThreadId: null,
    nativeTaskRef: native(id),
    prompt: "Look at the tests",
    title: "Tests",
    model: null,
    status: "running",
    result: null,
    startedAt: at,
    completedAt: null,
    updatedAt: at,
    ...more,
  });

const T1 = "thread:1";
const T2 = "thread:2";
const S = "session:1";
const P1 = "provider-thread:1";
const P2 = "provider-thread:2";
const open = (thread = T1, session = S) => ({ do: "open", thread, session });
const release = (reason, detail) => ({ do: "release", session: S, reason, detail });
const task = { taskId: "task-1", taskType: "local_bash", description: "npm run dev", startedAt: at };

// A turn that is running a command, a tool and a subagent.
const working = (more = {}) => [
  thread(T1),
  providerThread(P1, T1, S, more),
  run("run:1", T1, P1),
  node("node:run:1", T1, "root_turn", { runId: "run:1", providerThreadId: P1 }),
  node("node:command", T1, "tool_call", { runId: "run:1", providerThreadId: P1 }),
  item("item:command", T1, "command_execution", {
    runId: "run:1",
    nodeId: "node:command",
    providerThreadId: P1,
    input: "npm test",
  }),
  item("item:tool", T1, "dynamic_tool", {
    runId: "run:1",
    providerThreadId: P1,
    toolName: "read",
    input: {},
  }),
  item("item:message", T1, "assistant_message", {
    runId: "run:1",
    providerThreadId: P1,
    messageId: "message:1",
    text: "Working",
    streaming: true,
  }),
  subagent("node:subagent", T1, "run:1"),
  node("node:subagent", T1, "subagent", { runId: "run:1", providerThreadId: P1 }),
  item("item:subagent", T1, "subagent", {
    runId: "run:1",
    nodeId: "node:subagent",
    providerThreadId: P1,
    subagentId: "node:subagent",
    origin: "provider_native",
    driver,
    providerInstanceId: "codex",
    childThreadId: null,
    prompt: "Look at the tests",
    result: null,
  }),
];

const questions = [
  thread(T1),
  providerThread(P1, T1, S),
  ...question("request:approval", T1, "command", S),
  ...question("request:input", T1, "user_input", S),
  ...question("request:other-session", T1, "command", "session:other"),
  ...question("request:later", T1, "command", S, { createdAt: "1970-01-01T01:00:00.000Z" }),
];

export const cases = [
  { name: "open and shut down", stored: [thread(T1)], steps: [open()] },
  {
    name: "open twice for one thread",
    stored: [thread(T1)],
    steps: [open(), open(), release("manual_shutdown")],
  },
  {
    name: "two threads on one session",
    stored: [thread(T1), thread(T2), providerThread(P1, T1, S), providerThread(P2, T2, S)],
    steps: [open(T1), open(T2), { do: "status", session: S, status: "running" }, release("manual_shutdown")],
  },
  {
    name: "a second thread on an exclusive session",
    exclusive: true,
    stored: [thread(T1), thread(T2)],
    steps: [open(T1), open(T2), release("manual_shutdown")],
  },
  {
    name: "a deleted thread",
    stored: [thread(T1), event(T1, "thread.deleted", { ...thread(T1).payload, deletedAt: at })],
    steps: [open()],
  },
  {
    name: "opened again after a release",
    stored: [thread(T1)],
    steps: [open(), release("manual_shutdown", "Restart."), open()],
  },
  {
    name: "detach the only thread of an exclusive session",
    exclusive: true,
    stored: working(),
    steps: [open(), { do: "detach", session: S, thread: T1, detail: "Moved." }],
  },
  {
    name: "detach one of two threads",
    stored: [thread(T1), thread(T2)],
    steps: [open(T1), open(T2), { do: "detach", session: S, thread: T1 }],
  },
  {
    name: "detach the last thread of a shared session, then shut down",
    stored: [thread(T1)],
    steps: [open(T1), { do: "detach", session: S, thread: T1 }],
  },
  { name: "shut down while a turn runs", stored: working(), steps: [open()] },
  {
    name: "release while a turn runs",
    stored: working(),
    steps: [open(), release("manual_shutdown", "Stopped.")],
  },
  {
    name: "release while a turn runs in a process that outlives its tasks",
    tasksEndWithProcess: false,
    stored: working(),
    steps: [open(), release("manual_shutdown")],
  },
  {
    name: "the process dies while a turn runs",
    stored: working({ pendingBackgroundTasks: [task] }),
    steps: [open(), { do: "end", session: S }],
  },
  {
    name: "the agent stops by itself while a turn runs",
    stored: working({ pendingBackgroundTasks: [task] }),
    steps: [open(), { do: "status", session: S, status: "stopped" }, { do: "end", session: S }],
  },
  {
    name: "a failed release tells the run what was lost",
    stored: working({ pendingBackgroundTasks: [task] }),
    steps: [open(), release("runtime_error", "Out of memory.")],
  },
  {
    name: "work that is lost under a live session",
    stored: working(),
    steps: [open(), { do: "lost", session: S, thread: T1, providerThread: P1, tasks: [task] }],
  },
  { name: "questions at a release", stored: questions, steps: [open(), release("manual_shutdown")] },
  { name: "questions at an idle release", stored: questions, steps: [open(), release("idle_timeout")] },
  { name: "questions of a dead process", stored: questions, steps: [open(), { do: "end", session: S }] },
  { name: "questions at a shutdown", stored: questions, steps: [open()] },
  {
    name: "an idle worker and a subagent with its own thread",
    stored: [
      thread(T1),
      thread("thread:child"),
      providerThread(P1, T1, S),
      run("run:1", T1, P1, { status: "completed", completedAt: at }),
      subagent("node:child", T1, "run:1", { childThreadId: "thread:child" }),
      node("node:child", T1, "subagent", { runId: "run:1", providerThreadId: P1 }),
      subagent("node:parked", T1, "run:1", { status: "idle", parked: true, completedAt: at }),
      node("node:parked", T1, "subagent", {
        runId: "run:1",
        providerThreadId: P1,
        status: "completed",
        completedAt: at,
      }),
      node("node:child-root", "thread:child", "root_turn", { providerThreadId: P1 }),
      item("item:child-text", "thread:child", "assistant_message", {
        nodeId: "node:child-root",
        messageId: "message:child",
        text: "Hm",
        streaming: true,
      }),
    ],
    steps: [open(), release("manual_shutdown")],
  },
];
