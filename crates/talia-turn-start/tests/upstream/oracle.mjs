// Runs upstream's ProviderTurnStartService over a scenario of scenarios.mjs
// with every service around it replaced by a small fake, and returns what it
// did: the session calls, the events it wrote and the run it handed over.
//
// The Rust test (tests/it/world.rs) has the same fakes. Both sides apply the
// written events to the scenario's records, so later reads see them.

const root = process.env.TALIA_UPSTREAM;
if (!root) throw new Error("TALIA_UPSTREAM is not set; run `. scripts/upstream-env.sh`");
const { createRequire } = await import("node:module");
const { pathToFileURL } = await import("node:url");
const requireServer = createRequire(`${root}/apps/server/package.json`);
const dep = (name) => import(pathToFileURL(requireServer.resolve(name)).href);
const v2 = (name) => import(`${root}/apps/server/src/orchestration-v2/${name}.ts`);
const server = (name) => import(`${root}/apps/server/src/${name}.ts`);

const Effect = await dep("effect/Effect");
const Layer = await dep("effect/Layer");
const Option = await dep("effect/Option");
const Schema = await dep("effect/Schema");
const DateTime = await dep("effect/DateTime");
const TestClock = await dep("effect/testing/TestClock");
const NodeServices = await dep("@effect/platform-node/NodeServices");
const C = await import(`${root}/packages/contracts/src/index.ts`);
const Adapter = await import(`${root}/packages/provider-core/src/server/ProviderAdapter.ts`);
const IdAllocator = await import(`${root}/packages/provider-core/src/server/IdAllocator.ts`);
const { ProviderWorkspaceMissingError } = await server("provider/Errors");

const Start = await v2("ProviderTurnStartService");
const Handoffs = await v2("ContextHandoffService");
const Sessions = await v2("ProviderSessionManager");
const RuntimePolicy = await v2("RuntimePolicy");
const services = {
  launches: (await v2("DelegateLaunches")).DelegateLaunches,
  eventSink: (await v2("EventSink")).EventSinkV2,
  idAllocator: IdAllocator.IdAllocatorV2,
  config: (await server("config")).ServerConfig,
  settings: (await server("serverSettings")).ServerSettingsService,
  gitWorkflow: (await server("git/GitWorkflowService")).GitWorkflowService,
  projectService: (await server("project/ProjectService")).ProjectService,
  projects: (await v2("ProjectStore")).ProjectStoreV2,
  setupScripts: (await server("project/ProjectSetupScriptRunner")).ProjectSetupScriptRunner,
  providerAuth: (await server("provider/ProviderAuthService")).ProviderAuthService,
  projectionStore: (await v2("ProjectionStore")).ProjectionStoreV2,
  sessions: Sessions.ProviderSessionManagerV2,
  runExecution: (await v2("RunExecutionService")).RunExecutionServiceV2,
  policy: RuntimePolicy.RuntimePolicyV2,
  positions: (await v2("TurnItemPositionStore")).TurnItemPositionStoreV2,
  compactions: (await v2("BackgroundCompactionService")).BackgroundCompactions,
  taskFolders: (await server("workspace/TaskFolders")).TaskFolders,
  worktreeRestore: (await server("workspace/restoreMissingWorktree")).ThreadWorktreeRestore,
};

const LISTS = {
  runs: C.OrchestrationV2Run,
  attempts: C.OrchestrationV2RunAttempt,
  nodes: C.OrchestrationV2ExecutionNode,
  subagents: C.OrchestrationV2Subagent,
  providerSessions: C.OrchestrationV2ProviderSession,
  providerThreads: C.OrchestrationV2ProviderThread,
  providerTurns: C.OrchestrationV2ProviderTurn,
  messages: C.OrchestrationV2ConversationMessage,
  turnItems: C.OrchestrationV2TurnItem,
  checkpointScopes: C.OrchestrationV2CheckpointScope,
  checkpoints: C.OrchestrationV2Checkpoint,
  contextHandoffs: C.OrchestrationV2ContextHandoff,
  contextTransfers: C.OrchestrationV2ContextTransfer,
};
const LIST_OF_EVENT = {
  "run.updated": "runs",
  "run-attempt.updated": "attempts",
  "node.updated": "nodes",
  "provider-session.updated": "providerSessions",
  "provider-thread.updated": "providerThreads",
  "provider-turn.updated": "providerTurns",
  "turn-item.updated": "turnItems",
  "context-handoff.updated": "contextHandoffs",
  "context-transfer.updated": "contextTransfers",
};

const encode = (schema, value) =>
  JSON.parse(JSON.stringify(Schema.encodeSync(Schema.toCodecJson(schema))(value)));
const decode = (schema, value) => Schema.decodeUnknownSync(Schema.toCodecJson(schema))(value);
const asEvent = (event) => encode(C.OrchestrationV2DomainEvent, event);
const asThread = (thread) =>
  thread === undefined ? null : encode(C.OrchestrationV2ProviderThread, thread);

/** A service whose methods are the given ones; any other use names itself. */
const fake = (name, methods) =>
  new Proxy(methods, {
    get(target, key) {
      if (key in target || typeof key === "symbol") return target[key];
      throw new Error(`the oracle has no ${name}.${String(key)}`);
    },
    has: (target, key) => key in target,
  });

/** The failures a scenario can name. tests/it/world.rs builds the same ones. */
function failure(name, { driver, providerThreadId, runId, threadId, sessionId }) {
  const detail = new Error("the agent said no");
  switch (name) {
    case "open":
      return new Adapter.ProviderAdapterOpenSessionError({
        driver,
        providerSessionId: sessionId,
        cause: detail,
      });
    case "sign-in":
      return new Adapter.ProviderAdapterOpenSessionError({
        driver,
        providerSessionId: sessionId,
        requiresSignIn: true,
        cause: detail,
      });
    case "resume":
      return new Adapter.ProviderAdapterResumeThreadError({
        driver,
        providerSessionId: sessionId,
        providerThreadId,
        cause: detail,
      });
    case "in-use":
      return new Adapter.ProviderAdapterThreadInUseError({
        driver,
        providerThreadId,
        detail: "Another client is using this conversation.",
        cause: detail,
      });
    case "fork":
      return new Adapter.ProviderAdapterForkThreadError({ driver, providerThreadId, cause: detail });
    case "ensure":
      return new Adapter.ProviderAdapterEnsureThreadError({ driver, threadId, cause: detail });
    case "interrupt":
      return new Adapter.ProviderAdapterInterruptError({
        driver,
        providerThreadId,
        providerTurnId: "provider-turn:claudeAgent:native-turn-1",
        cause: detail,
      });
    case "turn-start":
      return new Adapter.ProviderAdapterTurnStartError({
        driver,
        threadId,
        providerThreadId,
        runId,
        cause: detail,
      });
    case "refused":
      return new Adapter.ProviderAdapterTurnStartError({
        driver,
        threadId,
        providerThreadId,
        runId,
        refusedBeforePrompt: true,
        cause: detail,
      });
    case "session-lost":
      return new Adapter.ProviderAdapterTurnStartError({
        driver,
        threadId,
        providerThreadId,
        runId,
        cause: Object.assign(new Error("connection lost"), { _tag: "AcpTransportError" }),
      });
    default:
      throw new Error(`no failure ${name}`);
  }
}

export async function run(scenario) {
  const calls = [];
  const writes = [];
  let rootRun = null;
  let events = 0;
  let started = 0;
  // Decoding fills in what older records lack; the Rust side starts from the
  // same.
  const decoded = (input) => ({
    thread: decode(C.OrchestrationV2AppThread, input.thread),
    ...Object.fromEntries(
      Object.entries(LISTS).map(([list, schema]) => [
        list,
        (input[list] ?? []).map((row) => decode(schema, row)),
      ]),
    ),
  });
  const encoded = (rows) => ({
    thread: encode(C.OrchestrationV2AppThread, rows.thread),
    ...Object.fromEntries(
      Object.entries(LISTS)
        .filter(([list]) => rows[list].length > 0)
        .map(([list, schema]) => [list, rows[list].map((row) => encode(schema, row))]),
    ),
  });
  const records = decoded(scenario.records);
  const otherRecords = (scenario.others ?? []).map(decoded);
  const stored = encoded(records);
  const others = otherRecords.map(encoded);
  const recordsOf = (id) =>
    id === records.thread.id ? records : otherRecords.find((other) => other.thread.id === id);
  const agent = scenario.agent ?? {};
  const runId = scenario.runId;
  const threadId = records.thread.id;
  const theRun = () => records.runs.find((candidate) => candidate.id === runId);
  const providerThread = records.providerThreads.find(
    (candidate) => candidate.id === theRun().providerThreadId,
  );
  const driver = providerThread?.driver;
  const ids = {
    driver,
    providerThreadId: providerThread?.id,
    runId,
    threadId,
    sessionId: providerThread?.providerSessionId,
  };
  const call = (name, input) => calls.push({ call: name, ...input });
  const answer = (name, value) =>
    name === undefined ? Effect.succeed(value) : Effect.fail(failure(name, ids));

  const nativeRef = (nativeId) => ({ driver, nativeId, strength: "strong" });
  let copyHeld = scenario.copy !== undefined;
  const readyCopy = scenario.copy && {
    appThreadId: threadId,
    providerThreadId: providerThread.id,
    providerSessionId: providerThread.providerSessionId,
    providerInstanceId: providerThread.providerInstanceId,
    sourceNativeThreadId: "native-1",
    modelSelection: { ...theRun().modelSelection, ...(scenario.copy.model ? { model: scenario.copy.model } : {}) },
    requiresUnpinnedHead: true,
    usedTokensAtCut: scenario.copy.usedTokensAtCut,
    prepared: {
      nativeThreadId: "native-compacted",
      sourceNativeThreadId: "native-1",
      cutPoint: "native-turn-2",
      afterTokenCount: scenario.copy.afterTokenCount,
      tokensAtCut: scenario.copy.tokensAtCut,
    },
  };
  const session = {
    instanceId: providerThread?.providerInstanceId,
    driver,
    providerSessionId: providerThread?.providerSessionId,
    providerSession: records.providerSessions[0],
    ensureThread: (input) => {
      call("ensureThread", {
        title: input.title,
        model: input.modelSelection.model,
        cwd: input.runtimePolicy.cwd,
        providerSessionId: input.providerSessionId,
        existing: asThread(input.existingProviderThread),
        forceNew: input.forceNewNativeThread ?? false,
      });
      started += 1;
      return answer(agent.ensure, {
        ...input.existingProviderThread,
        nativeThreadRef: nativeRef(agent.sameNativeId ?? `native-new-${started}`),
        status: "idle",
      });
    },
    resumeThread: (input) => {
      call("resumeThread", {
        providerThread: asThread(input.providerThread),
        model: input.modelSelection.model,
        cwd: input.runtimePolicy.cwd,
        importedNativeSession: input.importedNativeSession ?? false,
        restartContinuationRun: input.restartContinuationRunId ?? null,
      });
      return answer(agent.resume, { ...input.providerThread, status: "idle" });
    },
    forkThread: (input) => {
      const turns = input.sourceProviderTurns.map((turn) => turn.id);
      call("forkThread", {
        source: asThread(input.sourceProviderThread),
        sourceTurns: turns,
        turn: input.providerTurnId ?? null,
        message: input.message?.id ?? null,
        targetThreadId: input.targetThreadId,
        model: input.modelSelection.model,
        cwd: input.runtimePolicy.cwd,
      });
      const said = agent.fork?.startsWith("stopped") ? agent.fork : undefined;
      if (said !== undefined) upsert(records.runs, { ...theRun(), status: "cancelled" });
      if (said === undefined && agent.fork !== undefined) return answer(agent.fork, undefined);
      if (said === "stopped-failing") return answer("fork", undefined);
      return Effect.succeed({
        ...input.sourceProviderThread,
        id: "provider-thread:minted",
        appThreadId: input.targetThreadId,
        nativeThreadRef: nativeRef("native-copy"),
        forkedFrom: { providerThreadId: input.sourceProviderThread.id },
        status: "idle",
      });
    },
    interruptTurn: (input) => {
      call("interruptTurn", {
        providerThread: asThread(input.providerThread),
        providerTurnId: input.providerTurnId,
        requestRuntimeRestart: input.requestRuntimeRestart ?? false,
      });
      return answer(agent.interrupt, undefined);
    },
    startTurn: (input) => {
      call("startTurn", turn(input));
      const failed = agent.start?.shift();
      return answer(failed ?? undefined, undefined);
    },
    // What the session says about each stopped turn; "stopped" also stops the
    // run that asks.
    ...(agent.turns
      ? {
          nativeTurnKept: ({ providerThread, nativeTurnId }) => {
            call("nativeTurnKept", { providerThread: asThread(providerThread), nativeTurnId });
            const said = agent.turns[nativeTurnId];
            if (said === "kept" || said === "dropped") return Effect.succeed(said === "kept");
            if (said !== "stopped") return Effect.fail(failure(said, ids));
            upsert(records.runs, { ...theRun(), status: "cancelled" });
            return Effect.succeed(false);
          },
        }
      : {}),
    ...(agent.compacts ? { compactThread: (input) => compact(input) } : {}),
    // What the adapter knows of a model's window before the agent reports it.
    ...(agent.window ? { getModelContextWindow: () => agent.window } : {}),
    ...(agent.reads ? { prefersMessageReferences: true } : {}),
    ...(agent.receipts ? { supportsRestartSteerReceipts: () => true } : {}),
    // Whether it puts earlier messages into its history, or the failure.
    ...(agent.injects
      ? {
          injectHistory: ({ providerThread, messages, context }) => {
            call("injectHistory", { providerThread: asThread(providerThread), messages, context });
            // The user stops the run while the history goes in.
            if (agent.injects === "stopped") {
              upsert(records.runs, { ...theRun(), status: "cancelled" });
              return Effect.succeed(true);
            }
            return agent.injects === "yes" || agent.injects === "no"
              ? Effect.succeed(agent.injects === "yes")
              : Effect.fail(failure(agent.injects, ids));
          },
        }
      : {}),
    ...(agent.busy ? { hasPendingBackgroundWork: Effect.succeed(true) } : {}),
    ...(agent.reuses ? { canReuseContextUsage: () => true } : {}),
    // A copy compacted in the background, as the scenario describes it.
    ...(scenario.copy
      ? {
          applyPreparedCompaction: (input) => {
            call("applyPreparedCompaction", {
              providerThread: asThread(input.providerThread),
              prepared: input.prepared.nativeThreadId,
              model: input.modelSelection.model,
            });
            // The watcher dropped the copy while it was applied.
            if (agent.droppedMeanwhile) copyHeld = false;
            if (agent.apply === "none") return Effect.succeed(null);
            if (agent.apply === "fail") return Effect.fail(failure("resume", ids));
            return Effect.succeed({
              ...input.providerThread,
              nativeThreadRef: nativeRef(input.prepared.nativeThreadId),
            });
          },
          discardPreparedCompaction: (prepared) =>
            Effect.sync(() => call("discardPreparedCompaction", { prepared: prepared.nativeThreadId })),
          compactionThreshold: () => Effect.succeed(agent.threshold),
        }
      : {}),
    ...(agent.resumesTurns
      ? {
          resumeTurn: ({ messageId, ...input }) => {
            call("startTurn", turn(Adapter.resumeTurnInput({ messageId, ...input })));
            return Effect.void;
          },
        }
      : {}),
  };
  const compact = (input) => {
    call("compactThread", turn(input));
    return Effect.void;
  };
  const turn = (input) => ({
    providerThread: asThread(input.providerThread),
    text: input.message.text,
    attachments: input.message.attachments.map((attachment) => attachment.id),
    inlineContextLength: input.inlineContextLength ?? null,
    resume: input.resume ?? false,
    restartContinuationOf: input.restartContinuationOfRunId ?? null,
  });

  const upsert = (list, row) => {
    const at = list.findIndex((other) => other.id === row.id);
    if (at < 0) list.push(row);
    else list[at] = row;
  };
  const allocate = Effect.sync(() => {
    events += 1;
    return C.EventId.make(`event:v7-${events}`);
  });
  // The parts are the ones of IdAllocator.ts; the uuid counts as the Rust one.
  const allocateHandoff = (prefix, make, parts) =>
    Effect.sync(() => {
      events += 1;
      return make(`${prefix}:${[...parts, `v4-${events}`].map(encodeURIComponent).join(":")}`);
    });
  const allocateIds = {
    event: () => allocate,
    contextHandoff: (input) =>
      allocateHandoff("context-handoff", C.ContextHandoffId.make, [
        "thread",
        input.threadId,
        "from-provider-instance",
        input.fromProviderInstanceId,
        "to-provider-instance",
        input.toProviderInstanceId,
      ]),
    contextTransfer: (input) =>
      allocateHandoff("context-transfer", C.ContextTransferId.make, [
        "type",
        input.type,
        "source-thread",
        input.sourceThreadId,
        "target-thread",
        input.targetThreadId,
      ]),
  };
  const historyTypes = [
    "user_message",
    "assistant_message",
    "command_execution",
    "dynamic_tool",
    "web_search",
    "error",
    "run_interrupt_result",
    "file_change",
    "proposed_plan",
  ];
  const historyOf = (runIds) =>
    records.turnItems
      .filter(
        (item) =>
          historyTypes.includes(item.type) && (runIds === undefined || runIds.includes(item.runId)),
      )
      .toSorted((a, b) => a.ordinal - b.ordinal || (a.id < b.id ? -1 : 1));
  const has = (wanted, value) => wanted === undefined || wanted.includes(value);
  const layers = {
    launches: {
      finish: () => Effect.void,
    },
    eventSink: {
      write: (input) =>
        Effect.sync(() => {
          writes.push({ expected: null, events: input.events.map(asEvent), committed: true });
          for (const event of input.events) upsert(records[LIST_OF_EVENT[event.type]], event.payload);
          return [];
        }),
      writeIfRunCurrent: (input) =>
        Effect.sync(() => {
          const current = theRun();
          const committed =
            current?.status === input.expectedStatus &&
            current.activeAttemptId === input.activeAttemptId;
          // Upstream also writes nothing, to see whether the run is current.
          if (input.events.length > 0)
            writes.push({ expected: input.expectedStatus, events: input.events.map(asEvent), committed });
          if (committed)
            for (const event of input.events) upsert(records[LIST_OF_EVENT[event.type]], event.payload);
          return { committed, storedEvents: [] };
        }),
    },
    idAllocator: { derive: IdAllocator.derive, allocate: allocateIds },
    config: { baseDir: "/nonexistent", worktreesDir: "/nonexistent/worktrees" },
    settings: {
      getSettings: Effect.succeed({
        backgroundCompactionEnabled: scenario.backgroundCompaction ?? true,
      }),
    },
    gitWorkflow: { repositoryRoot: () => Effect.succeed(null) },
    projectService: {},
    projects: {
      get: () =>
        Effect.succeed(
          Option.some({ id: records.thread.projectId, workspaceRoot: "/work/project", trackedFolders: [] }),
        ),
    },
    setupScripts: {},
    providerAuth: {
      tryHandlePromptCommand: ({ instanceId, text, hasAttachments, sentByPerson }) => {
        // Every other command asks as well; only these scenarios are about it.
        if (scenario.signOut === undefined) return Effect.succeed(false);
        call("promptCommand", { instanceId, text, hasAttachments, sentByPerson });
        return typeof scenario.signOut === "string"
          ? Effect.fail({ detail: scenario.signOut })
          : Effect.succeed(scenario.signOut);
      },
    },
    projectionStore: {
      getTurnStartContext: () =>
        Effect.sync(() => ({
          ...Object.fromEntries(Object.entries(records).map(([k, v]) => [k, Array.isArray(v) ? [...v] : v])),
          omittedCompletedRuns: false,
          hasConversation: scenario.hasConversation ?? false,
          routableSubagents: scenario.routableSubagents ?? [],
        })),
      getRun: () => Effect.sync(theRun),
      getThread: () => Effect.sync(() => records.thread),
      getTurnItem: ({ itemId }) =>
        Effect.sync(() => records.turnItems.find((item) => item.id === itemId) ?? null),
      getNodeErrorItems: (_, runId, nodeId) =>
        Effect.sync(() =>
          records.turnItems.filter(
            (item) => item.type === "error" && item.runId === runId && item.nodeId === nodeId,
          ),
        ),
      getInheritedBackgroundTurnItems: () => Effect.succeed([]),
      getTurnStartHistory: (_, runIds) => Effect.sync(() => historyOf(runIds)),
      sumTurnStartHistory: (_, cost) =>
        Effect.sync(() => historyOf().reduce((sum, item) => sum + cost(item), 0)),
      getForkSourceRunIds: (id) => Effect.succeed(scenario.forkRuns?.[id] ?? []),
      getHandoffItems: (id, runIds) =>
        Effect.sync(() =>
          recordsOf(id)
            .turnItems.filter((item) => has(runIds, item.runId))
            .toSorted((a, b) => a.ordinal - b.ordinal || (a.id < b.id ? -1 : 1)),
        ),
      getThreadRecords: (id, fields, filter = {}) =>
        Effect.sync(() => {
          const from = recordsOf(id);
          const picked = Object.fromEntries(fields.map((field) => [field, [...from[field]]]));
          if (picked.messages)
            picked.messages = picked.messages.filter((row) => has(filter.messageIds, row.id));
          if (picked.checkpoints)
            picked.checkpoints = picked.checkpoints.filter((row) => has(filter.checkpointIds, row.id));
          if (picked.subagents)
            picked.subagents = picked.subagents.filter(
              (row) => has(filter.subagentRunIds, row.runId) && has(filter.subagentStatuses, row.status),
            );
          if (picked.turnItems)
            picked.turnItems = picked.turnItems.filter(
              (row) =>
                has(filter.turnItemRunIds, row.runId) &&
                has(filter.turnItemTypes, row.type) &&
                has(filter.turnItemStatuses, row.status),
            );
          return { thread: from.thread, ...picked };
        }),
    },
    sessions: {
      open: (input) => {
        call("open", {
          providerSessionId: input.providerSessionId,
          model: input.modelSelection.model,
          cwd: input.runtimePolicy.cwd,
          allowPromptSuggestions: input.initialTurnAllowsPromptSuggestions,
          resumeFrom: input.resumeFromSession?.id ?? null,
          initialNativeThreadId: input.initialNativeThreadId ?? null,
          itemIdentityV2: input.initialProviderItemIdentityVersion === 2,
        });
        if (agent.open === "workspace-missing")
          return Effect.fail(
            new ProviderWorkspaceMissingError({ threadId, cwd: "/work/project" }),
          );
        if (agent.open !== undefined)
          return Effect.fail(
            new Sessions.ProviderSessionOpenError({
              instanceId: session.instanceId,
              providerSessionId: input.providerSessionId,
              cause: failure(agent.open, ids),
            }),
          );
        // The run can be stopped while the session opens.
        if (scenario.stoppedWhileOpening)
          upsert(records.runs, { ...theRun(), status: "cancelled" });
        return Effect.succeed(session);
      },
      get: () => Effect.succeed(scenario.live ? Option.some(session) : Option.none()),
      isLive: () => Effect.succeed(scenario.live ?? false),
      forgetLoadedProviderThread: (input) =>
        Effect.sync(() => call("forgetLoaded", { providerThread: asThread(input.providerThread) })),
      holdForTurnStart: (_, effect) => effect,
    },
    runExecution: {
      forkBaseline: (input) =>
        Effect.sync(() => {
          // RunExecutionService.ts:1219; talia's start knows this itself.
          if (input.appThread.lineage.sideChat === true) return Effect.void;
          call("forkBaseline", {
            ordinalWithinScope: Math.max(0, input.run.ordinal - 1),
            sourceOrdinalWithinScope: input.sourceOrdinalWithinScope ?? null,
          });
          return Effect.void;
        }),
      startRootRun: (input) =>
        Effect.gen(function* () {
          rootRun = {
            commandId: input.commandId,
            providerSessionId: input.providerSessionId,
            run: encode(C.OrchestrationV2Run, input.run),
            rootNode: encode(C.OrchestrationV2ExecutionNode, input.rootNode),
            attempt: encode(C.OrchestrationV2RunAttempt, input.attempt),
            providerThread: asThread(input.providerThread),
            checkpointScopeId: input.checkpointScope.id,
            providerTurnOrdinal: input.providerTurnOrdinal,
            nativeThreadHasTurns: input.nativeThreadHasTurns ?? null,
            resume: input.resume,
            relatedThreadIds: input.relatedThreadIds,
            relatedProviderThreadIds: input.relatedProviderThreadIds,
            message: JSON.parse(JSON.stringify(input.message)),
            model: input.modelSelection.model,
            shouldStart: yield* input.shouldStartProviderTurn(),
            shouldFinalize: yield* input.shouldFinalizeRun(),
          };
          // What RunExecutionService does with the session (2640-2714).
          const turnInput = {
            appThread: input.appThread,
            threadId,
            runId,
            runOrdinal: input.run.ordinal,
            providerTurnOrdinal: input.providerTurnOrdinal,
            nativeThreadHasTurns: input.nativeThreadHasTurns,
            ...(input.run.restartContinuationOfRunId === undefined
              ? {}
              : { restartContinuationOfRunId: input.run.restartContinuationOfRunId }),
            attemptId: input.attemptId,
            rootNodeId: input.rootNode.id,
            providerThread: input.providerThread,
            message: input.message,
            modelSelection: input.modelSelection,
            runtimePolicy: input.runtimePolicy,
          };
          const { message, ...resumeInput } = turnInput;
          const sent = yield* Effect.result(
            input.resume
              ? input.session.resumeTurn({ ...resumeInput, messageId: message.messageId })
              : message.attachments.length === 0 && message.text.trim().toLowerCase() === "/compact"
                ? input.session.compactThread(turnInput)
                : input.session.startTurn(turnInput),
          );
          if (scenario.dropsPrompt)
            rootRun.dropped = (yield* input.loadDroppedInlineHandoffs()).map((handoff) =>
              encode(C.OrchestrationV2ContextHandoff, handoff),
            );
          if (sent._tag === "Success") return;
          const recovered = yield* Effect.result(
            input.recoverLostNativeSession(turnInput, sent.failure),
          );
          rootRun.recovered =
            recovered._tag === "Failure" ? "failed" : asThread(recovered.success);
        }),
    },
    policy: {
      resolve: ({ thread }) =>
        scenario.aboveCeiling
          ? Effect.fail(
              new RuntimePolicy.RuntimePolicyAboveCeilingError({
                threadId,
                runtimeMode: "full-access",
                maxRuntimeMode: "approval-required",
                organization: "Example",
              }),
            )
          : Effect.succeed({
              runtimeMode: thread.runtimeMode,
              interactionMode: thread.interactionMode,
              cwd: "/work/project",
            }),
    },
    positions: {
      allocate: ({ runOrdinal, placement }) =>
        placement === "run_start"
          ? Effect.succeed(runOrdinal * 1_000_000)
          : Effect.die(new Error("only the first place of a run is asked for")),
    },
    compactions: {
      ready: (id) => Effect.sync(() => (copyHeld && id === providerThread.id ? readyCopy : undefined)),
      take: () => Effect.sync(() => copyHeld),
      release: () =>
        Effect.sync(() => {
          const held = copyHeld;
          copyHeld = false;
          return held;
        }),
    },
    taskFolders: { find: () => Effect.succeed(null) },
    worktreeRestore: {
      markSetupPending: () => Effect.void,
      pendingSetup: () => Effect.succeed(undefined),
    },
  };
  const fakes = Layer.mergeAll(
    ...Object.entries(services).map(([name, tag]) =>
      Layer.succeed(tag, name === "idAllocator" ? layers[name] : fake(name, layers[name])),
    ),
  );
  const layer = Start.layer.pipe(
    Layer.provide(Handoffs.layer),
    Layer.provide(fakes),
    Layer.provide(NodeServices.layer),
    Layer.provideMerge(TestClock.layer()),
  );
  const result = await Effect.runPromise(
    Effect.gen(function* () {
      yield* TestClock.setTime(DateTime.toEpochMillis(DateTime.makeUnsafe(scenario.now)));
      const service = yield* Start.ProviderTurnStartServiceV2;
      if (scenario.fail !== undefined)
        return yield* Effect.result(service.failStartingRun({ threadId, runId, ...scenario.fail }));
      return yield* Effect.result(
        service.start({ threadId, runId, willRetry: scenario.willRetry ?? false }),
      );
    }).pipe(Effect.scoped, Effect.provide(layer)),
  );
  if (result._tag === "Failure" && !scenario.fails) throw result.failure;
  return { stored, others, upstream: { calls, writes, rootRun, failed: result._tag === "Failure" } };
}
