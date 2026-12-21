// The threads the fixtures are made from: one or more per state the sidebar
// shows. Everything here is made up.
import { DateTime, load } from "./lib.mjs";

const F = await load("testkit/PersistenceFixtures.ts");

export const at = (minute) =>
  DateTime.makeUnsafe(new Date(Date.UTC(2026, 0, 2, 0, minute)).toISOString());

const PROJECT = "project:one";
let eventNumber = 0;
const eid = () => `event:${++eventNumber}`;

const event = (type, threadId, payload, more = {}) => ({
  id: eid(),
  type,
  threadId,
  occurredAt: more.occurredAt ?? at(60),
  payload,
  ...more,
});

export const thread = (id, minute, overrides = {}) =>
  F.makeThread(id, at(minute), {
    projectId: PROJECT,
    title: `Thread ${id}`,
    lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: id },
    ...overrides,
  });

export const created = (value) => F.threadCreatedEvent(eid(), value);
export const changed = (type, value, minute) =>
  event(type, value.id, { ...value, updatedAt: at(minute) }, { occurredAt: at(minute) });

export const run = (threadId, n, minute, overrides = {}) =>
  F.makeRun(threadId, `run:${threadId}:${n}`, at(minute), {
    ordinal: n,
    userMessageId: `message:${threadId}:${n}`,
    ...overrides,
  });
export const runCreated = (value) => F.runEvent(eid(), "run.created", value);
export const runUpdated = (value, minute) =>
  F.runEvent(eid(), "run.updated", value, at(minute));

const base = (threadId, id, type, ordinal, minute, overrides) => {
  const status = overrides.status ?? "completed";
  return {
    id: `item:${threadId}:${id}`,
    type,
    threadId,
    runId: null,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal,
    status,
    title: null,
    startedAt: at(minute),
    completedAt: status === "running" || status === "waiting" ? null : at(minute),
    updatedAt: at(minute),
    ...overrides,
  };
};

export const item = (threadId, id, type, ordinal, minute, overrides = {}) =>
  F.turnItemUpdatedEvent(eid(), base(threadId, id, type, ordinal, minute, overrides));

export const userMessageItem = (threadId, n, ordinal, minute, text, overrides = {}) =>
  item(threadId, `user:${n}`, "user_message", ordinal, minute, {
    createdBy: "user",
    creationSource: "web",
    messageId: `message:${threadId}:${n}`,
    inputIntent: "turn_start",
    text,
    attachments: [],
    ...overrides,
  });

export const userMessage = (threadId, n, minute, text, overrides = {}) =>
  F.messageUpdatedEvent(
    eid(),
    F.makeMessage(threadId, `message:${threadId}:${n}`, at(minute), {
      role: "user",
      text,
      ...overrides,
    }),
  );

export const assistantMessage = (threadId, n, minute, text, overrides = {}) =>
  F.messageUpdatedEvent(
    eid(),
    F.makeMessage(threadId, `message:${threadId}:a${n}`, at(minute), {
      role: "assistant",
      text,
      ...overrides,
    }),
  );

export const node = (threadId, id, minute, overrides = {}) =>
  F.nodeUpdatedEvent(eid(), F.makeNode(threadId, `node:${threadId}:${id}`, at(minute), overrides));

export const providerThread = (threadId, n, minute, overrides = {}) =>
  F.providerThreadUpdatedEvent(
    eid(),
    F.makeProviderThread(threadId, `provider-thread:${threadId}:${n}`, at(minute), overrides),
  );

export const session = (threadId, id, minute, overrides = {}) =>
  event(
    "provider-session.attached",
    threadId,
    F.makeProviderSession(`session:${id}`, at(minute), { cwd: "/work", ...overrides }),
    { driver: "codex", providerInstanceId: "codex", occurredAt: at(minute) },
  );

export const request = (threadId, id, minute, overrides = {}) =>
  event(
    "runtime-request.updated",
    threadId,
    {
      id: `request:${threadId}:${id}`,
      nodeId: `node:${threadId}:request`,
      providerTurnId: null,
      nativeRequestRef: null,
      kind: "user_input",
      status: "pending",
      responseCapability: { type: "live", providerSessionId: `session:${threadId}` },
      createdAt: at(minute),
      resolvedAt: null,
      ...overrides,
    },
    { nodeId: `node:${threadId}:request`, occurredAt: at(minute) },
  );

export const plan = (threadId, runId, id, minute, overrides = {}) =>
  event(
    "plan.updated",
    threadId,
    {
      id: `plan:${threadId}:${id}`,
      threadId,
      runId,
      nodeId: `node:${threadId}:plan`,
      status: "active",
      kind: "proposed_plan",
      markdown: "1. Do it",
      ...overrides,
    },
    { nodeId: `node:${threadId}:plan`, occurredAt: at(minute) },
  );

const failure = (overrides) => ({
  class: "provider_error",
  message: "The provider stopped.",
  code: null,
  retryable: false,
  ...overrides,
});

const selection = { instanceId: "codex", model: "gpt-5.4" };

/** The first batch: everything that exists before a client connects. */
export function initialEvents() {
  const events = [];
  const add = (...more) => events.push(...more);

  add(created(thread("t-new", 1)));

  // Running, with a provider thread, a goal, a thread wait and a user message.
  add(
    created(thread("t-running", 2, { activeProviderThreadId: "provider-thread:t-running:1" })),
    providerThread("t-running", 1, 3, {
      status: "active",
      goal: {
        objective: "Ship it",
        status: "active",
        tokenBudget: null,
        tokensUsed: 5,
        timeUsedSeconds: 3,
        createdAt: "2026-01-02T00:03:00.000Z",
        updatedAt: "2026-01-02T00:03:00.000Z",
      },
    }),
    runCreated(run("t-running", 1, 4, { status: "running", providerThreadId: "provider-thread:t-running:1" })),
    userMessage("t-running", 1, 4, "please do it", { runId: "run:t-running:1" }),
    userMessageItem("t-running", 1, 1, 4, "please do it", { runId: "run:t-running:1" }),
    item("t-running", "wait", "dynamic_tool", 2, 5, {
      runId: "run:t-running:1",
      status: "running",
      toolName: "mcp__t3-code__t3_thread_wait",
      input: {},
    }),
  );

  // Running a command, not blocked, stop requested.
  add(
    created(thread("t-stopping", 6)),
    runCreated(run("t-stopping", 1, 7, { status: "running" })),
    item("t-stopping", "cmd", "command_execution", 1, 8, {
      runId: "run:t-stopping:1",
      status: "running",
      input: "sleep 100",
    }),
    item("t-stopping", "stop", "run_interrupt_request", 2, 9, {
      runId: "run:t-stopping:1",
      message: "Stop",
    }),
  );

  // Waiting for an answer.
  add(
    created(thread("t-question", 10)),
    runCreated(run("t-question", 1, 11, { status: "waiting" })),
    request("t-question", "q", 12),
  );
  add(
    created(thread("t-approval", 13, { runtimeMode: "approval-required" })),
    runCreated(run("t-approval", 1, 14, { status: "running" })),
    request("t-approval", "a", 15, { kind: "command", responseCapability: { type: "message" } }),
    request("t-approval", "old", 14, { kind: "file-change", status: "resolved", resolvedAt: at(14) }),
  );
  // Cards: a secret request and a link request.
  add(
    created(thread("t-secret", 16)),
    runCreated(run("t-secret", 1, 17)),
    item("t-secret", "secret", "secret_request", 1, 18, {
      runId: "run:t-secret:1",
      nodeId: "node:t-secret:card",
      status: "waiting",
      label: "Token",
      reason: "to sign in",
      secretStatus: "pending",
    }),
  );
  add(
    created(thread("t-link", 19)),
    runCreated(run("t-link", 1, 20)),
    item("t-link", "link", "link_request", 1, 21, {
      runId: "run:t-link:1",
      nodeId: "node:t-link:card",
      status: "waiting",
      reason: "to work there",
      linkStatus: "pending",
    }),
  );

  // Failed, failed at a usage limit, failed with only a session error.
  add(
    created(thread("t-failed", 22)),
    runCreated(run("t-failed", 1, 23, { status: "failed", completedAt: at(24) })),
    item("t-failed", "error", "error", 1, 24, {
      runId: "run:t-failed:1",
      status: "failed",
      failure: failure({ code: "boom" }),
    }),
  );
  add(
    created(thread("t-limit", 25)),
    runCreated(run("t-limit", 1, 26, { status: "failed", completedAt: at(27) })),
    item("t-limit", "error", "error", 1, 27, {
      runId: "run:t-limit:1",
      status: "failed",
      failure: failure({
        class: "usage_limit",
        message: "Usage limit reached.",
        resetAt: "2026-01-03T00:00:00.000Z",
      }),
    }),
    runCreated(run("t-limit", 2, 28, { status: "queued", queueHeld: true })),
  );
  add(
    created(thread("t-interrupted", 29)),
    runCreated(run("t-interrupted", 1, 30, { status: "interrupted", completedAt: at(31) })),
  );
  add(
    created(thread("t-queued", 32)),
    runCreated(run("t-queued", 1, 33, { status: "queued" })),
    userMessageItem("t-queued", 1, 1, 33, "later", {
      runId: "run:t-queued:1",
      inputIntent: "queued_turn",
    }),
  );

  // Completed with a plan to act on.
  add(
    created(thread("t-plan", 34, { interactionMode: "plan" })),
    runCreated(run("t-plan", 1, 35)),
    plan("t-plan", "run:t-plan:1", "p", 36),
  );

  // Settled, unsettled again, archived, snoozed, pinned, visited.
  add(
    created(thread("t-settled", 37, { settledOverride: "settled", settledAt: at(40) })),
    runCreated(run("t-settled", 1, 38)),
    userMessage("t-settled", 1, 38, "done?"),
    assistantMessage("t-settled", 1, 39, "done"),
  );
  add(
    created(thread("t-unsettled", 41, { unsettledAt: at(42), lastVisitedAt: at(43) })),
    runCreated(run("t-unsettled", 1, 41)),
  );
  add(
    created(thread("t-archived", 44, { archivedAt: at(45) })),
    runCreated(run("t-archived", 1, 44)),
  );
  add(
    created(
      thread("t-snoozed", 46, {
        snoozedUntil: DateTime.makeUnsafe("2099-01-01T00:00:00.000Z"),
        snoozedAt: at(47),
      }),
    ),
    runCreated(run("t-snoozed", 1, 46)),
  );
  add(
    created(
      thread("t-pinned", 48, {
        pinnedAt: at(49),
        pinOrderKey: "a0",
        activeOrderKey: "a1",
        autoSettleDisabledAt: at(49),
        branch: "feature/x",
        worktreePath: "/work/tree",
        group: { id: "group-1", name: "Group" },
        tags: ["later"],
        createdBy: "agent",
        creationSource: "mcp",
        runtimeMode: "auto-accept-edits",
      }),
    ),
    runCreated(run("t-pinned", 1, 50)),
  );
  add(created(thread("t-deleted", 51, { deletedAt: at(52) })));

  // Background work after a completed run, and a background task of the provider.
  add(
    created(thread("t-background", 53, { activeProviderThreadId: "provider-thread:t-background:1" })),
    providerThread("t-background", 1, 54, {
      pendingBackgroundTasks: [
        { taskId: "task:1", kind: "monitor", description: "  watch logs  " },
        { taskId: "task:2", kind: "subagent", description: "explore" },
      ],
    }),
    runCreated(run("t-background", 1, 55, { providerThreadId: "provider-thread:t-background:1" })),
    item("t-background", "server", "command_execution", 1, 56, {
      runId: "run:t-background:1",
      status: "running",
      input: "npm run dev",
    }),
    item("t-background", "monitor", "command_execution", 2, 56, {
      runId: "run:t-background:1",
      status: "running",
      input: "tail -f log",
      monitor: true,
      title: "Tail the log",
    }),
  );

  // Errors from the provider session.
  add(
    created(thread("t-session", 57)),
    session("t-session", "t-session", 58, { status: "error", lastError: "Session died." }),
    runCreated(run("t-session", 1, 59, { status: "failed", completedAt: at(59) })),
  );

  // Delegation: a parent with a running subagent child and an idle one.
  add(
    created(thread("t-parent", 60)),
    runCreated(run("t-parent", 1, 61, { status: "running" })),
    item("t-parent", "task", "subagent", 1, 62, {
      runId: "run:t-parent:1",
      status: "running",
      subagentId: "node:t-parent:task",
      origin: "app_owned",
      driver: "codex",
      providerInstanceId: "codex",
      childThreadId: "t-child",
      prompt: "look around",
      result: null,
    }),
  );
  const child = (id, minute) =>
    thread(id, minute, {
      createdBy: "agent",
      creationSource: "mcp",
      lineage: {
        parentThreadId: "t-parent",
        relationshipToParent: "subagent",
        rootThreadId: "t-parent",
      },
    });
  add(created(child("t-child", 63)), runCreated(run("t-child", 1, 64, { status: "running" })));
  add(created(child("t-idle-child", 65)), runCreated(run("t-idle-child", 1, 66)));
  add(
    created(
      thread("t-side", 67, {
        lineage: {
          parentThreadId: "t-settled",
          relationshipToParent: "fork",
          rootThreadId: "t-settled",
          sideChat: true,
        },
      }),
    ),
  );

  // Native runless work.
  add(
    created(thread("t-runless", 68)),
    node("t-runless", "root", 69, { kind: "root_turn", status: "running" }),
  );

  // A source with history and a fork of it, then a fork of the fork.
  add(
    created(thread("t-source", 70)),
    runCreated(run("t-source", 1, 71)),
    userMessageItem("t-source", 1, 1, 71, "one", { runId: "run:t-source:1" }),
    item("t-source", "answer:1", "assistant_message", 2, 72, {
      runId: "run:t-source:1",
      messageId: "message:t-source:a1",
      text: "first",
      streaming: false,
    }),
    runCreated(run("t-source", 2, 73)),
    userMessageItem("t-source", 2, 3, 73, "two", { runId: "run:t-source:2" }),
  );
  const fork = (id, minute, source, runId) =>
    thread(id, minute, {
      forkedFrom: { type: "run", threadId: source, runId },
      lineage: { parentThreadId: source, relationshipToParent: "fork", rootThreadId: "t-source" },
    });
  add(
    created(fork("t-fork", 74, "t-source", "run:t-source:1")),
    runCreated(run("t-fork", 1, 75)),
    userMessageItem("t-fork", 1, 4, 75, "three", { runId: "run:t-fork:1" }),
  );
  add(created(fork("t-fork-fork", 76, "t-fork", "run:t-fork:1")));

  // Enough settled threads for some to count as older.
  for (let n = 0; n < 28; n++) {
    add(
      created(
        thread(`t-old-${String(n).padStart(2, "0")}`, 100 + n, {
          projectId: n % 2 === 0 ? PROJECT : "project:two",
          settledOverride: "settled",
          settledAt: at(100 + n),
        }),
      ),
    );
  }
  return events;
}

export const projects = [
  {
    id: PROJECT,
    title: "One",
    workspaceRoot: "/work",
    defaultModelSelection: selection,
    scripts: [],
    createdAt: "2026-01-01T00:00:00.000Z",
    updatedAt: "2026-01-01T00:00:00.000Z",
  },
  {
    id: "project:two",
    title: "Two",
    hasCustomTitle: true,
    workspaceRoot: "/work/two",
    repositoryIdentity: null,
    defaultModelSelection: null,
    scripts: [],
    pinnedAt: "2026-01-01T00:00:00.000Z",
    createdAt: "2026-01-01T00:00:00.000Z",
    updatedAt: "2026-01-01T01:00:00.000Z",
  },
];

/** Later batches: what the live stream must follow. */
export function liveBatches() {
  const running = thread("t-new", 1);
  return [
    [runCreated(run("t-new", 1, 200, { status: "starting" }))],
    [runUpdated(run("t-new", 1, 200, { status: "running", startedAt: at(201) }), 201)],
    // Only the update time changes.
    [runUpdated(run("t-new", 1, 200, { status: "running", startedAt: at(201) }), 202)],
    [request("t-new", "q", 203)],
    [request("t-new", "q", 203, { status: "resolved", resolvedAt: at(204) })],
    [changed("thread.pinned", { ...running, pinnedAt: at(205) }, 205)],
    [changed("thread.pinned", { ...running, pinnedAt: at(205) }, 205)],
    [changed("thread.archived", { ...running, archivedAt: at(206) }, 206)],
    [changed("thread.unarchived", running, 207)],
    [changed("thread.deleted", { ...running, deletedAt: at(208) }, 208)],
    // Two threads in one batch.
    [
      runUpdated(run("t-running", 1, 4, { status: "completed", completedAt: at(209) }), 209),
      runUpdated(run("t-stopping", 1, 7, { status: "interrupted", completedAt: at(209) }), 209),
    ],
  ];
}
