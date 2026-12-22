// Scenarios of threads that were forked from another one, side chats among
// them. scenarios.mjs passes its helpers and adds what comes back.

export const parent = "thread:0";
const parentMain = "provider-thread:parent";

/** The records of `parts` as those of another thread. */
const rowsOf = (parts, name) => {
  const rows = {};
  for (const part of parts)
    for (const [list, more] of Object.entries(part)) rows[list] = [...(rows[list] ?? []), ...more];
  const text = JSON.stringify(rows)
    .replaceAll("thread:1\"", `thread:${name}"`)
    .replaceAll("thread%3A1", `thread%3A${name}`)
    .replaceAll("provider-thread:main", name === "0" ? parentMain : `provider-thread:${name}`)
    .replaceAll(
      /"(run-attempt|node:root|message|checkpoint-scope|turn-item:[a-z-]+|provider-turn:claudeAgent):/g,
      `"$1:of-${name}:`,
    )
    .replaceAll("native-1", `native-of-${name}`);
  return JSON.parse(text);
};

export function forked(kit) {
  const { scenario, threads, items, turn, answered, providerThread, loaded, providerTurn } = kit;
  const { userItem, said, work, last, handoff, appThread, thread, runId, at, ref, main } = kit;
  const parentRun = (ordinal) => runId(ordinal).replace("%3A1", "%3A0");
  const forkedFrom = (ordinal = 1) => ({ type: "run", threadId: parent, runId: parentRun(ordinal) });
  const isFork = { forkedFrom: forkedFrom() };
  const isSide = {
    forkedFrom: forkedFrom(),
    lineage: { parentThreadId: parent, relationshipToParent: "fork", rootThreadId: parent, sideChat: true },
  };
  const talked = (ordinal, patch) => ({
    ...answered(ordinal, patch),
    turnItems: [userItem(ordinal), ...work(ordinal), said(ordinal, 10, `Answer ${ordinal}`)],
  });
  const source = (parts, patch = {}, name = "0") => ({
    thread: appThread({ id: `thread:${name}`, activeProviderThreadId: parentMain, ...patch }),
    ...rowsOf([threads(loaded()), ...parts], name),
  });
  const two = () => source([talked(1), talked(2)]);
  const forkRuns = { [thread]: [parentRun(1)] };
  const transfer = (patch = {}, ordinal = 1) => ({
    contextTransfers: [
      {
        id: "context-transfer:fork",
        type: "fork",
        sourceThreadId: parent,
        targetThreadId: thread,
        sourcePoint: { threadId: parent, runId: parentRun(ordinal) },
        basePoint: null,
        sourceProviderInstanceId: "claude-1",
        targetProviderInstanceId: null,
        targetRunId: runId(1),
        status: "pending",
        resolution: null,
        createdBy: "user",
        error: null,
        createdAt: at(3),
        updatedAt: at(3),
        consumedAt: null,
        ...patch,
      },
    ],
  });
  const copied = {
    status: "consumed",
    resolution: { strategy: "native_fork", providerThreadRef: ref("native-1") },
    consumedAt: at(4),
  };
  const fromParent = { forkedFrom: { providerThreadId: parentMain } };
  const first = (patch, more = {}) => [
    threads(providerThread(fromParent)),
    ...last(1, patch),
    transfer(more),
  ];
  const fork = (name, ordinal, parts, options = {}) =>
    scenario(name, ordinal, parts, { appThread: isFork, others: [two()], forkRuns, ...options });

  // What a side chat is told of its parent.
  const digest = (patch = {}, ordinal = 1) => ({
    contextHandoffs: [
      {
        ...handoff(ordinal, {
          id: "context-handoff:side",
          transferId: "context-transfer:fork",
          fromProviderThreadIds: [],
          strategy: "manual_context",
          summaryText: "This is a side chat.\n- User: Request 2",
          ...patch,
        }).contextHandoffs[0],
      },
    ],
  });
  const taken = (nativeThreadId = "native-1", status = "inline") => ({
    delivery: { nativeThreadId, status, runId: runId(1), itemIds: [] },
  });
  const side = (name, ordinal, parts, options = {}) =>
    fork(name, ordinal, parts, { appThread: isSide, ...options });
  // A side chat that answered once.
  const later = (patch, delivered = taken()) => [
    threads(loaded(fromParent)),
    answered(1),
    ...last(2, patch),
    transfer(copied),
    digest(delivered),
  ];
  const failed = (ordinal) => [
    turn(ordinal, { run: { status: "failed", startedAt: null }, attempt: { startedAt: null, status: "failed" } }),
    items(userItem(ordinal)),
  ];
  const fullHistory = (patch = {}) =>
    handoff(1, {
      id: "context-handoff:history",
      transferId: "context-transfer:fork",
      fromProviderThreadIds: [parentMain],
      strategy: "full_thread_summary",
      ...patch,
    });

  return [
    fork("fork-native", 1, first()),
    // The agent is asked for the newest turn when nothing followed it.
    fork("fork-native-head", 1, [
      threads(providerThread(fromParent)),
      ...last(1),
      transfer({}, 2),
    ], { appThread: { forkedFrom: forkedFrom(2) } }),
    fork("fork-native-undone", 1, first(), {
      others: [source([talked(1), talked(2, { run: { status: "rolled_back" } })])],
    }),
    fork("fork-native-with-output-schema", 1, first({ message: { creationSource: "mcp", createdBy: "agent" } })),
    fork("fork-native-stopped", 1, first(), { agent: { fork: "stopped" } }),
    fork("fork-native-fails", 1, first(), { agent: { fork: "fork" } }),
    fork("fork-native-fails-retry", 1, first(), { agent: { fork: "fork" }, willRetry: true, fails: true }),
    fork("fork-native-fails-then-ensure", 1, first(), { agent: { fork: "fork", ensure: "ensure" } }),
    fork("fork-native-fails-stopped", 1, first(), { agent: { fork: "stopped-failing" } }),
    fork("fork-while-source-runs", 1, first(), {
      others: [source([talked(1), turn(2, { run: { status: "running" } })])],
    }),
    // Without a native id for its turn, a busy source cannot be copied.
    fork("fork-source-unbounded", 1, first(), {
      others: [
        source([
          { ...talked(1), providerTurns: [providerTurn(1, { nativeTurnRef: null })] },
          turn(2, { run: { status: "running" } }),
        ]),
      ],
    }),
    fork("fork-source-runs-again", 1, first(), {
      others: [source([{ ...talked(1), ...turn(1, { run: { status: "running" } }) }])],
    }),
    fork("fork-source-gone", 1, first(), { others: [source([])], willRetry: true, fails: true }),
    fork("fork-of-a-fork-told", 1, first(), {
      agent: { fork: "fork" },
      others: [
        source([talked(1)], { forkedFrom: { type: "run", threadId: "thread:7", runId: "run:thread%3A7:2" } }),
        source([talked(1), talked(2)], {}, "7"),
      ],
      forkRuns: { ...forkRuns, [parent]: ["run:thread%3A7:1", "run:thread%3A7:2"] },
    }),
    // The second turn needs what the fork brought along when its session is gone.
    fork("fork-lost", 2, [
      threads(loaded(fromParent)),
      talked(1),
      ...last(2),
      transfer(copied),
    ], { agent: { resume: "resume" } }),
    fork("fork-lost-on-start", 2, [
      threads(loaded(fromParent)),
      talked(1),
      ...last(2),
      transfer(copied),
    ], { agent: { start: ["session-lost"] } }),
    fork("fork-lost-after-clear", 3, [
      threads(loaded(fromParent)),
      talked(1),
      answered(2, { run: { status: "completed", freshContext: true } }),
      ...last(3),
      transfer(copied),
    ], { agent: { resume: "resume" } }),
    fork("fork-lost-retry", 2, [
      threads(loaded(fromParent)),
      talked(1),
      ...last(2),
      transfer(copied),
    ], { agent: { resume: "resume" }, willRetry: true }),
    // A rewind undid the fork's only run, in a copied session.
    fork("fork-emptied", 2, [
      threads(loaded(fromParent)),
      answered(1, { run: { status: "rolled_back" }, attempt: { nativeThreadId: "native-1" } }),
      ...last(2),
      transfer(copied),
    ]),
    // The same when the fork was told the history: the next run takes it again.
    fork("fork-told-then-undone", 2, [
      threads(loaded({ nativeThreadRef: ref("native-2") })),
      answered(1, { run: { status: "rolled_back" }, attempt: { nativeThreadId: "native-1" } }),
      ...last(2),
      transfer({ status: "resolved_portable", resolution: { strategy: "portable_context", contextHandoffId: "context-handoff:history" } }),
      fullHistory(taken()),
    ]),

    side("side-native", 1, [...first(), digest()]),
    side("side-native-fails", 1, [...first(), digest()], { agent: { fork: "fork" } }),
    side("side-told", 1, [
      threads(providerThread()),
      ...last(1),
      fullHistory(),
      digest(),
    ]),
    side("side-with-output-schema", 1, [
      ...first({ message: { createdBy: "agent", creationSource: "mcp", outputSchema: { type: "object" } } }),
      digest(),
    ]),
    side("side-command", 1, [...first({ message: { text: "/review it" } }), digest()]),
    side("side-compact", 2, later({ message: { text: "/compact" } }, {}), {
      agent: { compacts: true },
    }),
    side("side-dropped", 1, [...first(), digest()], { dropsPrompt: true }),
    side("side-refused", 1, [...first(), digest()], { agent: { start: ["refused"] } }),
    side("side-second-turn", 2, later()),
    side("side-after-command", 2, [
      threads(loaded(fromParent)),
      answered(1, { message: { text: "/review it" } }),
      ...last(2),
      transfer(copied),
      digest(),
    ]),
    side("side-after-failed-start", 2, [
      threads(loaded({ ...fromParent, firstRunOrdinal: 1, lastRunOrdinal: 1 })),
      ...failed(1),
      ...last(2),
      transfer(copied),
      digest(),
    ]),
    side("side-lost", 2, later(), { agent: { resume: "resume" } }),
    side("side-lost-refused", 2, later(), { agent: { resume: "resume", start: ["refused"] } }),
    side("side-lost-on-start", 2, later(), { agent: { start: ["session-lost"] } }),
    side("side-lost-dropped", 2, later(), { agent: { resume: "resume" }, dropsPrompt: true }),
    side("side-lost-command", 2, later({ message: { text: "/review it" } }), {
      agent: { resume: "resume" },
    }),
    side("side-undone", 2, [
      threads(loaded({ ...fromParent, nativeThreadRef: ref("native-2") })),
      answered(1, { run: { status: "rolled_back" }, attempt: { nativeThreadId: "native-1" } }),
      ...last(2),
      transfer(copied),
      digest(taken()),
    ]),
    side("side-cleared", 2, [
      threads(providerThread()),
      answered(1),
      ...last(2, { run: { freshContext: true } }),
      transfer(copied),
      digest(),
    ]),
    side("side-cleared-before", 3, [
      threads(loaded()),
      answered(1),
      answered(2, { run: { status: "completed", freshContext: true } }),
      ...last(3),
      transfer(copied),
      digest(taken("native-0")),
    ]),
    side("side-scheduled", 2, [
      threads(loaded(), providerThread({ id: "provider-thread:side" })),
      answered(1),
      turn(2, {
        run: { freshContext: true, providerThreadId: "provider-thread:side" },
        message: { scheduledTaskId: "scheduled-task:1" },
      }),
      items(userItem(2, { scheduledTaskId: "scheduled-task:1", providerThreadId: "provider-thread:side" })),
      transfer(copied),
      digest(),
    ]),
    // Continues a turn that was stopped before the side chat heard of its parent.
    side("side-resumed", 2, [
      threads(loaded(fromParent)),
      turn(1, { run: { status: "interrupted" }, attempt: { nativeThreadId: "native-1" } }),
      items(userItem(1)),
      { providerTurns: [providerTurn(1, { status: "interrupted" })] },
      ...last(2, { run: { manualContinuationOfRunId: runId(1) }, message: { text: "" } }),
      transfer(copied),
      digest(),
    ], { agent: { resumesTurns: true } }),
  ];
}
