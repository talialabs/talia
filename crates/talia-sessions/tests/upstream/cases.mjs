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

const thread = (id, more = {}) =>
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
    ...more,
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

// Timers. A step never waits past the next one that is due, because the clocks
// of the two servers move on differently while one works.
const minute = 60_000;
const wait = (ms) => ({ do: "wait", ms });
const waits = (count, ms) => Array.from({ length: count }, () => wait(ms));
const now = (change) => ({ do: "works", now: change });
const on = (action, native = [P1, T1], ordinal = 1) => ({ do: action, session: S, native, ordinal });
const get = { do: "get", session: S };
const detach = (id, handoff) => ({ do: "detach", session: S, thread: id, handoff });
const status = (value) => ({ do: "status", session: S, status: value });
const output = { do: "output", session: S, thread: T1 };
const store = (event) => ({ do: "store", event });
const says = {
  do: "says",
  session: S,
  event: item("item:says", T1, "assistant_message", {
    messageId: "message:1",
    text: "Still at it",
    streaming: true,
  }),
};
const one = { stored: [thread(T1), providerThread(P1, T1, S)] };
const alone = { ...one, exclusive: true };
const second = [P2, T2];
const two = {
  stored: [thread(T1), thread(T2), providerThread(P1, T1, S), providerThread(P2, T2, S)],
};
// `thread:2` is a task of `thread:1`.
const task2 = (delivery, more = {}) =>
  subagent("node:task", T1, null, {
    origin: "app_owned",
    childThreadId: T2,
    status: "completed",
    completedAt: at,
    ...(delivery && { completionDelivery: { state: delivery, observedByRunId: null } }),
    ...more,
  });
const family = (...more) => ({
  stored: [
    thread(T1),
    thread(T2, {
      lineage: { parentThreadId: T1, relationshipToParent: "subagent", rootThreadId: T1 },
      forkedFrom: { type: "node", threadId: T1, nodeId: "node:task" },
    }),
    providerThread(P1, T1, S),
    providerThread(P2, T2, S),
    ...more,
  ],
});
const both = [open(T1), open(T2), on("start"), on("start", second)];
// The task's turn ends while its parent goes on.
const taskEnds = [...both, on("terminal", second), wait(2 * minute)];
// A subagent of the agent's own whose native thread has a thread of its own.
const P3 = "provider-thread:child";
const child = [
  thread("thread:child"),
  node("node:child", T1, "subagent", { providerThreadId: P3 }),
  providerThread(P3, "thread:child", S, { ownerNodeId: "node:child" }),
];

// A client that follows a thread keeps the process of an agent that asks for it.
const look = (thread = T1) => ({ do: "view", thread });
const leave = (thread = T1) => ({ do: "unview", thread });
// Only a thread that was loaded keeps the process.
const ran = [open(), on("resume"), on("start"), on("terminal")];
const viewed = [
  {
    name: "idle, somebody looks at the thread",
    ...one,
    steps: [...ran, look(), wait(2 * minute), wait(2 * minute), wait(4 * minute - 1), wait(1), wait(2 * minute)],
  },
  {
    name: "idle, somebody looks and leaves",
    ...one,
    steps: [...ran, look(), wait(3 * minute), leave(), wait(minute - 1), wait(1), wait(2 * minute)],
  },
  {
    name: "idle, somebody looks at one of two threads",
    ...two,
    steps: [
      ...both,
      on("resume"),
      on("resume", second),
      look(T2),
      on("terminal", second),
      wait(2 * minute),
      wait(5 * minute),
      wait(minute),
      on("terminal"),
      wait(2 * minute),
    ],
  },
  {
    name: "idle, somebody looks at a thread of an exclusive session",
    ...alone,
    steps: [...ran, look(), wait(2 * minute)],
  },
  {
    name: "idle, somebody looks and nothing resumes",
    ...one,
    canResume: false,
    steps: [...ran, look(), wait(8 * minute), wait(22 * minute - 1), wait(1)],
  },
  {
    name: "idle, somebody looks at another thread",
    ...one,
    steps: [...ran, look(T2), wait(2 * minute)],
  },
];
const idle = [
  ...viewed,
  { name: "idle", ...alone, steps: [open(), wait(2 * minute - 1), wait(1)] },
  {
    name: "idle, an agent that forgets",
    ...alone,
    canResume: false,
    steps: [open(), ...waits(14, 2 * minute), wait(2 * minute - 1), wait(1)],
  },
  {
    name: "idle, an agent with a time of its own",
    ...alone,
    idle: 1000,
    steps: [open(), wait(999), wait(1)],
  },
  ...[
    ["looked up", get],
    ["opened again", open()],
    ["steered", on("steer")],
    ["interrupted", on("interrupt")],
    ["answered", { do: "respond", session: S }],
    ["the agent says something", says],
    ["its status changes", status("running")],
    ["its status is told again", status("ready")],
    ["a command prints", output],
  ].map(([name, step]) => ({
    name: `idle, ${name}`,
    ...alone,
    steps: [open(), wait(minute), step, wait(minute), wait(minute)],
  })),
  {
    name: "idle after a turn",
    ...alone,
    steps: [
      open(),
      wait(minute),
      on("start"),
      ...waits(5, minute),
      says,
      get,
      ...waits(5, minute),
      on("terminal"),
      wait(2 * minute - 1),
      wait(1),
    ],
  },
  {
    name: "idle after a turn that was refused",
    ...alone,
    steps: [open(), wait(minute), now({ refuse: true }), on("start"), wait(minute), wait(minute)],
  },
  {
    name: "idle after a turn that never ended",
    ...alone,
    steps: [open(), on("start"), on("start", [P1, T1], 2), on("terminal"), ...waits(5, minute)],
  },
  {
    name: "idle after a start that was held",
    ...alone,
    steps: [open(), wait(minute), on("hold"), wait(minute), wait(minute)],
  },
  {
    name: "idle, work that ends with the process",
    ...alone,
    canResume: false,
    steps: [
      open(),
      now({ process: true }),
      ...waits(10, 30 * minute),
      now({ process: false }),
      wait(30 * minute),
    ],
  },
  {
    name: "idle, work that outlives the process",
    ...alone,
    canResume: false,
    tasksEndWithProcess: false,
    steps: [open(), now({ process: true }), ...waits(8, 30 * minute), wait(30 * minute)],
  },
  ...[
    ["prints", output],
    ["is reported", says],
  ].map(([name, step]) => ({
    name: `idle, work that outlives the process and ${name}`,
    ...alone,
    canResume: false,
    tasksEndWithProcess: false,
    steps: [
      open(),
      now({ process: true }),
      ...waits(6, 30 * minute),
      wait(10 * minute),
      step,
      ...waits(8, 30 * minute),
      wait(30 * minute),
    ],
  })),
  {
    name: "idle, work and somebody looks",
    ...alone,
    canResume: false,
    tasksEndWithProcess: false,
    steps: [open(), now({ process: true }), ...waits(6, 30 * minute), get, ...waits(3, 30 * minute)],
  },
  {
    name: "idle, a turn between work",
    ...alone,
    canResume: false,
    tasksEndWithProcess: false,
    steps: [
      open(),
      now({ process: true }),
      ...waits(6, 30 * minute),
      on("start"),
      on("terminal"),
      ...waits(9, 30 * minute),
    ],
  },
  {
    name: "one of two threads is idle",
    ...two,
    steps: [
      ...both,
      wait(minute),
      on("terminal"),
      wait(2 * minute - 1),
      wait(1),
      status("ready"),
      open(T1),
      on("resume"),
      on("start", [P1, T1], 2),
    ],
  },
  { name: "the last thread is idle", ...one, steps: [open(), on("start"), on("terminal"), wait(2 * minute)] },
  {
    name: "a thread becomes idle, then the process",
    ...one,
    steps: [
      open(),
      on("start"),
      on("terminal"),
      wait(minute),
      get,
      wait(minute),
      wait(minute),
      open(),
    ],
  },
  {
    name: "an idle thread is loaded again in time",
    ...two,
    steps: [
      ...both,
      on("resume"),
      on("terminal"),
      wait(minute),
      on("resume"),
      wait(minute),
      wait(minute),
      on("start", [P1, T1], 2),
      on("terminal", [P1, T1], 2),
      wait(2 * minute),
    ],
  },
  {
    name: "a loaded thread that never got a turn",
    ...two,
    steps: [open(T1), open(T2), on("start", second), on("resume"), ...waits(3, 2 * minute)],
  },
  {
    name: "an idle thread that still works",
    ...two,
    steps: [
      ...both,
      on("terminal"),
      now({ thread: true }),
      ...waits(3, 2 * minute),
      now({ thread: false }),
      wait(2 * minute),
    ],
  },
  {
    name: "an idle thread that does not unload",
    ...two,
    steps: [
      ...both,
      on("resume"),
      on("terminal"),
      now({ hang: true }),
      wait(2 * minute),
      wait(10_000),
      now({ hang: false }),
      wait(2 * minute),
      on("resume"),
      on("start", [P1, T1], 2),
      on("terminal", [P1, T1], 2),
      wait(2 * minute),
    ],
  },
  {
    name: "a thread that moved to another native thread",
    stored: [...two.stored, providerThread("provider-thread:4", T1, S)],
    steps: [
      open(T1),
      open(T2),
      on("start", second),
      on("resume"),
      on("start"),
      on("terminal"),
      wait(minute),
      on("resume", ["provider-thread:4", T1]),
      on("start", ["provider-thread:4", T1], 2),
      wait(minute),
      on("terminal", ["provider-thread:4", T1], 2),
      wait(2 * minute),
    ],
  },
  {
    name: "an idle thread and its subagent",
    stored: [...two.stored, ...child],
    steps: [...both, on("resume"), on("terminal"), wait(2 * minute)],
  },
  {
    name: "an idle thread and its subagent that works",
    stored: [...two.stored, ...child],
    // The timer looks at the thread first, so only the detach asks the subagent.
    steps: [...both, on("terminal"), wait(minute), now({ thread: true }), wait(minute), detach(T1)],
  },
  {
    name: "a finished task whose parent waits",
    ...family(task2("pending")),
    steps: [
      open(T1),
      open(T2),
      on("start"),
      on("resume", second),
      on("start", second),
      on("terminal", second),
      ...waits(2, 2 * minute),
      store(task2("claimed")),
      wait(2 * minute),
      store(task2("delivered")),
      wait(2 * minute),
    ],
  },
  ...["acknowledged", "disposed", undefined].map((delivery) => ({
    name: `a finished task, ${delivery}`,
    ...family(task2(delivery)),
    steps: taskEnds,
  })),
  {
    name: "a failed task",
    ...family(task2("delivered", { status: "failed" })),
    steps: taskEnds,
  },
  {
    name: "a task of the agent's own",
    ...family(task2("delivered", { origin: "provider_native" })),
    steps: taskEnds,
  },
  {
    name: "a later task of the thread",
    ...family(
      task2("delivered"),
      task2("pending", { id: "node:later" }),
      run("run:first", T2, P2, { status: "completed", completedAt: at }),
      run("run:later", T2, P2, {
        ordinal: 2,
        status: "completed",
        completedAt: at,
        delegatedTaskId: "node:later",
      }),
    ),
    steps: [...taskEnds, store(task2("disposed", { id: "node:later" })), wait(2 * minute)],
  },
  {
    name: "a finished task that is not archived",
    ...family(task2("delivered")),
    steps: [
      ...both,
      on("resume", second),
      now({ archive: false }),
      on("terminal", second),
      wait(2 * minute),
    ],
  },
  {
    name: "an idle process whose task was not delivered",
    ...family(task2("pending")),
    steps: [
      open(T1),
      open(T2),
      on("resume", second),
      wait(minute),
      get,
      ...waits(2, 2 * minute),
      store(task2("delivered")),
      wait(2 * minute),
    ],
  },
  {
    name: "detach threads until none is left",
    ...two,
    steps: [
      open(T1),
      open(T2),
      on("resume"),
      on("resume", second),
      detach(T1),
      wait(minute),
      detach(T1),
      detach(T2),
      wait(minute),
      wait(minute),
    ],
  },
  {
    name: "detach an idle thread before its time",
    ...two,
    steps: [...both, on("terminal"), wait(minute), detach(T1), wait(minute), wait(minute)],
  },
  {
    name: "detach a thread with a subagent",
    stored: [...two.stored, ...child],
    steps: [open(T1), open(T2), detach(T1)],
  },
  {
    name: "detach a thread whose subagent has an open thread",
    stored: [...two.stored, ...child],
    steps: [open(T1), open("thread:child"), detach(T1), detach("thread:child")],
  },
  {
    name: "detach the parent of a finished task",
    ...family(
      task2("delivered"),
      node("node:task", T1, "subagent"),
      providerThread("provider-thread:task", T2, S, { ownerNodeId: "node:task" }),
    ),
    steps: [open(T1), detach(T1), open(T1), detach(T1), open(T2), detach(T2)],
  },
  ...[false, true].map((thread) => ({
    name: `move a thread, its subagent ${thread ? "works" : "rests"}`,
    stored: [...two.stored, ...child],
    steps: [open(T1), open(T2), now({ thread }), detach(T1, [P1, T1])],
  })),
  {
    name: "detach a thread while its subagent works",
    stored: [...two.stored, ...child],
    steps: [open(T1), open(T2), now({ thread: true }), detach(T1)],
  },
  {
    name: "a thread joins while the process idles",
    ...two,
    steps: [open(T1), wait(minute), open(T2), wait(minute), wait(minute)],
  },
  {
    name: "a thread is loaded into a process that idles",
    ...two,
    steps: [open(T1), wait(minute), on("resume", second), wait(minute), wait(minute)],
  },
  {
    name: "two native threads of one thread become idle",
    stored: [...two.stored, providerThread("provider-thread:4", T1, S)],
    steps: [
      ...both,
      on("start", ["provider-thread:4", T1], 2),
      on("terminal"),
      wait(minute),
      on("terminal", ["provider-thread:4", T1], 2),
      wait(minute),
      wait(minute),
    ],
  },
  {
    name: "a turn after everything was released",
    ...alone,
    steps: [open(), wait(2 * minute), on("start"), on("resume"), open(), on("start")],
  },
];

// A server of an agent that listens on a port keeps its process
// (`hasListeningAgentServerFor`): closing would kill it.
const serves = (...threads) => now({ servers: threads });
const agentServers = [
  {
    name: "idle, the agent's server listens",
    ...alone,
    canResume: false,
    steps: [open(), serves(T1), ...waits(10, 30 * minute), serves(), wait(30 * minute)],
  },
  { name: "idle, a server of another thread", ...alone, steps: [open(), serves(T2), wait(2 * minute)] },
  {
    name: "idle, the agent's server listens past the limit of silent work",
    ...alone,
    canResume: false,
    tasksEndWithProcess: false,
    steps: [open(), now({ process: true }), serves(T1), ...waits(10, 30 * minute), serves(), wait(30 * minute)],
  },
  {
    name: "idle, the agent's server stops and work goes on",
    ...alone,
    canResume: false,
    tasksEndWithProcess: false,
    steps: [open(), serves(T1), wait(30 * minute), serves(), now({ process: true }), ...waits(9, 30 * minute)],
  },
  {
    name: "idle, a server while work that ends with the process runs",
    ...alone,
    canResume: false,
    steps: [
      open(),
      now({ process: true }),
      serves(T1),
      wait(30 * minute),
      now({ process: false }),
      wait(30 * minute),
      serves(),
      wait(30 * minute),
    ],
  },
  {
    name: "an idle thread whose agent's server listens",
    ...two,
    steps: [...both, serves(T2), on("terminal", second), ...waits(3, 2 * minute), serves(), wait(2 * minute)],
  },
  {
    name: "the server of the last idle thread stops",
    ...one,
    steps: [open(), on("start"), serves(T1), on("terminal"), ...waits(3, 2 * minute), serves(), wait(2 * minute)],
  },
];

// The thread's conversation is another agent's: the instance id was given to another one. Made after
// the other cases, so that the ids of their events stay.
const otherDriver = () => {
  const of = (driver) => ({ ...open(), driver });
  return [
    { name: "the thread is another agent's", ...alone, steps: [of("claudeAgent")] },
    { name: "the thread is this agent's", ...alone, steps: [of("codex")] },
    { name: "another agent's thread meets a live session", ...alone, steps: [open(), of("claudeAgent")] },
  ];
};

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
  ...idle,
  ...agentServers,
  ...otherDriver(),
];
