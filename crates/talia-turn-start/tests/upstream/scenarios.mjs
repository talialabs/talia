// The threads and agents of the recorded scenarios, as upstream stores them
// (encoded). record.mjs runs each one.

import { forked } from "./forked.mjs";

const at = (second) => `2026-01-02T03:04:${String(second).padStart(2, "0")}.000Z`;
export const now = at(30);
const driver = "claudeAgent";
const instance = "claude-1";
const thread = "thread:1";
const session = "provider-session:claude-1";
const main = "provider-thread:main";
const model = { instanceId: instance, model: "claude-test" };
const ref = (nativeId) => ({ driver, nativeId, strength: "strong" });

export const runId = (ordinal) => `run:thread%3A1:${ordinal}`;
const attemptId = (ordinal, attempt = 1) => `run-attempt:${ordinal}:${attempt}`;
const nodeId = (ordinal) => `node:root:${ordinal}`;
const messageId = (ordinal) => `message:${ordinal}`;

const appThread = (patch = {}) => ({
  createdBy: "user",
  creationSource: "web",
  id: thread,
  projectId: "project:1",
  title: "A thread",
  providerInstanceId: instance,
  modelSelection: model,
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  activeProviderThreadId: main,
  lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: thread },
  forkedFrom: null,
  createdAt: at(0),
  updatedAt: at(0),
  archivedAt: null,
  settledOverride: null,
  settledAt: null,
  lastVisitedAt: null,
  deletedAt: null,
  ...patch,
});

/** A run with its attempt, node, message and scope. */
export const turn = (ordinal, { run = {}, attempt = {}, message = {}, node = {} } = {}) => {
  const starting = run.status === undefined;
  const over = starting ? null : at(ordinal);
  return {
    runs: [
      {
        id: runId(ordinal),
        threadId: thread,
        ordinal,
        providerInstanceId: instance,
        modelSelection: model,
        providerThreadId: main,
        userMessageId: messageId(ordinal),
        rootNodeId: nodeId(ordinal),
        activeAttemptId: attemptId(ordinal),
        status: "starting",
        requestedAt: at(ordinal),
        startedAt: over,
        completedAt: over,
        checkpointId: null,
        contextHandoffId: null,
        ...run,
      },
    ],
    attempts: [
      {
        id: attemptId(ordinal),
        runId: runId(ordinal),
        attemptOrdinal: 1,
        rootNodeId: nodeId(ordinal),
        providerInstanceId: instance,
        providerThreadId: main,
        providerTurnId: null,
        reason: "initial",
        status: starting ? "pending" : "completed",
        startedAt: over,
        completedAt: over,
        ...attempt,
      },
    ],
    nodes: [
      {
        id: nodeId(ordinal),
        threadId: thread,
        runId: runId(ordinal),
        parentNodeId: null,
        rootNodeId: nodeId(ordinal),
        kind: "root_turn",
        status: starting ? "pending" : "completed",
        countsForRun: true,
        providerThreadId: main,
        providerTurnId: null,
        nativeItemRef: null,
        runtimeRequestId: null,
        checkpointScopeId: `checkpoint-scope:${ordinal}`,
        startedAt: over,
        completedAt: over,
        ...node,
      },
    ],
    messages: [
      {
        createdBy: "user",
        creationSource: "web",
        id: messageId(ordinal),
        threadId: thread,
        runId: runId(ordinal),
        nodeId: nodeId(ordinal),
        role: "user",
        text: `Request ${ordinal}`,
        attachments: [],
        streaming: false,
        createdAt: at(ordinal),
        updatedAt: at(ordinal),
        ...message,
      },
    ],
    checkpointScopes: [
      {
        id: `checkpoint-scope:${ordinal}`,
        threadId: thread,
        runId: runId(ordinal),
        nodeId: nodeId(ordinal),
        parentScopeId: null,
        providerThreadId: main,
        kind: "root_run",
        ordinalWithinParent: 0,
        advancesAppRunCount: true,
        cwd: "/work/project",
        createdAt: at(ordinal),
      },
    ],
  };
};

const userItem = (ordinal, patch = {}) => ({
  id: `turn-item:user:${ordinal}`,
  threadId: thread,
  runId: runId(ordinal),
  nodeId: nodeId(ordinal),
  providerThreadId: main,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal: ordinal * 10,
  status: "completed",
  title: null,
  startedAt: at(ordinal),
  completedAt: at(ordinal),
  updatedAt: at(ordinal),
  type: "user_message",
  createdBy: "user",
  creationSource: "web",
  messageId: messageId(ordinal),
  inputIntent: "turn_start",
  text: `Request ${ordinal}`,
  attachments: [],
  ...patch,
});

const providerThread = (patch = {}) => ({
  id: main,
  driver,
  providerInstanceId: instance,
  providerSessionId: session,
  appThreadId: thread,
  ownerNodeId: null,
  nativeThreadRef: null,
  nativeConversationHeadRef: null,
  status: "not_loaded",
  firstRunOrdinal: null,
  lastRunOrdinal: null,
  handoffIds: [],
  forkedFrom: null,
  createdAt: at(0),
  updatedAt: at(0),
  ...patch,
});

/** A provider thread that the agent has: it answered in native session native-1. */
const loaded = (patch = {}) =>
  providerThread({
    nativeThreadRef: ref("native-1"),
    status: "idle",
    firstRunOrdinal: 1,
    lastRunOrdinal: 1,
    ...patch,
  });

const providerTurn = (ordinal, patch = {}) => ({
  id: `provider-turn:claudeAgent:native-turn-${ordinal}`,
  providerThreadId: main,
  nodeId: nodeId(ordinal),
  runAttemptId: attemptId(ordinal),
  nativeTurnRef: ref(`native-turn-${ordinal}`),
  nativeThreadRef: ref("native-1"),
  ordinal,
  status: "completed",
  startedAt: at(ordinal),
  completedAt: at(ordinal),
  ...patch,
});

/** An earlier run that the agent answered in native session native-1. */
const answered = (ordinal, patch = {}) => ({
  ...turn(ordinal, { run: { status: "completed" }, attempt: { nativeThreadId: "native-1" }, ...patch }),
  providerTurns: [providerTurn(ordinal)],
  turnItems: [userItem(ordinal)],
});

// A message with chips, as the web app stores one, and a quoted answer.
const record = (kind, contextId, label, fields) => ({
  version: 1,
  contextId,
  label,
  kind,
  ...fields,
});
const chips = {
  text: [
    "Look at ![shot.png](t3-context://v1/image/img_1), then fix",
    "[queue.rs](t3-context://v1/mention/mention_1) and [design/](t3-context://v1/mention/mention_2).",
    "[Terminal 1 lines 4-5](t3-context://v1/terminal/term_1)",
    "[gone](t3-context://v1/skill/skill_gone)",
  ].join("\n"),
  attachments: [
    { type: "image", id: "thread-1-img-1", name: "shot.png", mimeType: "image/png", sizeBytes: 68 },
  ],
  context: {
    version: 1,
    records: [
      record("image", "img_1", "shot.png", {
        attachmentId: "thread-1-img-1",
        name: "shot.png",
        mimeType: "image/png",
        sizeBytes: 68,
      }),
      record("mention", "mention_1", "queue.rs", { path: "src/queue.rs" }),
      record("mention", "mention_2", "design/", { path: "docs/design/" }),
      record("terminal", "term_1", "Terminal 1 lines 4-5", {
        terminalId: "t1",
        terminalLabel: "Terminal 1",
        lineStart: 4,
        lineEnd: 5,
        text: "$ cargo test\nfailed",
      }),
    ],
  },
};
const quote =
  "[Assistant quote](t3-citation://v1/env-1/thread%3A1/message%3Aanswer?text=Use+the+%3Cqueue%3E.&start=0&end=15&prefix=&suffix=+Then&comment=Why%3F)";

// A message that quotes an answer and names threads: history tells the agent
// how to read them.
const citation = (threadId) => ({
  version: 1,
  environmentId: "env-1",
  threadId,
  messageId: "message:answer",
  text: "Use the queue.",
  start: 0,
  end: 14,
  prefix: "",
  suffix: "",
});
const response = (contextId, threadId) =>
  record("response", contextId, "Answer", {
    citation: citation(threadId),
    itemId: "turn-item:answer:1",
  });
const otherThread = (contextId, threadId) =>
  record("thread", contextId, "Queue work", {
    environmentId: "env-1",
    threadId,
    title: "Queue work",
  });
const sources = {
  text: [
    "See [the thread](t3-context://v1/thread/thread_1) and [this](t3-context://v1/response/reply_1),",
    "again [the thread](t3-context://v1/thread/thread_1), [odd](t3-context://v1/thread/thread_odd),",
    "[not a thread](t3-context://v1/thread/reply_2), [gone](t3-context://v1/response/reply_gone)",
    "and [queue.rs](t3-context://v1/mention/mention_1).",
  ].join("\n"),
  context: {
    version: 1,
    records: [
      response("reply_1", "thread:2"),
      otherThread("thread_1", "thread:3"),
      otherThread("thread_odd", "thread:<a&b>"),
      response("reply_2", "thread:4"),
      otherThread("thread_unused", "thread:5"),
      record("mention", "mention_1", "queue.rs", { path: "src/queue.rs" }),
    ],
  },
};
/** An item of a run other than its message. */
const itemOf = (ordinal, name, place, patch) => {
  const { createdBy, creationSource, messageId: _, inputIntent, text, attachments, ...item } =
    userItem(ordinal);
  return { ...item, id: `turn-item:${name}:${ordinal}`, ordinal: ordinal * 10 + place, ...patch };
};
const said = (ordinal, place, text, name = "answer") =>
  itemOf(ordinal, name, place, {
    type: "assistant_message",
    messageId: `message:${name}:${ordinal}`,
    text,
    streaming: false,
  });
const image = (id) => ({
  type: "image",
  id,
  name: `${id}.png`,
  mimeType: "image/png",
  sizeBytes: 10,
});

/** One item of every kind that history knows, and some that it leaves out. */
const work = (ordinal) => [
  itemOf(ordinal, "thought", 1, { type: "reasoning", text: "Hm", streaming: false }),
  itemOf(ordinal, "command", 2, {
    type: "command_execution",
    input: "pnpm test",
    output: `${"start ".repeat(100)}${"é🙂".repeat(600)} end`,
    exitCode: 1,
  }),
  itemOf(ordinal, "quiet", 3, { type: "command_execution", input: "true" }),
  itemOf(ordinal, "tool", 4, { type: "dynamic_tool", toolName: "look", input: { a: 1 } }),
  itemOf(ordinal, "search", 5, {
    type: "web_search",
    title: "A search",
    patterns: ["one", "two", "one"],
    results: [{ url: "https://example.com/a" }, { title: "none" }, { url: "https://example.com/b" }],
  }),
  itemOf(ordinal, "search-title", 6, { type: "web_search", title: "Only a title" }),
  itemOf(ordinal, "file", 7, { type: "file_change", fileName: "a.txt" }),
  itemOf(ordinal, "files", 8, {
    type: "file_change",
    fileName: "a.txt",
    changes: [
      { operation: "edit", path: "b.txt" },
      { operation: "add", path: "c.txt" },
    ],
  }),
  itemOf(ordinal, "plan", 9, {
    type: "proposed_plan",
    planId: "plan:1",
    markdown: "# Plan\n\n\"quoted\" /deploy now",
    streaming: false,
  }),
];

export function scenarios(capabilities) {
  const providerSession = {
    id: session,
    driver,
    providerInstanceId: instance,
    status: "ready",
    cwd: "/work/project",
    model: "claude-test",
    capabilities,
    createdAt: at(0),
    updatedAt: at(0),
    lastError: null,
  };
  const scenario = (name, ordinal, parts, options = {}) => {
    const { appThread: threadPatch, ...rest } = options;
    const records = { thread: appThread(threadPatch), providerSessions: [providerSession] };
    for (const part of parts)
      for (const [list, rows] of Object.entries(part))
        records[list] = [...(records[list] ?? []), ...rows];
    return { name, now, runId: runId(ordinal), records, ...rest };
  };
  const threads = (...rows) => ({ providerThreads: rows });
  const items = (...rows) => ({ turnItems: rows });
  const first = (patch) => [threads(providerThread()), turn(1, patch), items(userItem(1))];

  const second = (patch, threadPatch, turns = [providerTurn(1)]) => [
    threads(loaded(threadPatch)),
    { ...answered(1), providerTurns: turns },
    turn(2, patch),
    items(userItem(2)),
  ];
  // The first run is over, but its turn never ended.
  const abandoned = () => [
    threads(loaded()),
    turn(1, { run: { status: "interrupted" }, attempt: { nativeThreadId: "native-1" } }),
    { providerTurns: [providerTurn(1, { status: "running", completedAt: null })] },
    turn(2),
    items(userItem(1), userItem(2)),
  ];
  // The first turn was cut off.
  const cut = (patch, run = {}) => [
    threads(loaded()),
    turn(1, { run: { status: "interrupted", ...run }, attempt: { nativeThreadId: "native-1" } }),
    { providerTurns: [providerTurn(1, { status: "interrupted" })] },
    turn(2, patch),
    items(userItem(1), userItem(2)),
  ];
  const fromThread = {
    createdBy: "agent",
    creationSource: "mcp",
    senderThreadId: "thread:2",
    text: "What I found out. ".repeat(40),
  };
  const steer = (name, patch) => ({
    ...userItem(1),
    id: `turn-item:user:${name}`,
    messageId: `message:${name}`,
    status: "pending",
    inputIntent: "steer",
    text: `Steer ${name}`,
    ...patch,
  });
  const steered = (message = {}, attempt = {}) => [
    threads(loaded()),
    {
      attempts: turn(1, {
        attempt: { status: "interrupted", nativeThreadId: "native-1", completedAt: at(1) },
      }).attempts,
      providerTurns: [providerTurn(1, { status: "interrupted" })],
    },
    turn(1, {
      run: { startedAt: at(1), activeAttemptId: "run-attempt:1:2" },
      attempt: { id: "run-attempt:1:2", attemptOrdinal: 2, reason: "steering_restart", ...attempt },
      message: { text: "Use pnpm.", ...message },
    }),
    items(
      userItem(1, { status: "pending", inputIntent: "steer" }),
      steer("last", {
        ordinal: 15,
        inputIntent: "promoted_queued_to_steer",
        attachments: [image("last")],
      }),
      steer("agent", { ...fromThread, ordinal: 12 }),
      steer("after-agent", { ordinal: 13 }),
      steer("read", { ordinal: 11, status: "completed" }),
      steer("start", { ordinal: 11, inputIntent: "turn_start" }),
      steer("command", { ordinal: 14, text: "/compact" }),
      steer("elsewhere", { ordinal: 14, providerThreadId: "provider-thread:other" }),
    ),
  ];
  const cancelled = [
    { kind: "shell", id: "work-1", label: "pnpm test" },
    { kind: "subagent", label: "Look for the bug" },
  ];
  const stoppedTask = {
    id: "node:task:1",
    threadId: thread,
    runId: runId(1),
    parentNodeId: nodeId(1),
    origin: "app_owned",
    createdBy: "agent",
    driver,
    providerInstanceId: instance,
    providerThreadId: null,
    childThreadId: "thread:task",
    nativeTaskRef: null,
    prompt: "Find\n the   bug",
    title: null,
    model: null,
    status: "interrupted",
    result: null,
    startedAt: at(1),
    completedAt: at(3),
    updatedAt: at(3),
    completionDelivery: { state: "disposed", observedByRunId: null },
  };
  // The only earlier run was taken back.
  const rewound = (threadPatch) => [
    threads(loaded(threadPatch)),
    answered(1, { run: { status: "rolled_back" }, attempt: { nativeThreadId: "native-1" } }),
    turn(2),
    items(userItem(2)),
  ];
  // A run that ended before the agent got its message.
  const missed = (ordinal, { status = "failed", item = {}, message = {}, error = true } = {}) => ({
    ...turn(ordinal, { run: { status, startedAt: null }, attempt: { startedAt: null, status }, message }),
    turnItems: [
      userItem(ordinal, { ...("text" in message ? { text: message.text } : {}), ...item }),
      ...(error
        ? [
            itemOf(ordinal, "error", 1, {
              type: "error",
              status: "failed",
              title: "Provider session failed to open",
              failure: { class: "unknown", message: "Please sign in.", code: null, retryable: null },
            }),
          ]
        : []),
    ],
  });
  const codexRef = (nativeId) => ({ ...ref(nativeId), driver: "codex" });
  const codex = (patch = {}) =>
    loaded({ driver: "codex", nativeThreadRef: codexRef("native-1"), ...patch });
  // A turn that the agent took and that failed.
  const rejected = (ordinal, code = "invalid_encrypted_content", message = "Not verified.") => ({
    ...turn(ordinal, {
      run: { status: "failed" },
      attempt: { nativeThreadId: "native-1", status: "failed" },
    }),
    providerTurns: [providerTurn(ordinal, { status: "failed" })],
    turnItems: [
      userItem(ordinal),
      itemOf(ordinal, "error", 1, {
        type: "error",
        status: "failed",
        title: "Provider turn failed",
        failure: { class: "provider_error", message, code, retryable: null },
      }),
    ],
  });
  const last = (ordinal, patch) => [turn(ordinal, patch), items(userItem(ordinal))];
  const handoff = (ordinal, patch = {}) => ({
    contextHandoffs: [
      {
        id: `context-handoff:${ordinal}`,
        transferId: null,
        threadId: thread,
        targetRunId: runId(ordinal),
        fromProviderThreadIds: [main],
        toProviderThreadId: main,
        coveredRunOrdinals: { from: 1, to: 1 },
        strategy: "delta_since_target_last_seen",
        status: "ready",
        summaryMessageId: null,
        summaryText: "Earlier: /deploy it.",
        createdByProviderInstanceId: null,
        createdAt: at(ordinal),
        updatedAt: at(ordinal),
        ...patch,
      },
    ],
  });
  const told = (nativeThreadId, status, itemIds, omittedItemIds) => ({
    delivery: { nativeThreadId, status, runId: runId(2), itemIds, omittedItemIds },
  });
  const talk = (count, words = 200) =>
    Array.from({ length: count }, (_, index) => ({
      ...answered(index + 1),
      turnItems: [
        userItem(index + 1, { text: `Request ${index + 1} ${"please ".repeat(words)}` }),
        ...work(index + 1),
        said(index + 1, 10, `Answer ${index + 1} ${"fine \"ok\"\n".repeat(words)}`),
      ],
    }));
  // An answered turn with pictures.
  const seen = (count) => [
    {
      ...answered(1),
      turnItems: [
        userItem(1, { attachments: Array.from({ length: count }, (_, index) => image(`seen-${index}`)) }),
        ...work(1),
      ],
    },
  ];
  const usage = (usedTokens, maxTokens) => ({ contextUsage: { usedTokens, maxTokens } });
  // Two answered runs and a third one that finds a copy compacted beside them.
  const spent = (ordinal, usedTokens) => ({
    ...answered(ordinal),
    providerTurns: [
      providerTurn(ordinal, {
        tokenUsage: {
          usedTokens,
          maxTokens: 200_000,
          autoCompactThreshold: 170_000,
          updatedAt: at(ordinal),
        },
      }),
    ],
  });
  const copyRecords = (patch, { used = [120_000, 150_000], more = [] } = {}) => [
    threads(loaded({ lastRunOrdinal: 2 })),
    spent(1, used[0]),
    spent(2, used[1]),
    ...last(3, patch),
    ...more,
  ];
  const copy = { usedTokensAtCut: 145_000, tokensAtCut: 140_000, afterTokenCount: 8_000 };
  const compaction = (patch = {}) =>
    items(
      itemOf(2, "compaction", 1, {
        type: "compaction",
        driver,
        title: "Context compacted",
        ...patch,
      }),
    );
  const carried = (status) =>
    handoff(2, told("native-1", status, ["turn-item:user:1"], []));
  const copied = (name, records, options = {}) =>
    scenario(name, 3, records, { live: true, hasConversation: true, copy, ...options });
  const copies = () => [
    copied("copy-due", copyRecords()),
    copied("copy-command", copyRecords({ message: { text: " /Compact " } }), {
      agent: { compacts: true },
    }),
    copied("copy-kept", copyRecords({}, { used: [40_000, 50_000] })),
    copied("copy-kept-for-a-command", copyRecords({ message: { text: "/review it" } })),
    copied("copy-does-not-fit", copyRecords(), { copy: { ...copy, afterTokenCount: 190_000 } }),
    copied("copy-refused", copyRecords(), { agent: { apply: "none" } }),
    copied("copy-failed", copyRecords(), { agent: { apply: "fail" } }),
    copied("copy-dropped-meanwhile", copyRecords(), { agent: { droppedMeanwhile: true } }),
    copied("copy-of-another-model", copyRecords(), { copy: { ...copy, model: "claude-other" } }),
    copied("copy-turned-off", copyRecords(), { backgroundCompaction: false }),
    copied("copy-with-history", copyRecords({}, { more: [carried("inline")] })),
    copied("copy-with-history-under-way", copyRecords({}, { more: [carried("pending")] })),
    copied("copy-after-a-compaction", copyRecords({}, { more: [compaction()] })),
    copied("copy-for-a-fresh-run", copyRecords({ run: { freshContext: true } })),
    copied("copy-after-a-steer", copyRecords({ attempt: { reason: "steering_restart" } })),
  ];
  const gaveUp = { attemptId: attemptId(1), rootNodeId: nodeId(1) };

  // A turn that was cut off, and may have taken its message with it.
  const stopped = (ordinal, status = "interrupted", patch = {}) => ({
    ...turn(ordinal, { run: { status }, attempt: { nativeThreadId: "native-1" } }),
    providerTurns: [providerTurn(ordinal, { status, ...patch })],
    turnItems: [userItem(ordinal)],
  });
  const says = (answers) => ({
    hasConversation: true,
    agent: {
      turns: Object.fromEntries(
        Object.entries(answers).map(([ordinal, said]) => [`native-turn-${ordinal}`, said]),
      ),
    },
  });
  // History that went along with a turn, at the time of `at(second)`.
  const along = (name, target, second, patch = {}) =>
    handoff(2, {
      id: `context-handoff:${name}`,
      targetRunId: runId(target),
      updatedAt: at(second),
      delivery: {
        nativeThreadId: "native-1",
        status: "inline",
        runId: runId(target),
        itemIds: [`turn-item:user:${name}`],
        omittedItemIds: [],
        ...patch,
      },
    });

  // The thread ran on another provider instance before.
  const other = "claude-0";
  const before = "provider-thread:before";
  const beforeThread = (patch) =>
    providerThread({
      id: before,
      providerInstanceId: other,
      providerSessionId: "provider-session:claude-0",
      nativeThreadRef: ref("native-0"),
      status: "idle",
      firstRunOrdinal: 1,
      lastRunOrdinal: 1,
      ...patch,
    });
  const elsewhere = (ordinal, status = "completed", item = {}, message = {}) => {
    const at = { providerInstanceId: other, providerThreadId: before };
    return {
      ...turn(ordinal, {
        run: { status, ...at, modelSelection: { ...model, instanceId: other } },
        attempt: { ...at, nativeThreadId: "native-0", ...(status === "completed" ? {} : { status }) },
        node: { providerThreadId: before },
        message,
      }),
      turnItems: [userItem(ordinal, { providerThreadId: before, ...item })],
    };
  };
  const messageOf = (ordinal, text = `Request ${ordinal}`) => ({
    role: "user",
    text,
    threadId: thread,
    runId: runId(ordinal),
    itemId: `turn-item:user:${ordinal}`,
    providerThreadId: before,
    status: "completed",
    kind: "user_message",
    runStatus: "completed",
  });
  /** What a switch prepared for run `target`. */
  const switched = (target, from, to, patch = {}) =>
    handoff(target, {
      fromProviderThreadIds: [before],
      coveredRunOrdinals: { from, to },
      strategy: "full_thread_summary",
      history: {
        messages: Array.from({ length: to - from + 1 }, (_, index) => messageOf(from + index)),
        coverage: "Provider context handoff.",
        omittedItems: 0,
        omittedItemIds: [],
      },
      ...patch,
    });
  const switchItem = (target) =>
    itemOf(target, "handoff", 0, {
      id: `turn-item:run:${encodeURIComponent(runId(target))}:signal:${encodeURIComponent(`context-handoff:context-handoff:${target}`)}`,
      ordinal: target * 10 - 1,
      type: "handoff",
      title: "Provider handoff",
      contextHandoffId: `context-handoff:${target}`,
      fromProviderThreadIds: [before],
      toProviderThreadId: main,
      fromProviderInstanceIds: [other],
      toProviderInstanceId: instance,
      fromModelSelections: [{ ...model, instanceId: other }],
      toModel: "claude-older",
      strategy: "full_thread_summary",
      summary: "Earlier: /deploy it.",
    });
  const picture = (id) => ({ attachments: [image(id)] });
  // The first run here was taken back; the last one before it failed elsewhere.
  const takenBack = (patch = {}) => [
    threads(beforeThread({ lastRunOrdinal: 2 }), providerThread({ firstRunOrdinal: 3 })),
    elsewhere(1),
    elsewhere(2, "failed", picture("asked")),
    { ...answered(3, { run: { status: "rolled_back" } }), turnItems: [switchItem(3)] },
    switched(3, 1, 2, patch),
  ];

  return [
    scenario("new-thread", 1, first()),
    scenario("new-thread-agent-message", 1, [
      threads(providerThread()),
      turn(1, {
        message: { createdBy: "agent", creationSource: "mcp", senderThreadId: "thread:\"2\"" },
      }),
      items(userItem(1)),
    ]),
    scenario("new-thread-scheduled", 1, first({
      message: { creationSource: "server", scheduledTaskId: "scheduled-task:1" },
    })),
    scenario("new-thread-output-schema", 1, first({
      run: { outputSchema: { type: "object", properties: { b: { type: "number" }, a: {} } } },
    })),
    scenario("new-thread-routable-subagents", 1, first(), {
      routableSubagents: [
        { childThreadId: "thread:child", providerThreadId: null },
        { childThreadId: null, providerThreadId: "provider-thread:child" },
      ],
    }),
    scenario("stopped-while-opening", 1, first(), { stoppedWhileOpening: true }),
    scenario("not-starting", 1, first({ run: { status: "cancelled", startedAt: null } })),
    scenario("deleted-thread", 1, first(), { appThread: { deletedAt: at(9) } }),
    scenario("too-long", 1, first({ message: { text: "x".repeat(120_001) } })),
    scenario("empty-compact", 1, first({ message: { text: " /Compact " } })),

    // A thread that the agent has answered in before.
    scenario("second-turn", 2, second(), { live: true, hasConversation: true }),
    scenario(
      "second-turn-usage",
      2,
      second({}, { contextUsage: { usedTokens: 10, maxTokens: 1000, toolUses: 2 } }, [
        { ...providerTurn(1), tokenUsage: { usedTokens: 500, maxTokens: 2000, updatedAt: at(2) } },
      ]),
      { live: true },
    ),
    scenario(
      "second-turn-other-model",
      2,
      second(
        { run: { modelSelection: { ...model, model: "claude-other" } } },
        { contextUsage: { usedTokens: 10, maxTokens: 1000, compactsAutomatically: true } },
      ),
      { live: true },
    ),
    // The window of the newly chosen model is known to the adapter.
    ...[
      ["second-turn-other-model-window", { window: 500_000 }],
      ["second-turn-other-model-reused", { window: 500_000, reuses: true }],
    ].map(([name, agent]) =>
      scenario(
        name,
        2,
        second(
          { run: { modelSelection: { ...model, model: "claude-other" } } },
          { contextUsage: { usedTokens: 10, maxTokens: 1000, compactsAutomatically: true } },
        ),
        { live: true, agent },
      ),
    ),
    scenario("sign-out", 2, second({ message: { text: " /logout " } }), { live: true, signOut: true }),
    scenario("sign-out-first", 1, first({ message: { text: "/logout" } }), { signOut: true }),
    scenario("sign-out-elsewhere", 2, [
      threads(beforeThread(), providerThread({ firstRunOrdinal: 2 })),
      elsewhere(1),
      ...last(2, { message: { text: "/logout" } }),
    ], { signOut: true }),
    scenario("sign-out-fails", 2, second({ message: { text: "/logout" } }), {
      live: true,
      signOut: "Another provider instance is changing this shared sign-in. Finish or cancel it first.",
    }),
    scenario("sign-out-by-agent", 2, second({
      message: { text: "/logout", createdBy: "agent", creationSource: "mcp" },
    }), { live: true, signOut: "Only a person can sign out." }),
    scenario("sign-out-scheduled", 2, second({
      message: { text: "/logout", creationSource: "server", scheduledTaskId: "scheduled-task:1" },
    }), { live: true, signOut: "Only a person can sign out." }),
    scenario("sign-out-of-another-agent", 2, second({ message: { text: "/logout" } }), { live: true, signOut: false }),
    scenario("sign-out-with-picture", 2, second({
      message: { text: "/logout", attachments: [image("one")] },
    }), { live: true, signOut: true }),
    scenario("compact", 2, second({ message: { text: "/compact" } }), {
      hasConversation: true,
      agent: { compacts: true },
    }),
    ...copies(),
    scenario("steered-baseline", 3, [
      threads(loaded()),
      turn(1, { run: { status: "completed", checkpointId: "checkpoint:1" }, attempt: { nativeThreadId: "native-1" } }),
      { providerTurns: [providerTurn(1)] },
      turn(2, { run: { status: "cancelled", startedAt: null }, attempt: { startedAt: null } }),
      turn(3),
      items(
        userItem(1),
        userItem(2, {
          id: "turn-item:message:message%3A2",
          runId: runId(1),
          inputIntent: "promoted_queued_to_steer",
        }),
        userItem(3),
      ),
      {
        checkpoints: [
          {
            id: "checkpoint:1",
            threadId: thread,
            scopeId: "checkpoint-scope:1",
            runId: runId(1),
            nodeId: nodeId(1),
            parentCheckpointId: null,
            ordinalWithinScope: 1,
            appRunOrdinal: 1,
            ref: "refs/checkpoints/1",
            status: "ready",
            files: [],
            capturedAt: at(1),
          },
        ],
      },
    ]),
    // A steer cut the turn off, and the turn left other steers unread.
    ...[
      ["restart-steers", { receipts: true }],
      ["restart-steers-referenced", { receipts: true, reads: true }],
      ["restart-steers-unsupported", {}],
    ].map(([name, agent]) => scenario(name, 1, steered(), { live: true, agent })),
    scenario("restart-steers-command", 1, steered({ text: "/review it" }), {
      live: true,
      agent: { receipts: true },
    }),
    scenario("restart-steers-other-attempt", 1, steered({}, { attemptOrdinal: 3 }), {
      live: true,
      agent: { receipts: true },
    }),
    // Codex reads a long message of another thread itself.
    scenario("message-reference", 2, second({ message: fromThread }), { live: true, agent: { reads: true } }),
    scenario("message-reference-short", 2, second({ message: { ...fromThread, text: "Done." } }), {
      live: true,
      agent: { reads: true },
    }),
    scenario("message-reference-opens-thread", 1, first({ message: fromThread }), {
      agent: { reads: true },
    }),
    scenario("message-reference-opened-before", 1, steered(fromThread), {
      live: true,
      agent: { reads: true },
    }),
    scenario("abandoned-turn", 2, abandoned(), { live: true }),
    scenario("abandoned-turn-not-live", 2, abandoned()),
    scenario("abandoned-turn-stuck", 2, abandoned(), {
      live: true,
      agent: { interrupt: "interrupt" },
    }),
    scenario("abandoned-turn-stuck-retry", 2, abandoned(), {
      live: true,
      agent: { interrupt: "interrupt" },
      willRetry: true,
      fails: true,
    }),

    // After a restart of the server.
    scenario("resume", 2, second()),
    scenario("resume-identity-v2", 2, second({}, { nativeMetadata: { itemIdentityVersion: 2 } })),
    scenario("resume-import", 1, [threads(loaded()), turn(1), items(userItem(1))], {
      appThread: { historyOrigin: "v1_import" },
    }),
    scenario("cut-by-server", 2, cut({}, { status: "failed" })),
    scenario("cut-by-server-command", 2, cut({ message: { text: "/review it" } }, { status: "failed" })),
    scenario("restart-continuation", 2, cut({ run: { restartContinuationOfRunId: runId(1) } })),
    scenario(
      "restart-continuation-note",
      2,
      cut(
        { run: { restartContinuationOfRunId: runId(1) }, message: { text: "Go on." } },
        { restartCancelledBackgroundWork: cancelled },
      ),
    ),
    scenario("cancelled-work", 2, cut({}, { restartCancelledBackgroundWork: cancelled })),
    scenario("stopped-tasks", 2, [
      ...cut({}, {
        delegatedCompletion: { disposition: "stopped", nextGeneration: 2, delivery: null },
      }),
      { subagents: [stoppedTask] },
    ]),
    scenario("manual-resume", 2, cut({ run: { manualContinuationOfRunId: runId(1) }, message: { text: "" } }), {
      agent: { resumesTurns: true },
    }),
    scenario("manual-resume-unsupported", 2, cut({
      run: { manualContinuationOfRunId: runId(1) },
      message: { text: "" },
    })),
    scenario("manual-resume-with-context", 2, cut(
      { run: { manualContinuationOfRunId: runId(1) }, message: { text: "" } },
      { restartCancelledBackgroundWork: cancelled },
    )),
    scenario("scheduled-answer", 3, [
      threads(loaded(), { ...loaded(), id: "provider-thread:side" }),
      answered(1),
      turn(2, {
        run: { status: "completed", freshContext: true, providerThreadId: "provider-thread:side" },
        attempt: { providerThreadId: "provider-thread:side" },
        message: { scheduledTaskId: "scheduled-task:1" },
      }),
      turn(3),
      items(
        userItem(2, { scheduledTaskId: "scheduled-task:1", providerThreadId: "provider-thread:side" }),
        {
          ...userItem(2),
          id: "turn-item:answer:2",
          ordinal: 21,
          providerThreadId: "provider-thread:side",
          type: "assistant_message",
          messageId: "message:answer:2",
          text: "Shall I run /deploy now?",
          streaming: false,
        },
        userItem(3),
      ),
    ]),

    // Starts that fail.
    scenario("open-fails", 1, first(), { agent: { open: "open" } }),
    scenario("open-fails-retry", 1, first(), {
      agent: { open: "open" },
      willRetry: true,
      fails: true,
    }),
    scenario("open-needs-sign-in", 1, first(), { agent: { open: "sign-in" }, willRetry: true }),
    scenario("workspace-missing", 1, first(), {
      agent: { open: "workspace-missing" },
      willRetry: true,
    }),
    scenario("above-ceiling", 1, first(), { aboveCeiling: true, willRetry: true }),
    scenario("ensure-fails", 1, first(), { agent: { ensure: "ensure" } }),
    scenario("ensure-fails-retry", 1, first(), {
      agent: { ensure: "ensure" },
      willRetry: true,
      fails: true,
    }),
    scenario("in-use", 2, second(), { agent: { resume: "in-use" } }),
    scenario("in-use-retry", 2, second(), {
      agent: { resume: "in-use" },
      willRetry: true,
      fails: true,
    }),

    // The agent lost its session, and nothing of the conversation is kept.
    scenario("resume-fails", 2, rewound(), { agent: { resume: "resume" }, willRetry: true }),
    scenario("resume-fails-live", 2, rewound({ status: "error" }), {
      agent: { resume: "resume" },
      live: true,
    }),
    scenario("resume-fails-broken", 2, rewound({ status: "error" }), { agent: { resume: "resume" } }),
    scenario("resume-fails-then-ensure", 2, rewound(), {
      agent: { resume: "resume", ensure: "ensure" },
    }),
    scenario("resume-fails-same-session", 2, rewound(), {
      agent: { resume: "resume", sameNativeId: "native-1" },
      willRetry: true,
    }),
    scenario("lost-on-start", 1, first(), { agent: { start: ["session-lost"] } }),
    scenario("lost-on-start-twice", 1, first(), {
      agent: { start: ["session-lost", "session-lost"] },
    }),
    scenario("start-refused", 1, first(), { agent: { start: ["turn-start"] } }),
    scenario("moved-then-lost", 2, rewound(), {
      agent: { resume: "resume", start: ["session-lost"] },
    }),

    // Context chips and quoted answers become text for the agent.
    scenario("context-new-thread", 1, first({ message: chips })),
    scenario("context-second-turn", 2, second({ message: chips }), { live: true }),
    scenario("context-agent-message", 1, first({
      message: { ...chips, createdBy: "agent", creationSource: "mcp", senderThreadId: "thread:2" },
    })),
    scenario("context-output-schema", 1, first({
      run: { outputSchema: { type: "object" } },
      message: chips,
    })),
    scenario("context-slash-command", 2, second({
      message: {
        text: "/review [queue.rs](t3-context://v1/mention/mention_1)",
        context: chips.context,
      },
    })),
    scenario("context-with-notes", 2, cut({ message: chips }, { restartCancelledBackgroundWork: cancelled })),
    scenario("context-lost-on-start", 1, first({ message: chips }), {
      agent: { start: ["session-lost"] },
    }),
    scenario("context-carried-from-failed-start", 2, [
      threads(loaded()),
      turn(1, { run: { status: "failed" }, message: chips }),
      turn(2, { run: { manualContinuationOfRunId: runId(1) }, message: { text: "" } }),
      items(userItem(2)),
    ]),
    scenario("quoted-answer", 1, first({ message: { text: `About ${quote} and ${quote}: why?` } })),
    scenario("quoted-answer-with-chips", 2, second({
      message: { ...chips, text: `${quote}\n${chips.text}` },
    })),
    scenario("quoted-too-long", 1, first({ message: { text: "x".repeat(119_700) + quote } })),

    // Messages the agent never got go along with the next one.
    scenario("missed", 2, [threads(providerThread()), missed(1), ...last(2)], {
      hasConversation: true,
    }),
    scenario("missed-dropped-again", 2, [threads(providerThread()), missed(1), ...last(2)], {
      dropsPrompt: true,
    }),
    scenario("missed-live", 3, [threads(loaded()), answered(1), missed(2), ...last(3)], { live: true }),
    scenario("missed-several", 4, [
      threads(loaded()),
      answered(1),
      missed(2, { message: { text: "/review it", createdBy: "agent" }, item: { createdBy: "agent", creationSource: "mcp" } }),
      missed(3, { status: "interrupted", error: false, message: { text: "/compact" } }),
      ...last(4),
    ]),
    scenario("missed-cancelled", 3, [
      threads(loaded()),
      answered(1),
      missed(2, { status: "cancelled", error: false }),
      { providerTurns: [providerTurn(2, { status: "cancelled", promptDropped: true })] },
      ...last(3),
    ]),
    scenario("missed-images", 4, [
      threads(loaded()),
      missed(1, { item: { attachments: [image("before")] } }),
      answered(2),
      missed(3, { item: { attachments: [image("one"), image("two"), image("one")] } }),
      turn(4, { message: { attachments: [image("two"), image("own")] } }),
      items(userItem(4)),
    ]),
    scenario("missed-then-command", 2, [
      threads(providerThread()),
      missed(1, { item: { attachments: [image("one")] } }),
      ...last(2, { message: { text: "/review it" } }),
    ]),
    scenario("missed-then-compact", 3, [
      threads(loaded()),
      answered(1),
      missed(2),
      ...last(3, { message: { text: "/compact" } }),
    ], { agent: { compacts: true }, hasConversation: true }),
    scenario("missed-with-notes", 3, [
      threads(loaded()),
      turn(1, {
        run: { status: "interrupted", restartCancelledBackgroundWork: cancelled },
        attempt: { nativeThreadId: "native-1" },
      }),
      { providerTurns: [providerTurn(1, { status: "interrupted" })] },
      items(userItem(1)),
      missed(2),
      ...last(3),
    ]),
    scenario("missed-told-already", 3, [
      threads(loaded()),
      missed(1),
      answered(2),
      handoff(2, told("native-1", "inline", ["turn-item:user:1"], ["turn-item:error:1"])),
      ...last(3),
    ]),
    scenario("missed-start-fails", 2, [threads(providerThread()), missed(1), ...last(2)], {
      agent: { start: ["turn-start"] },
    }),
    scenario("missed-start-refused", 2, [threads(providerThread()), missed(1), ...last(2)], {
      agent: { start: ["refused"] },
    }),
    scenario("missed-lost-on-start", 3, [threads(loaded()), answered(1), missed(2), ...last(3)], {
      agent: { start: ["session-lost"] },
      dropsPrompt: true,
    }),
    // The second start failed as well: without a word on what the agent has,
    // and after a refusal.
    scenario("missed-uncertain", 3, [
      threads(loaded()),
      missed(1),
      missed(2),
      handoff(2, told("native-1", "pending", ["turn-item:user:1"], [])),
      ...last(3),
    ]),
    scenario("missed-refused-before", 3, [
      threads(loaded()),
      missed(1),
      missed(2),
      handoff(2),
      ...last(3),
    ]),
    scenario("missed-taken-back", 3, [
      threads(loaded()),
      missed(1),
      turn(2, { run: { status: "rolled_back" } }),
      handoff(2),
      ...last(3),
    ]),

    // The agent takes missed messages into its history, or it cannot and gets
    // them in the prompt.
    ...["yes", "no", "turn-start"].map((injects) =>
      scenario(`injected-${injects}`, 3, [threads(loaded()), answered(1), missed(2), ...last(3)], {
        agent: { injects },
      }),
    ),
    ...["yes", "no"].map((injects) =>
      scenario(`injected-compact-${injects}`, 3, [
        threads(loaded()),
        answered(1),
        missed(2),
        ...last(3, { message: { text: "/compact" } }),
      ], { agent: { compacts: true, injects }, hasConversation: true }),
    ),
    scenario("injected-command", 3, [
      threads(loaded()),
      answered(1),
      missed(2),
      ...last(3, { message: { text: "/review it" } }),
    ], { agent: { injects: "yes" } }),
    scenario("injected-switched-compact", 2, [
      threads(beforeThread(), providerThread()),
      elsewhere(1),
      ...last(2, { message: { text: "/compact" } }),
      switched(2, 1, 1),
    ], { agent: { compacts: true, injects: "yes" }, hasConversation: true }),
    // Stop arrives between the injection and the prompt: no prompt goes out.
    scenario("injected-stopped", 3, [threads(loaded()), answered(1), missed(2), ...last(3)], {
      agent: { injects: "stopped" },
    }),
    scenario("injected-before", 3, [
      threads(loaded()),
      missed(1),
      answered(2),
      handoff(2, told("native-1", "injected", ["turn-item:user:1"], ["turn-item:error:1"])),
      ...last(3),
    ], { agent: { injects: "yes" } }),
    // The start after the injection failed: only what came since goes in.
    scenario("injected-then-missed", 4, [
      threads(loaded()),
      answered(1),
      missed(2),
      missed(3),
      handoff(3, told("native-1", "injected", ["turn-item:user:2", "turn-item:error:2"], [])),
      ...last(4),
    ], { agent: { injects: "yes" } }),
    // Nobody knows whether the injection arrived: a new session is told it all.
    scenario("injected-uncertain", 4, [
      threads(loaded()),
      answered(1),
      missed(2),
      missed(3),
      handoff(3, told("native-1", "pending", ["turn-item:user:2", "turn-item:error:2"], [])),
      ...last(4),
    ], { agent: { injects: "yes" } }),
    scenario("injected-start-refused", 3, [threads(loaded()), answered(1), missed(2), ...last(3)], {
      agent: { injects: "yes", start: ["refused"] },
    }),

    // Codex refuses every turn in a session whose history it cannot read.
    ...[
      ["code", "invalid_encrypted_content", "The history could not be verified."],
      ["answer", null, '{"error":{"code":"invalid_encrypted_content","message":"No."},"status":400}'],
      ["detail", null, '{"message":"{\\"error\\":{\\"code\\":\\"invalid_encrypted_content\\"}}"}'],
      ["audio", "badRequest", "The audio input is too long."],
      ["audio-url", "other", "Invalid 'input[3].audio_url': string too long."],
      ["other", "badRequest", "The request was refused."],
    ].map(([name, code, message]) =>
      scenario(`rejected-${name}`, 3, [threads(codex()), answered(1), rejected(2, code, message), ...last(3)]),
    ),
    scenario("rejected-busy", 3, [threads(codex()), answered(1), rejected(2), ...last(3)], {
      agent: { busy: true },
    }),
    scenario("rejected-elsewhere", 3, [
      threads(codex({ nativeThreadRef: codexRef("native-2") })),
      answered(1),
      rejected(2),
      ...last(3),
    ]),
    scenario("rejected-by-another-agent", 3, [threads(loaded()), answered(1), rejected(2), ...last(3)]),
    scenario("rejected-then-answered", 4, [
      threads(codex()),
      answered(1),
      rejected(2),
      answered(3),
      ...last(4),
    ]),

    // The agent lost its session: a new one is told the conversation.
    scenario("lost", 3, [threads(loaded()), ...talk(2, 3), ...last(3)], {
      agent: { resume: "resume" },
      willRetry: true,
    }),
    scenario("lost-then-dropped", 2, [threads(loaded()), ...talk(1, 3), ...last(2)], {
      agent: { resume: "resume" },
      dropsPrompt: true,
    }),
    scenario("lost-command", 2, [
      threads(loaded()),
      answered(1),
      ...last(2, { message: { text: "/review it" } }),
    ], { agent: { resume: "resume" } }),
    scenario("lost-long", 9, [threads(loaded()), ...talk(8), ...last(9)], {
      agent: { resume: "resume" },
    }),
    scenario("lost-long-small-window", 7, [
      threads(loaded(usage(30_000, 40_000))),
      ...talk(6),
      ...last(7),
    ], { agent: { resume: "resume" } }),
    scenario("lost-tiny-window", 3, [
      threads(loaded(usage(1_000, 2_000))),
      ...talk(2),
      ...last(3),
    ], { agent: { resume: "resume" } }),
    scenario("lost-after-clear", 4, [
      threads(loaded()),
      answered(1),
      answered(2, { run: { status: "completed", freshContext: true } }),
      answered(3, { run: { status: "completed", usageLimitContinuationOfRunId: runId(2) } }),
      ...last(4),
    ], { agent: { resume: "resume" } }),
    scenario("lost-import", 2, [
      threads(loaded()),
      answered(1),
      items(userItem(1, { id: "turn-item:imported", runId: null, nodeId: null, ordinal: 1 })),
      ...last(2),
    ], { appThread: { historyOrigin: "v1_import" }, agent: { resume: "resume" } }),
    scenario("lost-conversation-on-start", 3, [threads(loaded()), ...talk(2, 3), ...last(3)], {
      agent: { start: ["session-lost"] },
      dropsPrompt: true,
    }),
    scenario("lost-conversation-on-start-refused", 2, [threads(loaded()), answered(1), ...last(2)], {
      agent: { start: ["session-lost", "refused"] },
    }),

    // No room for the missed messages in the native session.
    scenario("missed-no-room", 3, [
      threads(loaded(usage(99_000, 100_000))),
      answered(1),
      missed(2),
      ...last(3),
    ]),
    scenario("missed-no-room-anywhere", 3, [
      threads(loaded(usage(1_000, 1_100))),
      answered(1),
      missed(2),
      ...last(3),
    ]),
    // Nothing was measured, so the stored items are counted; pictures weigh most.
    scenario("missed-estimated-room", 3, [threads(loaded()), ...seen(9), missed(2), ...last(3)]),
    scenario("missed-estimated-no-room", 3, [threads(loaded()), ...seen(12), missed(2), ...last(3)]),
    scenario("missed-estimated-unnamed", 3, [
      threads(loaded()),
      ...seen(12).map((records) => ({
        ...records,
        attempts: records.attempts.map(({ nativeThreadId: _, ...attempt }) => attempt),
      })),
      missed(2),
      ...last(3),
    ]),
    scenario("missed-estimated-told", 3, [
      threads(loaded()),
      ...seen(12).map((records) => ({
        ...records,
        attempts: records.attempts.map(({ nativeThreadId: _, ...attempt }) => attempt),
      })),
      missed(2),
      handoff(1, told("native-1", "inline", ["turn-item:user:1"], [])),
      ...last(3),
    ]),

    // Quoted answers and threads of earlier messages come with how to read them.
    scenario("missed-with-sources", 2, [
      threads(providerThread()),
      missed(1, { item: sources, message: { text: sources.text } }),
      ...last(2),
    ], { hasConversation: true }),
    scenario("lost-with-sources", 2, [
      threads(loaded()),
      { ...answered(1), turnItems: [userItem(1, sources), said(1, 1, "Done.")] },
      ...last(2),
    ], { agent: { resume: "resume" } }),

    // Stopped turns that the agent may not have kept (`nativeTurnKept`).
    scenario("stopped-turn-kept", 2, [threads(loaded()), stopped(1), ...last(2)], says({ 1: "kept" })),
    scenario("stopped-turn-dropped", 2, [threads(loaded()), stopped(1), ...last(2)], says({ 1: "dropped" })),
    scenario("stopped-turn-dropped-cancelled", 2, [
      threads(loaded()),
      stopped(1, "cancelled"),
      ...last(2),
    ], says({ 1: "dropped" })),
    scenario("stopped-turn-no-answer", 2, [threads(loaded()), stopped(1), ...last(2)], says({ 1: "resume" })),
    scenario("stopped-turns-dropped", 4, [
      threads(loaded()),
      answered(1),
      stopped(2),
      stopped(3, "cancelled"),
      ...last(4),
    ], says({ 2: "dropped", 3: "dropped" })),
    scenario("stopped-turns-one-kept", 3, [
      threads(loaded()),
      stopped(1),
      stopped(2),
      ...last(3),
    ], says({ 1: "kept", 2: "dropped" })),
    // A run whose message never reached the agent does not hide the turn before it.
    scenario("stopped-turn-behind-a-failed-start", 3, [
      threads(loaded()),
      stopped(1),
      missed(2),
      ...last(3),
    ], says({ 1: "dropped" })),
    scenario("stopped-turn-takes-history-along", 4, [
      threads(loaded()),
      answered(1),
      stopped(2),
      stopped(3),
      along("own", 3, 3),
      along("later", 1, 3),
      along("earlier", 1, 1),
      along("other-session", 3, 3, { nativeThreadId: "native-0" }),
      along("unsent", 3, 3, { status: "pending" }),
      ...last(4),
    ], says({ 2: "dropped", 3: "dropped" })),
    scenario("stopped-turn-run-stopped", 2, [threads(loaded()), stopped(1), ...last(2)], says({ 1: "stopped" })),
    // Nothing to ask about.
    scenario("stopped-turn-answered", 2, [threads(loaded()), answered(1), ...last(2)], says({ 1: "dropped" })),
    scenario("stopped-turn-other-session", 2, [
      threads(loaded()),
      stopped(1, "interrupted", { nativeThreadRef: ref("native-0") }),
      ...last(2),
    ], says({ 1: "dropped" })),
    scenario("stopped-turn-unnamed", 2, [
      threads(loaded()),
      stopped(1, "interrupted", { nativeTurnRef: null }),
      ...last(2),
    ], says({ 1: "dropped" })),

    // The effect gave up on the run.
    scenario("give-up", 1, first(), { fail: gaveUp }),
    scenario("give-up-message", 1, first(), {
      fail: { ...gaveUp, message: "No luck: api_key=abc123 https://user:pw@example.com/a?b=c." },
    }),
    scenario("give-up-stale", 1, first(), { fail: { ...gaveUp, attemptId: attemptId(1, 2) } }),

    // The conversation comes from another provider instance.
    scenario("switched", 2, [
      threads(beforeThread(), providerThread()),
      elsewhere(1),
      ...last(2),
      switched(2, 1, 1),
    ]),
    // The summary of the switch still waits: there is nothing to compact.
    scenario("switched-compact", 2, [
      threads(beforeThread(), providerThread()),
      elsewhere(1),
      ...last(2, { message: { text: " /Compact " } }),
      switched(2, 1, 1),
    ], { agent: { compacts: true }, hasConversation: true }),
    // A partial history does not stand in the way.
    scenario("switched-back-compact", 3, [
      threads(loaded(), beforeThread({ firstRunOrdinal: 2, lastRunOrdinal: 2 })),
      answered(1),
      elsewhere(2),
      ...last(3, { message: { text: "/compact" } }),
      switched(3, 2, 2, { strategy: "delta_since_target_last_seen" }),
    ], { agent: { compacts: true }, hasConversation: true }),
    scenario("switched-back", 3, [
      threads(loaded(), beforeThread({ firstRunOrdinal: 2, lastRunOrdinal: 2 })),
      answered(1),
      elsewhere(2),
      ...last(3),
      switched(3, 2, 2, { strategy: "delta_since_target_last_seen" }),
    ]),
    scenario("switched-back-lost", 3, [
      threads(loaded(), beforeThread({ firstRunOrdinal: 2, lastRunOrdinal: 2 })),
      answered(1),
      elsewhere(2),
      ...last(3),
      switched(3, 2, 2, { strategy: "delta_since_target_last_seen" }),
    ], { agent: { resume: "resume" } }),
    scenario("switched-back-lost-on-start", 3, [
      threads(loaded(), beforeThread({ firstRunOrdinal: 2, lastRunOrdinal: 2 })),
      answered(1),
      elsewhere(2),
      ...last(3),
      switched(3, 2, 2, { strategy: "delta_since_target_last_seen" }),
    ], { agent: { start: ["session-lost"] } }),
    // Files of requests the other instance never answered go along.
    scenario("switched-unanswered-files", 5, [
      threads(beforeThread({ lastRunOrdinal: 4 }), providerThread()),
      elsewhere(1, "failed", picture("answered-since")),
      elsewhere(2),
      elsewhere(3, "failed", picture("asked")),
      elsewhere(4, "interrupted", { attachments: [image("asked"), image("again")] }),
      ...last(5, { message: picture("own") }),
      switched(5, 1, 4),
    ]),
    scenario("switched-after-command", 4, [
      threads(beforeThread({ lastRunOrdinal: 3 }), providerThread()),
      elsewhere(1),
      elsewhere(2, "failed", picture("asked")),
      elsewhere(3, "completed", { text: "/review it" }, { text: "/review it" }),
      ...last(4),
      switched(4, 1, 3),
    ]),
    // The first turn here failed before it took the history.
    scenario("switched-then-failed", 3, [
      threads(beforeThread(), providerThread({ firstRunOrdinal: 2, lastRunOrdinal: 2 })),
      elsewhere(1, "failed", picture("asked")),
      missed(2),
      ...last(3),
      switched(2, 1, 1),
    ]),
    scenario("switched-then-command", 3, [
      threads(beforeThread(), loaded({ firstRunOrdinal: 2, lastRunOrdinal: 2 })),
      elsewhere(1),
      answered(2, { message: { text: "/review it" } }),
      ...last(3),
      switched(2, 1, 1),
    ]),
    scenario("switched-taken-already", 3, [
      threads(beforeThread(), loaded({ firstRunOrdinal: 2, lastRunOrdinal: 2 })),
      elsewhere(1),
      { ...answered(2), ...turn(2, { run: { status: "failed" }, attempt: { nativeThreadId: "native-1" } }) },
      ...last(3),
      switched(2, 1, 1, told("native-1", "inline", ["turn-item:user:1"], [])),
    ]),
    scenario("switched-command", 2, [
      threads(beforeThread(), providerThread()),
      elsewhere(1),
      ...last(2, { message: { text: "/review it" } }),
      switched(2, 1, 1),
    ]),
    scenario("switched-other-thread", 2, [
      threads(beforeThread(), providerThread()),
      elsewhere(1),
      ...last(2),
      switched(2, 1, 1, { toProviderThreadId: before, targetRunId: runId(1) }),
    ]),
    // A rewind undid the first run here, and the next one takes its history.
    scenario("switched-taken-back", 4, [
      ...takenBack(),
      turn(4),
      items(
        userItem(4, {
          modelSwitch: { from: { ...model, instanceId: other }, to: model },
        }),
      ),
    ]),
    scenario("switched-taken-back-uncertain", 4, [
      ...takenBack(told("native-1", "pending", ["turn-item:user:1"], [])),
      ...last(4),
    ]),
    scenario("switched-taken-back-told", 4, [
      ...takenBack(told("native-1", "inline", ["turn-item:user:1"], [])),
      ...last(4),
    ]),
    scenario("switched-taken-back-then-command", 5, [
      ...takenBack(),
      answered(4, { message: { text: "/review it" } }),
      ...last(5),
    ]),
    scenario("switched-taken-back-then-missed", 5, [
      ...takenBack(),
      missed(4),
      ...last(5),
    ]),
    scenario("switched-taken-back-fresh", 4, [
      ...takenBack(),
      ...last(4, { run: { freshContext: true } }),
    ]),
    // An imported conversation, told to its first agent.
    scenario("imported", 1, [
      threads(providerThread()),
      ...last(1),
      handoff(1, {
        fromProviderThreadIds: [],
        strategy: "manual_context",
        history: {
          messages: [
            { role: "user", text: "Old question", threadId: thread, runId: null, itemId: "turn-item:old", providerThreadId: null, status: "completed", kind: "user_message" },
          ],
          coverage: "Provider context handoff.",
          omittedItems: 0,
          omittedItemIds: [],
        },
      }),
    ], { appThread: { historyOrigin: "v1_import" } }),
    ...forked({
      scenario, threads, items, turn, answered, providerThread, loaded, providerTurn, userItem,
      said, work, last, handoff, appThread, thread, runId, at, ref, main,
    }),
  ];
}
