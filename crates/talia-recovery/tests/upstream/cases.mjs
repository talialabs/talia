// The states a server can stop in. The steps are explained in generate.mjs.
const one = "thread:one";
const two = "thread:two";
const model = { instanceId: "claudeAgent", model: "claude-opus-5-5" };
const claude = (nativeId) => ({ driver: "claudeAgent", nativeId, strength: "strong" });

const create = (threadId = one) => ({
  dispatch: {
    type: "thread.create",
    commandId: `command:create:${threadId}`,
    threadId,
    projectId: "project:one",
    title: "One",
    modelSelection: model,
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    createdBy: "user",
    creationSource: "web",
  },
});
const send = (n, more = {}) => ({
  type: "message.dispatch",
  commandId: `command:message:${n}`,
  threadId: one,
  messageId: `message:${n}`,
  text: `Message ${n}`,
  attachments: [],
  dispatchMode: { type: "start_immediately" },
  createdBy: "user",
  creationSource: "web",
  ...more,
});
const message = (n, more) => ({ dispatch: send(n, more) });
const queued = (n, more = {}) =>
  message(n, { dispatchMode: { type: "queue_after_active" }, ...more });
const fromAgent = { createdBy: "agent", creationSource: "mcp" };
const notification = {
  notification: {
    source: { kind: "monitor", taskId: "task:watch" },
    outcome: "updated",
    summary: "The build is green",
    detail: "The build is green",
  },
  createdBy: "agent",
  creationSource: "provider",
};
const emit = (name, ...args) => ({ emit: [name, one, ...args] });
const work = { work: true };
const wait = { advance: 1000 };
const patch = (...args) => ({ patch: [one, ...args] });

const time = "1970-01-01T00:00:01.000Z";
/** Events with full records of the latest run of thread:one. */
const records = (build) => ({
  events: (t) => {
    const run = t.runs.at(-1);
    const turn = t.providerTurns.at(-1);
    const scope = {
      threadId: one,
      runId: run.id,
      nodeId: run.rootNodeId,
      providerThreadId: run.providerThreadId,
      providerTurnId: turn?.id ?? null,
    };
    const event = (type, payload) => ({ type, threadId: one, runId: run.id, payload });
    let ordinal = 50;
    return build({
      t,
      run,
      event,
      item: (id, type, more) =>
        event("turn-item.updated", {
          id: `item:${id}`,
          ...scope,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: (ordinal += 1),
          status: "running",
          title: null,
          startedAt: time,
          completedAt: null,
          updatedAt: time,
          type,
          ...more,
        }),
      node: (id, kind, more) =>
        event("node.updated", {
          id: `node:${id}`,
          threadId: one,
          runId: run.id,
          parentNodeId: run.rootNodeId,
          rootNodeId: run.rootNodeId,
          kind,
          status: "running",
          countsForRun: false,
          providerThreadId: run.providerThreadId,
          providerTurnId: turn?.id ?? null,
          nativeItemRef: null,
          runtimeRequestId: null,
          checkpointScopeId: null,
          startedAt: time,
          completedAt: null,
          ...more,
        }),
      request: (id, kind, more) =>
        event("runtime-request.updated", {
          id: `request:${id}`,
          nodeId: `node:${id}`,
          providerTurnId: turn?.id ?? null,
          nativeRequestRef: claude(`native:${id}`),
          kind,
          status: "pending",
          responseCapability: { type: "live", providerSessionId: t.providerSessions.at(-1)?.id },
          createdAt: time,
          resolvedAt: null,
          ...more,
        }),
      message: (id, more) =>
        event("message.updated", {
          createdBy: "agent",
          creationSource: "provider",
          id: `message:${id}`,
          threadId: one,
          runId: run.id,
          nodeId: run.rootNodeId,
          role: "assistant",
          text: "And th",
          attachments: [],
          streaming: true,
          createdAt: time,
          updatedAt: time,
          ...more,
        }),
      subagent: (id, more) =>
        event("subagent.updated", {
          id: `node:${id}`,
          threadId: one,
          runId: run.id,
          parentNodeId: run.rootNodeId,
          origin: "provider_native",
          createdBy: "agent",
          driver: "claudeAgent",
          providerInstanceId: "claudeAgent",
          providerThreadId: null,
          childThreadId: null,
          nativeTaskRef: claude(`task:${id}`),
          prompt: `Look into ${id}`,
          title: null,
          model: null,
          status: "running",
          result: null,
          startedAt: time,
          completedAt: null,
          updatedAt: time,
          ...more,
        }),
      subagentItem: (id, more) => ({
        subagentId: `node:${id}`,
        origin: "provider_native",
        driver: "claudeAgent",
        providerInstanceId: "claudeAgent",
        childThreadId: null,
        prompt: `Look into ${id}`,
        result: null,
        nativeItemRef: claude(`task:${id}`),
        ...more,
      }),
    });
  },
});
/** Rows of the outbox, as a worker of the dead process left them. */
const effects = (build) => ({
  sql: (t) =>
    build(t.runs.at(-1), t)
      .map(({ id, command = "command:given", request, status = "pending", attempts = 0, at }) => {
        const text = (value) => (value === null ? "NULL" : `'${value}'`);
        const row = {
          effect_id: id,
          command_id: command,
          thread_id: one,
          effect_type: request.type,
          payload_json: JSON.stringify(request),
          status,
          attempt_count: attempts,
          available_at: at ?? time,
          lease_owner: status === "running" ? "worker:dead" : null,
          lease_expires_at: status === "running" ? "1970-01-01T00:01:00.000Z" : null,
          created_at: at ?? time,
          updated_at: at ?? time,
        };
        const values = Object.values(row).map((v) => (typeof v === "number" ? v : text(v)));
        return `(${values.join(", ")})`;
      })
      .reduce(
        (sql, row, index) => sql + (index === 0 ? "" : ", ") + row,
        "INSERT INTO orchestration_v2_effect_outbox (effect_id, command_id, thread_id, " +
          "effect_type, payload_json, status, attempt_count, available_at, lease_owner, " +
          "lease_expires_at, created_at, updated_at) VALUES ",
      ),
});

/** The agent works on the first message. */
const running = [create(), message(1), work, emit("turnRunning"), wait];
/** With an answer, half of another one, and a command. */
const busy = [
  ...running,
  emit("assistantMessage", "Looking."),
  emit("commandItem", { id: "item:command", command: "sleep 100" }),
  records(({ item, message, node }) => [
    message("partial"),
    item("partial", "assistant_message", {
      messageId: "message:partial",
      text: "And th",
      streaming: true,
    }),
    item("thought", "reasoning", { text: "Hm", streaming: true }),
    node("tool", "tool_call"),
    item("tool", "dynamic_tool", { nodeId: "node:tool", toolName: "Search", input: { q: "x" } }),
    item("link", "link_request", {
      status: "waiting",
      linkStatus: "pending",
      reason: "To work there",
    }),
  ]),
  wait,
];
const done = [...running, emit("assistantMessage", "Done."), emit("turnCompleted"), work, wait];

const ask = (more = {}) =>
  records(({ item, node, request }) => [
    node("ask", "approval_request", {
      status: "waiting",
      runtimeRequestId: "request:ask",
    }),
    request("ask", "command"),
    item("ask", "approval_request", {
      nodeId: "node:ask",
      status: "waiting",
      requestId: "request:ask",
      requestKind: "command",
      prompt: "rm -rf build",
      ...more,
    }),
  ]);
const questions = [
  {
    id: "which",
    header: "Which",
    question: "Which one?",
    options: [{ label: "This", description: "The first" }],
  },
];
const question = (id, capability, more = {}) =>
  records(({ item, node, request }) => [
    node(id, "user_input_request", { status: "waiting", runtimeRequestId: `request:${id}` }),
    request(id, "user_input", capability),
    item(id, "user_input_request", {
      nodeId: `node:${id}`,
      status: "waiting",
      requestId: `request:${id}`,
      questions,
      ...more,
    }),
  ]);
const live = {};
const byMessage = { responseCapability: { type: "message" } };

/** Work a finished turn left in the background. */
const background = [
  ...done,
  records(({ t, item, node, event }) => [
    node("dev", "tool_call"),
    item("dev", "command_execution", {
      nodeId: "node:dev",
      input: "pnpm   dev",
      nativeItemRef: claude("shell:dev"),
    }),
    item("tests", "command_execution", {
      input: "x".repeat(200),
      nativeItemRef: claude("tool:tests"),
    }),
    item("watch", "command_execution", { input: "tail -f log", monitor: true }),
    item("tool", "dynamic_tool", { toolName: "Watch", input: { persistent: true } }),
    event("provider-thread.updated", {
      ...t.providerThreads[0],
      pendingBackgroundTasks: [
        { taskId: "shell:dev", kind: "command" },
        { taskId: "bg:tests", nativeItemId: "tool:tests", kind: "command", awaited: true },
        { taskId: "bg:deploy", kind: "monitor", description: "the deploy", awaited: true },
        { taskId: "bg:nested", kind: "command", parentTaskId: "agent:1", description: "a build" },
        { taskId: "bg:again", kind: "command", parentTaskId: "agent:1" },
        { taskId: "bg:plain", kind: "background_task" },
      ],
    }),
  ]),
  wait,
];
/** Subagents of a running turn: the agent's own, one the server started, an idle one. */
const subagents = (more = []) => [
  ...running,
  emit("nativeChild", { child: "thread:child", status: "running", nativeTaskId: "task:child" }),
  records(({ t, item, node, subagent, subagentItem }) => [
    node("scout", "subagent"),
    subagent("scout"),
    item("scout", "subagent", { nodeId: "node:scout", ...subagentItem("scout") }),
    node("parked", "subagent", { status: "completed", completedAt: time }),
    subagent("parked", { status: "idle", parked: true, completedAt: time }),
    ...["waited", "loose"].flatMap((id) => {
      const own = { origin: "app_owned", childThreadId: two, nativeTaskRef: null };
      return [
        node(id, "subagent"),
        subagent(id, {
          ...own,
          ...(id === "waited" ? { completionWake: "settled_only" } : { runId: t.runs[0].id }),
        }),
        item(id, "subagent", {
          nodeId: `node:${id}`,
          ...subagentItem(id, { origin: "app_owned", childThreadId: two, nativeItemRef: null }),
        }),
      ];
    }),
  ]),
  // A question of the agent's own subagent cannot be answered by a message.
  {
    events: (t) => {
      const scope = { threadId: "thread:child" };
      const nodeId = "node:native:thread:child:root";
      return [
        {
          type: "runtime-request.updated",
          ...scope,
          payload: {
            id: "request:child",
            nodeId,
            providerTurnId: null,
            nativeRequestRef: null,
            kind: "user_input",
            status: "pending",
            responseCapability: { type: "live", providerSessionId: t.providerSessions[0].id },
            createdAt: time,
            resolvedAt: null,
          },
        },
        {
          type: "turn-item.updated",
          ...scope,
          payload: {
            id: "item:child",
            ...scope,
            runId: null,
            nodeId,
            providerThreadId: null,
            providerTurnId: null,
            nativeItemRef: null,
            parentItemId: null,
            ordinal: 1,
            status: "waiting",
            title: null,
            startedAt: time,
            completedAt: null,
            updatedAt: time,
            type: "user_input_request",
            requestId: "request:child",
            questions,
          },
        },
      ];
    },
  },
  ...more,
  wait,
];
/** thread:two works for thread:one and was not given its prompt yet. */
const delegated = (more = []) => [
  ...running,
  {
    events: (t) => [
      {
        type: "thread.created",
        threadId: two,
        payload: {
          ...t.thread,
          id: two,
          createdBy: "agent",
          creationSource: "mcp",
          activeProviderThreadId: null,
          lineage: { parentThreadId: one, relationshipToParent: "subagent", rootThreadId: one },
          forkedFrom: { type: "node", nodeId: "node:task" },
        },
      },
    ],
  },
  records(({ item, node, subagent, subagentItem }) => {
    const own = { origin: "app_owned", childThreadId: two, nativeTaskRef: null };
    return [
      node("task", "subagent"),
      subagent("task", own),
      item("task", "subagent", {
        nodeId: "node:task",
        ...subagentItem("task", { origin: "app_owned", childThreadId: two, nativeItemRef: null }),
      }),
    ];
  }),
  message("task", { threadId: two, ...fromAgent }),
  ...more,
  wait,
];

/** The first message, not sent to the agent yet. */
const unstarted = (more) => [create(), message(1, more), wait];
const noContinue = { continueThreadsAfterServerUpdate: false };
// The first message of a new thread, while its workspace is being prepared.
const preparing = [
  create(),
  message(1, {
    dispatchMode: { type: "defer_start", workspaceStrategy: { type: "root" } },
  }),
  wait,
];

/** Kills the server there; `orderly` cases stop it as a signal does. */
const killed = {
  "killed-preparing": { prepare: preparing },
  "killed-running": { prepare: busy },
  "killed-running-no-continue": { settings: noContinue, prepare: busy },
  "killed-running-project-off": {
    settings: { projectSettingsOverrides: { "project:one": noContinue } },
    prepare: busy,
  },
  "killed-running-project-on": {
    settings: {
      ...noContinue,
      projectSettingsOverrides: {
        "project:one": { continueThreadsAfterServerUpdate: true },
      },
    },
    prepare: busy,
  },
  // The turn that carried on after a restart is cut as well.
  "killed-continuation": {
    prepare: [
      ...done,
      message(2),
      work,
      emit("turnRunning"),
      {
        patch: (t) => [
          one,
          "runs",
          1,
          "run.updated",
          { restartContinuationOfRunId: t.runs[0].id },
        ],
      },
      effects((_, t) => [
        {
          id: `effect:restart-continuation:${t.runs[0].id}`,
          request: {
            type: "provider-runtime.continue",
            sourceRunId: t.runs[0].id,
            processLossCount: 2,
          },
          status: "succeeded",
          attempts: 1,
        },
      ]),
      wait,
    ],
  },
  "killed-snoozed": {
    prepare: [...busy, patch("thread", "", "thread.snoozed", { snoozedUntil: "1970-01-02T00:00:00.000Z" })],
  },
  // Stop was pressed, and the agent had no time to act on it.
  "killed-stopping": {
    prepare: [
      ...busy,
      { dispatch: (t) => ({ type: "run.interrupt", commandId: "command:stop", threadId: one, runId: t.runs[0].id }) },
      wait,
    ],
  },

  "killed-approval": { prepare: [...busy, ask(), wait] },
  "killed-question": { prepare: [...running, question("live", live), wait] },
  "killed-question-by-message": {
    prepare: [...running, question("message", byMessage, { responseMode: "message" }), wait],
  },
  // Neither has a card the user could answer on.
  "killed-question-without-card": {
    prepare: [
      ...running,
      records(({ node, request }) => [
        node("live", "user_input_request", { status: "waiting" }),
        request("live", "user_input"),
        node("message", "user_input_request", { status: "waiting" }),
        request("message", "user_input", byMessage),
      ]),
      wait,
    ],
  },
  "killed-secret": {
    prepare: [
      ...running,
      records(({ item }) => [
        item("secret", "secret_request", {
          status: "waiting",
          label: "Token",
          reason: "To deploy",
          secretStatus: "pending",
        }),
      ]),
      wait,
    ],
  },
  // A question that outlived its turn.
  "killed-question-after-turn": {
    prepare: [...done, question("late", live), wait],
  },

  "killed-queue": { prepare: [...busy, queued(2), queued(3), wait] },
  "killed-queue-mixed": {
    prepare: [...busy, queued(2), queued(3, fromAgent), queued(4, notification), wait],
  },
  "killed-queue-held": {
    prepare: [...busy, queued(2), wait, patch("runs", -1, "run.updated", { queueHeld: true })],
  },
  "killed-unread-steer": {
    prepare: [
      ...busy,
      {
        dispatch: (t) =>
          send(2, { dispatchMode: { type: "steer_active", targetRunId: t.runs[0].id } }),
      },
      wait,
    ],
  },

  "killed-unstarted": { prepare: unstarted() },
  // The agent was given the prompt and never said that it has it.
  "killed-unaccepted": { prepare: [create(), message(1), work, wait] },
  "killed-unaccepted-no-continue": {
    settings: noContinue,
    prepare: [create(), message(1), work, wait],
  },
  "killed-unstarted-from-agent": { prepare: unstarted(fromAgent) },
  "killed-unstarted-scheduled": { prepare: unstarted({ scheduledTaskId: "task:nightly" }) },
  "killed-unstarted-crash-loop": {
    prepare: [
      ...unstarted(fromAgent),
      effects((run) =>
        [1, 2, 3].map((n) => ({
          id: `effect:restart-resend:${run.id}:${n}`,
          command: `command:restart-resend:${run.id}`,
          request: { type: "provider-turn.start", runId: run.id },
          status: "cancelled",
          attempts: 1,
        })),
      ),
    ],
  },
  "killed-second-unstarted": { prepare: [...done, message(2), queued(3), queued(4), wait] },
  // The usage limit ended, and the message that carries on was not sent yet.
  "killed-limit-resume": {
    prepare: [
      ...done,
      message(2, { createdBy: "agent", creationSource: "server" }),
      {
        patch: (t) => [
          one,
          "runs",
          1,
          "run.updated",
          { usageLimitContinuationOfRunId: t.runs[0].id },
        ],
      },
      {
        patch: (t) => [
          one,
          "thread",
          "",
          "thread.metadata-updated",
          { limitRecovery: { runId: t.runs[0].id, resetAt: time, autoResume: true } },
        ],
      },
      wait,
    ],
  },

  "killed-effects": {
    prepare: [
      ...busy,
      effects((run, t) => {
        const agent = {
          providerSessionId: t.providerSessions[0].id,
          providerThreadId: run.providerThreadId,
          providerTurnId: t.providerTurns[0].id,
        };
        return [
          { id: "effect:interrupt", request: { type: "provider-turn.interrupt", ...agent } },
          {
            id: "effect:steer",
            request: { type: "provider-turn.steer", ...agent, messageId: "message:1" },
            status: "running",
            attempts: 1,
          },
          {
            id: "effect:detach",
            request: {
              type: "provider-session.detach",
              providerSessionId: agent.providerSessionId,
            },
            status: "running",
            attempts: 1,
          },
          { id: "effect:terminal", request: { type: "terminal.cleanup" } },
        ];
      }),
      wait,
    ],
  },
  // Nothing of the thread is open but an effect for the dead agent.
  "killed-effect-only": {
    prepare: [
      create(),
      effects(() => [
        {
          id: "effect:title",
          request: { type: "provider-session.apply-thread-title", title: "Two" },
          status: "running",
          attempts: 1,
        },
      ]),
      wait,
    ],
  },
  "killed-waiting-capture": {
    prepare: [
      ...done,
      patch("runs", 0, "run.updated", { status: "waiting", completedAt: null }),
      effects((run, t) => [
        {
          id: `effect:capture:${run.id}`,
          command: `command:effect:checkpoint.capture:${run.id}`,
          request: {
            type: "checkpoint.capture",
            runId: run.id,
            scopeId: t.checkpointScopes[0].id,
          },
          status: "running",
          attempts: 1,
        },
      ]),
      wait,
    ],
  },
  "killed-waiting": {
    prepare: [...background, patch("runs", 0, "run.updated", { status: "waiting", completedAt: null })],
  },

  "killed-idle": { prepare: done },
  "killed-background": { prepare: background },
  "killed-background-twice": {
    prepare: [
      ...background,
      {
        events: (t) => [
          {
            type: "run.background-work-cancelled",
            threadId: one,
            runId: t.runs[0].id,
            payload: {
              runId: t.runs[0].id,
              restartCancelledBackgroundWork: [
                { kind: "shell", label: "pnpm dev", id: "item:dev" },
                { kind: "task", label: "an older one" },
              ],
            },
          },
        ],
      },
    ],
  },
  "killed-session-error": {
    prepare: [
      ...done,
      patch("providerSessions", 0, "provider-session.updated", {
        status: "error",
        lastError: "It broke",
        extensionStatuses: [{ key: "mcp", text: "2 servers" }],
      }),
    ],
  },
  // The session belongs to thread:one, and thread:two works on it as well.
  "killed-shared-session": {
    send: [one, two],
    prepare: [
      ...busy,
      create(two),
      message("two", { threadId: two }),
      work,
      { emit: ["turnRunning", two] },
      {
        events: (t) => [
          {
            type: "provider-session.attached",
            threadId: two,
            payload: t.providerSessions[0],
          },
        ],
      },
      wait,
    ],
  },
  "killed-subagents": { prepare: [create(two), ...subagents()] },
  "killed-delegated": { send: [one, two], prepare: delegated() },
  "killed-delegated-stopped": {
    send: [one, two],
    prepare: delegated([
      records(({ item }) => [
        item("stop", "run_interrupt_request", {
          status: "completed",
          completedAt: time,
          message: "Stop",
        }),
      ]),
    ]),
  },
  // An agent whose subagents have conversations of their own. An older server
  // noted the first one under another id.
  "killed-subagent-conversations": {
    prepare: [
      ...done,
      records(({ t, event, item, subagentItem }) => [
        ...["child-1", "child-2"].flatMap((id) => [
          event("provider-thread.updated", {
            ...t.providerThreads[0],
            id: `provider-thread:${id}`,
            driver: "codex",
            ownerNodeId: t.runs[0].rootNodeId,
            nativeThreadRef: { driver: "codex", nativeId: id, strength: "strong" },
            status: "active",
          }),
          item(id, "subagent", {
            ...subagentItem(id),
            driver: "codex",
            providerThreadId: `provider-thread:${id}`,
            nativeItemRef: { driver: "codex", nativeId: `call:${id}`, strength: "strong" },
          }),
        ]),
        event("run.background-work-cancelled", {
          runId: t.runs[0].id,
          restartCancelledBackgroundWork: [
            {
              kind: "subagent",
              label: "the first",
              id: "turn-item:provider:codex:native-item:call%3Achild-1",
            },
          ],
        }),
      ]),
      wait,
    ],
  },
  "killed-detached-session": {
    prepare: [
      ...done,
      {
        events: (t) => [
          {
            type: "provider-session.detached",
            threadId: one,
            payload: { providerSessionId: t.providerSessions[0].id, detachedAt: time },
          },
        ],
      },
      wait,
    ],
  },
  "killed-subagents-after-turn": {
    prepare: [
      create(two),
      ...subagents([emit("turnCompleted", { childTurnsContinue: true }), work]),
    ],
  },
};

const orderly = {
  "orderly-preparing": { prepare: preparing },
  "orderly-running": { prepare: busy },
  "orderly-running-no-continue": { settings: noContinue, prepare: busy },
  "orderly-approval": { prepare: [...busy, ask(), wait] },
  "orderly-question": { prepare: [...running, question("live", live), wait] },
  "orderly-queue": { prepare: [...busy, queued(2), queued(3), wait] },
  "orderly-unstarted": { prepare: unstarted() },
  "orderly-unstarted-late": { prepare: unstarted(), downtime: 6 * 60_000 },
  "orderly-idle": { prepare: done },
  "orderly-background": { prepare: background },
  "orderly-subagents": { prepare: [create(two), ...subagents()] },
};

const named = (cases, stop) =>
  Object.entries(cases).map(([name, testCase]) => ({ name, stop, ...testCase }));
export default [...named(orderly, "orderly"), ...named(killed, "kill")];
