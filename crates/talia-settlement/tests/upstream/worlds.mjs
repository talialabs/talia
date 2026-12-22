// The made-up threads that upstream's settlement service is run over, one world
// per settings. Everything here is invented.
import { DateTime, load } from "./lib.mjs";

const F = await load("testkit/PersistenceFixtures.ts");

const DAY = 24 * 60 * 60 * 1000;
export const NOW = Date.parse("2026-06-10T12:00:00.000Z");

/** `days` before now, and `ms` more. */
export const iso = (days, ms = 0) => new Date(NOW - days * DAY - ms).toISOString();
export const ago = (days, ms = 0) => DateTime.makeUnsafe(iso(days, ms));

let eventNumber = 0;
const eid = () => `event:${++eventNumber}`;

export const PROJECT = "project:one";
export const NEVER = "project:never";
export const KEEP = "project:keep";
export const PROJECTS = [
  { id: PROJECT, workspaceRoot: "/repo/one" },
  { id: NEVER, workspaceRoot: "/repo/never" },
  { id: KEEP, workspaceRoot: "/repo/keep" },
];

const event = (type, threadId, payload, more = {}) => ({
  id: eid(),
  type,
  threadId,
  occurredAt: more.occurredAt ?? ago(0),
  payload,
  ...more,
});

export const thread = (id, { created = 20, ...overrides } = {}) =>
  F.makeThread(id, ago(created), {
    projectId: PROJECT,
    title: `Thread ${id}`,
    lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: id },
    ...overrides,
  });

export const created = (value) => F.threadCreatedEvent(eid(), value);

export const run = (threadId, n, days, overrides = {}) => {
  const status = overrides.status ?? "completed";
  return F.makeRun(threadId, `run:${threadId}:${n}`, ago(days), {
    ordinal: n,
    userMessageId: `message:${threadId}:${n}`,
    startedAt: status === "queued" || status === "starting" ? null : ago(days),
    completedAt: ["completed", "failed", "interrupted", "cancelled"].includes(status)
      ? ago(days)
      : null,
    ...overrides,
  });
};
export const runCreated = (value) => F.runEvent(eid(), "run.created", value);
export const runUpdated = (value) => F.runEvent(eid(), "run.updated", value);

export const message = (threadId, n, days, overrides = {}) =>
  F.messageUpdatedEvent(
    eid(),
    F.makeMessage(threadId, `message:${threadId}:${n}`, ago(days), {
      role: "user",
      text: "please do it",
      ...overrides,
    }),
  );

const item = (threadId, id, type, ordinal, days, overrides = {}) => {
  const status = overrides.status ?? "completed";
  return F.turnItemUpdatedEvent(eid(), {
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
    startedAt: ago(days),
    completedAt: status === "running" || status === "waiting" ? null : ago(days),
    updatedAt: ago(days),
    ...overrides,
  });
};

const providerThread = (threadId, overrides = {}) =>
  F.providerThreadUpdatedEvent(
    eid(),
    F.makeProviderThread(threadId, `provider-thread:${threadId}`, ago(10), overrides),
  );

const request = (threadId, days) =>
  event(
    "runtime-request.updated",
    threadId,
    {
      id: `request:${threadId}`,
      nodeId: `node:${threadId}:request`,
      providerTurnId: null,
      nativeRequestRef: null,
      kind: "user_input",
      status: "pending",
      responseCapability: { type: "message" },
      createdAt: ago(days),
      resolvedAt: null,
    },
    { nodeId: `node:${threadId}:request`, occurredAt: ago(days) },
  );

const subagent = (parentId, id, childThreadId, overrides = {}) => {
  const status = overrides.status ?? "completed";
  return event(
    "subagent.updated",
    parentId,
    {
      id: `node:${parentId}:${id}`,
      threadId: parentId,
      runId: `run:${parentId}:1`,
      parentNodeId: `node:${parentId}:root`,
      origin: "app_owned",
      createdBy: "agent",
      driver: "codex",
      providerInstanceId: "codex",
      providerThreadId: null,
      childThreadId,
      nativeTaskRef: null,
      prompt: "do a part",
      title: null,
      model: null,
      result: null,
      status,
      startedAt: ago(3),
      completedAt: status === "running" || status === "pending" ? null : ago(2),
      updatedAt: ago(2),
      ...overrides,
    },
    { nodeId: `node:${parentId}:${id}`, occurredAt: ago(2) },
  );
};

const child = (id, parentId, overrides = {}) =>
  thread(id, {
    lineage: { parentThreadId: parentId, relationshipToParent: "subagent", rootThreadId: parentId },
    createdBy: "agent",
    creationSource: "mcp",
    ...overrides,
  });

/** A thread whose last run ended `days` ago. */
export const quiet = (id, days, threadOverrides = {}, runOverrides = {}) => [
  created(thread(id, threadOverrides)),
  runCreated(run(id, 1, days, runOverrides)),
  message(id, 1, days),
];

export const link = (number, overrides = {}) => {
  const state = overrides.state ?? "open";
  const ended = overrides.ended ?? 0.5;
  return {
    host: "github.com",
    repository: overrides.repository ?? "acme/app",
    number,
    url: `https://github.com/${overrides.repository ?? "acme/app"}/pull/${number}`,
    source: overrides.source ?? "created",
    ...(overrides.reviewTarget === undefined ? {} : { reviewTarget: overrides.reviewTarget }),
    linkedAt: iso(overrides.linked ?? 15),
    snapshot:
      overrides.unsynced === true
        ? null
        : {
            state,
            title: `Change ${number}`,
            headBranch: overrides.head ?? `feat/${number}`,
            baseBranch: overrides.base ?? "main",
            isDraft: false,
            updatedAt: iso(ended),
            syncedAt: iso(0),
            closedAt: state === "open" ? null : iso(ended),
            mergedAt: state === "merged" ? iso(ended) : null,
          },
    stack: null,
    ...(overrides.watch === true
      ? {
          watch: {
            startedAt: iso(3),
            headSha: "abc123",
            wakes: 0,
            failedChecks: [],
            passed: false,
            passedChecks: [],
            remarksThrough: iso(3),
            remarkIds: [],
            conflicting: false,
          },
        }
      : {}),
  };
};

const reference = (number, projectId = PROJECT) => ({
  projectId,
  repository: "acme/app",
  number,
  url: `https://github.com/acme/app/pull/${number}`,
});

/** Everything that happens to a thread's settlement in one database. */
function everyState() {
  const events = [];
  const add = (...more) => events.push(...more.flat());

  add(quiet("t-idle", 10));
  add(quiet("t-fresh", 1));
  add(quiet("t-edge-out", 7));
  add(quiet("t-edge-in", 7, {}, { requestedAt: ago(7, 1), startedAt: ago(7, 1), completedAt: ago(7, 1) }));
  add(created(thread("t-no-run", { created: 9 })));
  add(created(thread("t-no-run-new", { created: 2 })));
  add(quiet("t-failed", 10, {}, { status: "failed" }));
  add(quiet("t-pinned", 10, { pinnedAt: ago(9) }));
  add(quiet("t-disabled", 10, { autoSettleDisabledAt: ago(9) }));
  add(quiet("t-archived", 10, { archivedAt: ago(9) }));
  add(quiet("t-deleted", 10, { deletedAt: ago(9) }));
  add(quiet("t-settled", 10, { settledOverride: "settled", settledAt: ago(9) }));
  add(quiet("t-active-pinned-open", 10, { settledOverride: "active" }));
  add(quiet("t-active-snoozed", 10, { settledOverride: "active", snoozedUntil: ago(-3), snoozedAt: ago(9) }));
  add(quiet("t-active-woke", 10, { settledOverride: "active", snoozedUntil: ago(3), snoozedAt: ago(9) }));
  add(quiet("t-snoozed", 10, { snoozedUntil: ago(-3), snoozedAt: ago(9) }));
  add(quiet("t-woke-lately", 10, { snoozedUntil: ago(2), snoozedAt: ago(9) }));
  add(quiet("t-woke-long", 12, { snoozedUntil: ago(8), snoozedAt: ago(11) }));
  add(quiet("t-marked-woken", 10, { lastSnoozeWakeAt: ago(3) }));
  add(quiet("t-request", 10), request("t-request", 10));
  add(quiet("t-running", 10, {}, { status: "running" }));
  add(quiet("t-waiting", 10, {}, { status: "waiting" }));
  add(quiet("t-queued", 10, {}, { status: "queued" }));
  add(quiet("t-just-sent", 10), message("t-just-sent", 2, 0, { createdAt: ago(0, 60_000), updatedAt: ago(0, 60_000) }));
  add(quiet("t-sent-long-ago", 10), message("t-sent-long-ago", 2, 8));

  const task = (kind, more = {}) => ({ taskId: `task:${kind}`, kind, ...more });
  const withTasks = (id, tasks) => [
    ...quiet(id, 10, { activeProviderThreadId: `provider-thread:${id}` }),
    providerThread(id, { pendingBackgroundTasks: tasks }),
  ];
  add(withTasks("t-bg-subagent", [task("subagent")]));
  add(withTasks("t-bg-command", [task("command")]));
  add(withTasks("t-bg-awaited", [task("command", { awaited: true })]));
  add(withTasks("t-bg-monitor", [task("monitor")]));
  add(
    quiet("t-bg-item", 10),
    item("t-bg-item", "server", "command_execution", 1, 10, {
      status: "running",
      runId: "run:t-bg-item:1",
      input: "vite dev",
    }),
  );
  add(
    quiet("t-bg-agent-item", 10),
    item("t-bg-agent-item", "agent", "subagent", 1, 10, {
      status: "running",
      runId: "run:t-bg-agent-item:1",
      subagentId: "node:t-bg-agent-item:agent",
      origin: "provider_native",
      driver: "codex",
      providerInstanceId: "codex",
      childThreadId: null,
      prompt: "look",
      result: null,
    }),
  );

  add(
    quiet("t-compacted", 10),
    message("t-compacted", 2, 1, {
      text: " /Compact ",
      createdBy: "agent",
      creationSource: "server",
    }),
  );
  add(
    quiet("t-link-card", 10),
    item("t-link-card", "card", "link_request", 1, 10, {
      status: "waiting",
      requestId: "request:t-link-card",
      reason: "sign in",
      linkStatus: "pending",
    }),
  );
  add(
    quiet("t-link-card-answered", 10),
    item("t-link-card-answered", "card", "link_request", 1, 15, {
      status: "waiting",
      requestId: "request:t-link-card-answered",
      reason: "sign in",
      linkStatus: "pending",
    }),
  );
  add(quiet("t-terminal", 10));

  // Linked pull requests.
  const linked = (id, days, links, more = {}, runOverrides = {}) =>
    quiet(id, days, { pullRequests: links, ...more }, runOverrides);
  add(linked("t-merged", 1, [link(1, { state: "merged" })]));
  add(linked("t-merged-late-link", 1, [link(2, { state: "merged", ended: 6, linked: 3 })]));
  add(linked("t-open-idle", 10, [link(3)]));
  add(linked("t-open-fresh", 1, [link(4)]));
  add(linked("t-unsynced-idle", 10, [link(5, { unsynced: true })]));
  add(linked("t-closed", 1, [link(6, { state: "closed" })]));
  add(linked("t-merged-before-created", 1, [link(7, { state: "merged", ended: 30, linked: 31 })]));
  add(
    linked("t-merged-resumed", 5, [link(8, { state: "merged", ended: 2 })]),
    message("t-merged-resumed", 2, 1),
  );
  add(
    linked("t-merged-woken", 5, [link(9, { state: "merged", ended: 2 })]),
    message("t-merged-woken", 2, 1, { createdBy: "agent", creationSource: "server" }),
  );
  add(
    linked("t-merged-mcp", 5, [link(10, { state: "merged", ended: 2 })]),
    message("t-merged-mcp", 2, 1, { createdBy: "agent", creationSource: "mcp" }),
  );
  add(linked("t-dismissed", 1, [link(11, { state: "merged", source: "stack-dismissed" })]));
  add(linked("t-watching", 10, [link(12, { watch: true })]));
  add(linked("t-one-open-one-merged", 1, [link(13, { state: "merged" }), link(14)]));
  add(
    linked("t-stack", 1, [
      link(20, { state: "merged", ended: 3, head: "feat/a", base: "main" }),
      link(21, { state: "merged", ended: 1, source: "agent", head: "feat/b", base: "feat/a" }),
      link(22, { state: "merged", ended: 0.1, source: "agent", repository: "other/lib", head: "feat/c" }),
    ]),
  );
  add(linked("t-agent-only", 1, [link(30, { state: "merged", source: "agent" })], { branch: "feat/30" }));
  add(linked("t-reviewing", 1, [link(31, { state: "merged", source: "agent", reviewTarget: true })]));
  add(
    linked("t-branch-owned-link", 1, [link(32, { state: "merged", source: "agent" })], {
      branch: "feat/32",
      branchPullRequest: reference(32),
    }),
  );
  add(quiet("t-never", 10, { projectId: NEVER }));
  add(linked("t-never-merged", 1, [link(40, { state: "merged" })], { projectId: NEVER }));
  add(linked("t-keep-merged", 1, [link(41, { state: "merged" })], { projectId: KEEP }));
  add(linked("t-keep-closed", 1, [link(42, { state: "closed" })], { projectId: KEEP }));
  add(linked("t-keep-open-idle", 10, [link(43)], { projectId: KEEP }));
  add(quiet("t-keep-idle", 10, { projectId: KEEP }));

  // Branches and legacy links, which need a look at the host.
  add(quiet("t-keep-branch-none", 10, { projectId: KEEP, branch: "feat/none" }));
  add(quiet("t-keep-branch-open", 10, { projectId: KEEP, branch: "feat/open" }));
  add(quiet("t-branch-merged", 1, { branch: "feat/merged" }));
  add(quiet("t-branch-stale-merged", 1, { branch: "feat/reused" }));
  add(quiet("t-branch-idle", 10, { branch: "feat/idle" }));
  add(quiet("t-branch-open", 1, { branch: "feat/open" }));
  add(quiet("t-branch-none", 1, { branch: "feat/none" }));
  add(quiet("t-branch-fail", 1, { branch: "feat/fail" }));
  add(quiet("t-branch-gone-project", 1, { branch: "feat/merged", projectId: "project:gone" }));
  add(quiet("t-branch-elsewhere", 1, { branch: "feat/owned" }));
  add(linked("t-owner", 1, [link(50)]));
  add(quiet("t-branch-worktree", 1, { branch: "feat/merged", worktreePath: "/nowhere/worktree" }));
  add(quiet("t-legacy-merged", 1, { linkedPullRequest: reference(60), branch: "feat/legacy" }));
  add(quiet("t-legacy-open", 1, { linkedPullRequest: reference(61), branch: "feat/legacy-open" }));
  add(quiet("t-legacy-fail", 1, { linkedPullRequest: reference(62) }));
  add(quiet("t-legacy-elsewhere", 1, { linkedPullRequest: reference(63, "project:gone") }));
  add(quiet("t-reference", 1, { branchPullRequest: reference(64), branch: "feat/ref" }));
  add(quiet("t-reference-reused", 1, { branchPullRequest: reference(65), branch: "feat/reused-ref" }));

  // Delegated here from a linked environment: it settles without the timer too.
  add(
    quiet("t-from-elsewhere", 1, {
      delegatedFrom: { environmentId: "environment:other", threadId: "thread:far", title: "Far" },
    }),
  );

  // Delegated tasks: a parent with children in every state.
  add(quiet("p", 1));
  const childDone = (id, overrides = {}, runOverrides = {}) =>
    [created(child(id, "p", overrides)), runCreated(run(id, 1, 1, runOverrides)), message(id, 1, 1)];
  add(childDone("c-done"), subagent("p", "c-done", "c-done", { completionDelivery: { state: "delivered", observedByRunId: null } }));
  add(
    childDone("c-owed"),
    subagent("p", "c-owed", "c-owed", { completionDelivery: { state: "pending", observedByRunId: null } }),
  );
  add(childDone("c-again"), subagent("p", "c-again", "c-again", { status: "running" }));
  add(childDone("c-snoozed", { snoozedUntil: ago(-2), snoozedAt: ago(1) }));
  add(childDone("c-busy-terminal"));
  add(childDone("c-running", {}, { status: "running" }));
  add(childDone("c-long-ago", {}, { requestedAt: ago(12), completedAt: ago(12) }));
  add(created(child("c-native-idle", "p", { creationSource: "provider" })));
  add(
    subagent("p", "c-native-idle", "c-native-idle", {
      origin: "provider_native",
      status: "idle",
      completedAt: ago(1),
    }),
  );
  add(created(child("c-native-live", "p", { creationSource: "provider" })));
  add(
    subagent("p", "c-native-live", "c-native-live", {
      origin: "provider_native",
      status: "running",
    }),
  );
  add(quiet("p-settled", 1, { settledOverride: "settled", settledAt: ago(1) }));
  add(created(child("c-of-settled", "p-settled")), runCreated(run("c-of-settled", 1, 1)));
  add(created(child("c-of-settled-unfinished", "p-settled")));
  add(
    subagent("p-settled", "c-of-settled-unfinished", "c-of-settled-unfinished", {
      status: "running",
    }),
  );
  return events;
}

const branchPr = (number, state, ended = 0.5) => ({
  state,
  number,
  url: `https://github.com/acme/app/pull/${number}`,
  repositoryKey: "github.com/acme/app",
  closedAt: state === "open" ? null : iso(ended),
  mergedAt: state === "merged" ? iso(ended) : null,
});

/** What git says of a branch, `"fail"` for an error. */
const BRANCHES = {
  "/repo/keep feat/none": null,
  "/repo/keep feat/open": branchPr(70, "open"),
  "/repo/one feat/merged": branchPr(71, "merged"),
  "/repo/one feat/reused": [branchPr(72, "merged"), branchPr(73, "open")],
  "/repo/one feat/idle": null,
  "/repo/one feat/open": branchPr(74, "open"),
  "/repo/one feat/none": null,
  "/repo/one feat/fail": "fail",
  "/repo/one feat/owned": branchPr(50, "merged"),
  "/repo/one feat/30": branchPr(30, "merged"),
  "/repo/one feat/legacy": branchPr(60, "merged"),
  "/repo/one feat/ref": branchPr(64, "merged"),
  "/repo/one feat/reused-ref": branchPr(75, "open"),
};
const summary = (state, ended = 0.5) => ({
  state,
  closedAt: state === "open" ? null : iso(ended),
  mergedAt: state === "merged" ? iso(ended) : null,
  updatedAt: iso(ended),
});
const SUMMARIES = {
  "acme/app#60": summary("merged"),
  "acme/app#61": summary("open"),
  "acme/app#62": "fail",
  "acme/app#64": summary("merged"),
  "acme/app#65": summary("merged"),
};

const overrides = {
  [NEVER]: { sidebarAutoSettleAfterDays: null },
  [KEEP]: { sidebarAutoSettleOnMerge: false, sidebarAutoSettleKeepPullRequests: true },
};

const world = (name, settings, more = {}) => ({
  name,
  settings: { projectSettingsOverrides: overrides, ...settings },
  projects: PROJECTS,
  busyTerminals: ["t-terminal", "c-busy-terminal"],
  branches: BRANCHES,
  summaries: SUMMARIES,
  repositoryKey: "github.com/acme/app",
  steps: [],
  ...more,
});

export function worlds() {
  const all = everyState();
  const built = [
    world("default", {}, { events: all }),
    world("without-merge", { sidebarAutoSettleOnMerge: false }, { events: all }),
    world("never-idle", { sidebarAutoSettleAfterDays: null }, { events: all }),
    world(
      "keep-pull-requests",
      { sidebarAutoSettleAfterDays: 1, sidebarAutoSettleKeepPullRequests: true },
      { events: all },
    ),
    world(
      "off",
      {
        sidebarAutoSettleAfterDays: null,
        sidebarAutoSettleOnMerge: false,
        projectSettingsOverrides: {},
      },
      { events: all },
    ),
  ];

  // Branches without a pull request are looked up less often as they age.
  const idle = [0.01, 0.2, 0.5, 1, 2, 4, 6];
  const rechecks = idle.flatMap((days, i) =>
    quiet(`r-${i}`, days, { branch: `feat/r${i}` }),
  );
  built.push(
    world("rechecks", {}, {
      events: [...rechecks, ...quiet("r-found", 0.1, { branch: "feat/open" })],
      branches: {
        ...Object.fromEntries(idle.map((_, i) => [`/repo/one feat/r${i}`, null])),
        "/repo/one feat/open": branchPr(74, "open"),
      },
      steps: [1, 1, 28, 1, 30, 30, 60, 120, 600].map((minutes) => ({ advance: minutes * 60_000 })),
    }),
  );
  // A quiet open pull request is read less often; a refresh by hand ends that.
  built.push(
    world("quiet-open", {}, {
      events: quiet("q", 1, { linkedPullRequest: reference(61), branch: "feat/legacy-open" }),
      summaries: { "acme/app#61": summary("open", 2) },
      steps: [
        { advance: 60_000 },
        { advance: 4 * 60_000 },
        { refresh: true },
        { advance: 60_000 },
        { advance: 60_000 },
      ],
    }),
  );
  // Events the service follows.
  const running = run("e-scheduled", 1, 0, { status: "running" });
  const silent = run("e-silent", 1, 0, { status: "running" });
  built.push(
    world("events", {}, {
      events: [
        created(thread("e-scheduled", { created: 1 })),
        runCreated(running),
        message("e-scheduled", 1, 0, { scheduledTaskId: "scheduled:1", createdAt: ago(0, 1000) }),
        created(thread("e-silent", { created: 1 })),
        runCreated(silent),
        message("e-silent", 1, 0, { createdAt: ago(0, 1000) }),
        ...quiet("e-merged", 1, { linkedPullRequest: reference(61), branch: "feat/legacy-open" }),
        ...quiet("e-idle", 10),
      ],
      steps: [
        { write: [runUpdated({ ...running, status: "completed", completedAt: ago(0) })] },
        { write: [runUpdated({ ...silent, status: "completed", completedAt: ago(0) })] },
        { merge: { projectId: PROJECT, repository: "acme/app", number: 61, mergedAt: iso(0) } },
        { settings: { sidebarAutoSettleAfterDays: 14 } },
        { settings: { sidebarAutoSettleAfterDays: 14, sidebarAutoSettleOnMerge: true } },
      ],
    }),
  );
  return built;
}
