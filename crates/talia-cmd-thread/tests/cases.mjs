// The decisions the tests compare with, for tools/upstream-decide. Run
// tests/regenerate.sh after changing them.
const threadId = "thread:example";
const model = { instanceId: "claudeAgent", model: "claude-opus-5-5" };
const run = (n, thread = threadId) => `run:thread:${encodeURIComponent(thread)}:ordinal:${n}`;

const project = { project: "project:example" };
const createCommand = (thread = threadId, extra = {}) => ({
  type: "thread.create",
  commandId: `command:create:${thread}`,
  threadId: thread,
  projectId: "project:example",
  title: "Example",
  modelSelection: model,
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  createdBy: "user",
  creationSource: "web",
  ...extra,
});
const message = (n, extra = {}) => ({
  type: "message.dispatch",
  commandId: `command:message:${n}`,
  threadId,
  messageId: `message:${n}`,
  text: `Message ${n}`,
  attachments: [],
  dispatchMode: { type: "start_immediately" },
  createdBy: "user",
  creationSource: "web",
  ...extra,
});
const command = (type, extra = {}) => ({
  type,
  commandId: "command:decide",
  threadId,
  ...extra,
});

const later = { advance: 1000 };
const fresh = [project, { dispatch: createCommand() }, later];
const turn = [...fresh, { dispatch: message(1) }, { work: true }, { emit: ["turnRunning", threadId] }, later];
const finished = [
  ...turn,
  { emit: ["assistantMessage", threadId, "Done"] },
  { emit: ["turnCompleted", threadId] },
  { work: true },
  later,
];
const step = (type, extra = {}) => ({ dispatch: command(type, { commandId: `command:${type}`, ...extra }) });
const archived = [...fresh, step("thread.archive"), later];
const deleted = [...fresh, step("thread.delete"), later];
const queued = [...turn, { dispatch: message(2, { dispatchMode: { type: "queue_after_active" } }) }, later];
const limited = [
  ...turn,
  {
    emit: [
      "turnFailed",
      threadId,
      { message: "Usage limit reached", class: "usage_limit", resetInMs: 3_600_000 },
    ],
  },
  { work: true },
  later,
];
const approval = [...turn, { emit: ["approvalRequest", threadId, { id: "request:approval" }] }, later];
const question = [
  ...turn,
  { emit: ["userInputRequest", threadId, { id: "request:question", responseMode: "message" }] },
  { emit: ["turnCompleted", threadId] },
  { work: true },
  later,
];
const background = [
  ...turn,
  {
    emit: [
      "backgroundTasks",
      threadId,
      [{ taskId: "task:agent", kind: "subagent", description: "Looking around" }],
    ],
  },
  { emit: ["turnCompleted", threadId] },
  { work: true },
  later,
];
const sideChat = [
  ...finished,
  {
    dispatch: {
      type: "thread.fork",
      commandId: "command:fork",
      sourceThreadId: threadId,
      targetThreadId: "thread:side",
      sourcePoint: { type: "run", threadId, runId: run(1) },
      title: "Side",
      sideChat: true,
      createdBy: "user",
      creationSource: "web",
    },
  },
  later,
];

const cases = [];
const add = (name, prepare, decided, extra = {}) =>
  cases.push({ name, prepare, command: decided, reads: false, ...extra });

/** The command on a new thread, a running one and an archived one. */
const everywhere = (name, type, extra = {}) => {
  add(`${name}-new`, fresh, command(type, extra));
  add(`${name}-running`, turn, command(type, extra));
  add(`${name}-archived`, archived, command(type, extra));
};

add("create", [project], createCommand());
add("create-exists", fresh, createCommand(threadId, { commandId: "command:decide" }));
add("create-after-delete", deleted, createCommand(threadId, { commandId: "command:decide" }));
add("create-full", [project], createCommand(threadId, { branch: "main", worktreePath: "/workspace/tree", titleRenamed: true }));
add("create-with-message", [project], createCommand(threadId, {
  initialMessage: { messageId: "message:first", text: "Hello", attachments: [] },
}));

everywhere("visit", "thread.visit", { visitedAt: "1970-01-01T00:00:00.500Z" });
add("visit-opened", fresh, command("thread.visit", { visitedAt: "1970-01-01T00:00:00.500Z", opened: true, searchQuery: "Éxample Ærø" }));
add(
  "visit-opened-again",
  [...fresh, step("thread.visit", { visitedAt: "1970-01-01T00:00:00.500Z", opened: true, searchQuery: "one" }), { advance: 3 * 86_400_000 }],
  command("thread.visit", { visitedAt: "1970-01-01T00:00:00.400Z", opened: true, searchQuery: "two" }),
);
add("visit-backwards", [...fresh, step("thread.visit", { visitedAt: "1970-01-01T00:00:01.000Z" })], command("thread.visit", { visitedAt: "1970-01-01T00:00:00.500Z" }));
add("visit-invalid", fresh, command("thread.visit", { visitedAt: "soon" }));
add("visit-deleted", deleted, command("thread.visit", { visitedAt: "1970-01-01T00:00:00.500Z" }));

everywhere("title", "thread.metadata.update", { title: "Renamed" });
everywhere("branch", "thread.metadata.update", { branch: "feature/x" });
everywhere("worktree", "thread.metadata.update", { worktreePath: "/workspace/tree" });
everywhere("regenerate", "thread.metadata.update", { regenerateTitle: true });
add("worktree-ran", finished, command("thread.metadata.update", { worktreePath: "/workspace/tree" }));
add("title-same", fresh, command("thread.metadata.update", { title: "Example" }));
add("metadata-expected-branch", fresh, command("thread.metadata.update", { title: "x", expectedBranch: "main" }));
add("metadata-expected-worktree", fresh, command("thread.metadata.update", { title: "x", expectedWorktreePath: "/elsewhere" }));
add("metadata-not-empty", finished, command("thread.metadata.update", { title: "x", expectedEmpty: true }));
add("metadata-deleted", deleted, command("thread.metadata.update", { title: "x" }));

const sonnet = { instanceId: "claudeAgent", model: "claude-sonnet-5-5" };
const codex = { instanceId: "codex", model: "gpt-5.4" };
const both = { providers: { claudeAgent: {}, codex: {} } };
everywhere("model", "thread.model-selection.set", { modelSelection: sonnet });
add("model-finished", finished, command("thread.model-selection.set", { modelSelection: sonnet }));
add("model-restart", finished, command("thread.model-selection.set", { modelSelection: sonnet }), {
  providers: { claudeAgent: { selectionTransition: { type: "restart_session" } } },
});
add("model-rejected", finished, command("thread.model-selection.set", { modelSelection: sonnet }), {
  providers: { claudeAgent: { selectionTransition: { type: "reject", reason: "Not that model." } } },
});
add("provider-new", fresh, command("thread.model-selection.set", { modelSelection: codex }), both);
add("provider-finished", finished, command("thread.model-selection.set", { modelSelection: codex }), both);
add("provider-running", turn, command("thread.model-selection.set", { modelSelection: codex }), both);
add("provider-unknown", fresh, command("thread.model-selection.set", { modelSelection: { instanceId: "nowhere", model: "m" } }));
// What `t3_thread_configure` sends for another provider instance.
add("switch-new", fresh, command("provider.switch", { modelSelection: codex }), both);
add("switch-finished", finished, command("provider.switch", { modelSelection: codex }), both);
add("switch-running", turn, command("provider.switch", { modelSelection: codex }), both);
add("switch-same-instance", turn, command("provider.switch", { modelSelection: sonnet }));

everywhere("runtime-mode", "thread.runtime-mode.set", { runtimeMode: "approval-required" });
add("runtime-mode-finished", finished, command("thread.runtime-mode.set", { runtimeMode: "approval-required" }));
everywhere("interaction-mode", "thread.interaction-mode.set", { interactionMode: "plan" });

add("archive-new", fresh, command("thread.archive"));
add("archive-running", turn, command("thread.archive"));
add("archive-finished", finished, command("thread.archive"));
add("archive-queued", queued, command("thread.archive"));
add("archive-approval", approval, command("thread.archive"));
add("archive-twice", archived, command("thread.archive"));
add("archive-side-chat", sideChat, command("thread.archive"));
add("unarchive-archived", archived, command("thread.unarchive"));
add("unarchive-new", fresh, command("thread.unarchive"));
add("unarchive-side-chat", [...sideChat, step("thread.archive"), later], command("thread.unarchive"));

everywhere("settle", "thread.settle");
add("settle-finished", finished, command("thread.settle"));
add("settle-queued", queued, command("thread.settle"));
add("settle-approval", approval, command("thread.settle"));
add("settle-question", question, command("thread.settle"));
add("settle-background", background, command("thread.settle"));
add("settle-stale", finished, command("thread.settle", { expectedLatestRunId: run(7) }));
add("settle-twice", [...finished, step("thread.settle"), later], command("thread.settle"));
add("settle-pinned", [...finished, step("thread.pin"), later], command("thread.settle", { settledAt: "1970-01-01T00:00:00.200Z" }));

everywhere("unsettle", "thread.unsettle", { reason: "user" });
add("unsettle-settled", [...finished, step("thread.settle"), later], command("thread.unsettle", { reason: "user" }));
add("unsettle-restore", [...finished, step("thread.settle"), later], command("thread.unsettle", { reason: "user", restoreUnsettledAt: "1970-01-01T00:00:00.300Z" }));
add("unsettle-invalid", fresh, command("thread.unsettle", { reason: "user", restoreUnsettledAt: "never" }));

const tomorrow = "1970-01-02T00:00:00.000Z";
everywhere("snooze", "thread.snooze", { snoozedUntil: tomorrow });
add("snooze-past", fresh, command("thread.snooze", { snoozedUntil: "1970-01-01T00:00:00.000Z" }));
add("snooze-queued", queued, command("thread.snooze", { snoozedUntil: tomorrow }));
add("snooze-approval", approval, command("thread.snooze", { snoozedUntil: tomorrow }));
everywhere("unsnooze", "thread.unsnooze", { reason: "user" });
add("unsnooze-snoozed", [...fresh, step("thread.snooze", { snoozedUntil: tomorrow }), later], command("thread.unsnooze", { reason: "user" }));

everywhere("auto-settle-off", "thread.auto-settle.set", { enabled: false });
add("auto-settle-on", fresh, command("thread.auto-settle.set", { enabled: true }));

everywhere("pin", "thread.pin", { orderKey: "m" });
add("pin-settled", [...finished, step("thread.settle"), later], command("thread.pin"));
add("pin-snoozed", [...fresh, step("thread.snooze", { snoozedUntil: tomorrow }), later], command("thread.pin"));
add("pin-twice", [...fresh, step("thread.pin", { orderKey: "a" }), later], command("thread.pin", { orderKey: "z" }));
everywhere("unpin", "thread.unpin");
add("unpin-pinned", [...fresh, step("thread.pin"), later], command("thread.unpin"));
everywhere("pin-reorder", "thread.pin.reorder", { orderKey: "n" });
add("pin-reorder-pinned", [...fresh, step("thread.pin"), later], command("thread.pin.reorder", { orderKey: "n" }));
everywhere("active-reorder", "thread.active.reorder", { orderKey: "n" });
add("active-reorder-pinned", [...fresh, step("thread.pin"), later], command("thread.active.reorder", { orderKey: "n" }));

everywhere("mark-unread", "thread.mark-unread");
add("mark-unread-finished", finished, command("thread.mark-unread"));
add("mark-unread-limited", limited, command("thread.mark-unread"));

everywhere("tag", "thread.tag.set", { tag: "later", tagged: true });
add("untag", [...fresh, step("thread.tag.set", { tag: "later", tagged: true }), later], command("thread.tag.set", { tag: "later", tagged: false }));

const regenerating = [...fresh, step("thread.metadata.update", { regenerateTitle: true }), later];
const requestId = "command:thread.metadata.update";
add("title-regenerated", regenerating, command("thread.title.regeneration.complete", { requestId, title: "A better title", outcome: { status: "renamed" } }));
add("title-regeneration-failed", regenerating, command("thread.title.regeneration.complete", { requestId, outcome: { status: "failed", message: "No." } }));
add("title-regeneration-stale", regenerating, command("thread.title.regeneration.complete", { requestId: "command:other", title: "Late" }));

const switches = { toolOverrides: { mcpServers: { notes: false, web: true }, skills: { review: false } } };
const reordered = { toolOverrides: { skills: { review: false }, mcpServers: { web: true, notes: false } } };
everywhere("tools", "thread.tool-overrides.set", switches);
add("tools-finished", finished, command("thread.tool-overrides.set", switches));
add("tools-same", [...finished, step("thread.tool-overrides.set", switches), later], command("thread.tool-overrides.set", reordered));
add("tools-none", finished, command("thread.tool-overrides.set", { toolOverrides: {} }));
add("tools-none-running", turn, command("thread.tool-overrides.set", { toolOverrides: {} }));
add("tools-queued", queued, command("thread.tool-overrides.set", switches));
add("tools-question", question, command("thread.tool-overrides.set", switches));
add("tools-deleted", deleted, command("thread.tool-overrides.set", switches));

everywhere("delete", "thread.delete");
add("delete-queued", queued, command("thread.delete"));
add("delete-approval", approval, command("thread.delete"));
add("delete-side-chat", sideChat, command("thread.delete"));
add("delete-unused", fresh, command("thread.delete", { onlyIfUnused: true }));
add("delete-used", finished, command("thread.delete", { onlyIfUnused: true }));

const record = (extra = {}) => ({
  type: "thread.created.record",
  commandId: "command:decide",
  parentThreadId: threadId,
  parentRunId: run(1),
  parentNodeId: "node:run:nO89HduUj5eJiNGYTHDJuT",
  targetThreadId: "thread:other",
  targetRunId: null,
  ...extra,
});
const two = [...turn, { dispatch: createCommand("thread:other", { title: "Other" }) }, later];
add("record", two, record());
add("record-wrong-node", two, record({ parentNodeId: "node:other" }));
add("record-wrong-run", two, record({ targetRunId: run(9, "thread:other") }));

const recover = (snooze) => ({
  limitRecovery: { runId: run(1), resetAt: "1970-01-01T01:00:02.000Z", autoResume: true, snooze },
});
add("recovery", limited, command("thread.metadata.update", recover(true)));
add("recovery-stale", finished, command("thread.metadata.update", recover(false)));
add("recovery-off", [...limited, step("thread.metadata.update", recover(true)), later], command("thread.metadata.update", recover(false)));

// The turn's root node, whose id upstream derives from the run's.
const root = "node:run:nO89HduUj5eJiNGYTHDJuT";
const delegate = {
  dispatch: {
    type: "delegated_task.request",
    commandId: "command:delegate",
    parentThreadId: threadId,
    parentRunId: run(1),
    parentNodeId: root,
    task: "Count the files",
    modelSelection: model,
    runtimeMode: "full-access",
    interactionMode: "default",
    createdBy: "agent",
    creationSource: "mcp",
  },
};
const delegated = [...turn, delegate, later];
const nativeChild = (status) => [
  ...turn,
  { emit: ["nativeChild", threadId, { child: "thread:native", status }] },
  { emit: ["turnCompleted", threadId] },
  { work: true },
  later,
];
for (const [kind, type, extra] of [
  ["archive", "thread.archive", {}],
  ["settle", "thread.settle", {}],
  ["snooze", "thread.snooze", { snoozedUntil: tomorrow }],
  ["delete", "thread.delete", {}],
]) {
  add(`${kind}-delegated`, delegated, command(type, extra));
  add(`${kind}-native-running`, nativeChild("running"), command(type, extra));
  add(`${kind}-native-done`, nativeChild("completed"), command(type, extra));
}

const behindLimit = [...limited, { dispatch: message(2, { dispatchMode: { type: "queue_after_active" } }) }, later];
add("snooze-behind-limit", behindLimit, command("thread.snooze", { snoozedUntil: tomorrow }));
add("settle-behind-limit", behindLimit, command("thread.settle"));
add("mark-unread-behind-limit", behindLimit, command("thread.mark-unread"));
add("recovery-past", [...limited, { advance: 7_200_000 }], command("thread.metadata.update", recover(true)));
add("recovery-settled", [...limited, step("thread.settle"), later], command("thread.metadata.update", recover(false)));
add("recovery-archived", [...limited, step("thread.archive"), later], command("thread.metadata.update", recover(false)));
add("snooze-recovery", [...limited, step("thread.metadata.update", recover(true)), later], command("thread.snooze", { snoozedUntil: tomorrow }));
add("settle-recovery", [...limited, step("thread.metadata.update", recover(true)), later], command("thread.settle"));
add("recovery-clear", [...limited, step("thread.metadata.update", recover(true)), later], command("thread.metadata.update", { limitRecovery: null }));

const backgroundOf = (kind, awaited) => [
  ...turn,
  {
    emit: [
      "backgroundTasks",
      threadId,
      [{ taskId: "task:one", kind, description: "Waiting", ...(awaited ? { awaited: true } : {}) }],
    ],
  },
  { emit: ["turnCompleted", threadId] },
  { work: true },
  later,
];
add("settle-command", backgroundOf("command", false), command("thread.settle"));
add("settle-command-awaited", backgroundOf("command", true), command("thread.settle"));

const attached = [
  ...fresh,
  {
    dispatch: message(1, {
      attachments: [{ type: "image", id: "attachment-one", name: "a.png", mimeType: "image/png", sizeBytes: 3 }],
    }),
  },
  later,
];
add("delete-attachment", attached, command("thread.delete"));
add("delete-twice", deleted, command("thread.delete"));

const preparing = [
  ...fresh,
  {
    dispatch: message(1, {
      dispatchMode: { type: "defer_start", workspaceStrategy: { type: "worktree", baseRef: "main" } },
    }),
  },
  later,
];
add("archive-preparing", preparing, command("thread.archive"));
add("settle-preparing", preparing, command("thread.settle"));
add("delete-preparing", preparing, command("thread.delete"));
add("archive-question", question, command("thread.archive"));
add("archive-twice-queued", [...queued, step("thread.archive"), later], command("thread.unarchive"));

const linkRequest = [
  ...turn,
  {
    emit: [
      "turnItem",
      threadId,
      { type: "link_request", id: "item:link", status: "waiting", title: null, reason: "To read the logs", linkStatus: "pending" },
    ],
  },
  { emit: ["turnCompleted", threadId] },
  { work: true },
  later,
];
add("archive-link-request", linkRequest, command("thread.archive"));
add("settle-link-request", linkRequest, command("thread.settle"));

const imported = createCommand(threadId, {
  importedNativeThread: {
    ref: { driver: "claudeAgent", nativeId: "00000000-0000-0000-0000-000000000001", strength: "strong" },
  },
});
add("create-imported", [project], imported);
// The provider thread of a deleted thread is taken over under a new id.
add(
  "create-imported-again",
  [project, { dispatch: { ...imported, commandId: "command:first", threadId: "thread:before" } }, later],
  imported,
);
add("create-review", [project], createCommand(threadId, {
  reviewPullRequest: { host: "github.com", repository: "owner/repo", number: 7, url: "https://github.com/owner/repo/pull/7" },
}));
add("create-grouped", [project], createCommand(threadId, { group: { id: "group-one", name: "One" } }));

// `thread.workspace.move`, which only the server sends. "/usr" stands for a
// folder that is there: upstream and the tests look for it.
const move = (worktreePath, extra = {}) =>
  command("thread.workspace.move", {
    projectId: "project:example",
    worktreePath,
    expectedProjectId: "project:example",
    expectedWorktreePath: null,
    ...extra,
  });
const inTree = [...finished, step("thread.metadata.update", { worktreePath: "/usr", branch: "feature/x" }), later];
add("move-new", fresh, move("/usr"));
add("move-finished", finished, move("/usr"));
add("move-running", turn, move("/usr"));
add("move-queued", queued, move("/usr"));
add("move-approval", approval, move("/usr"));
add("move-saving", [...turn, { emit: ["turnCompleted", threadId] }, later], move("/usr"));
add("move-back", inTree, move(null, { expectedWorktreePath: "/usr" }));
add("move-same", finished, move(null));
add("move-changed-meanwhile", finished, move("/usr", { expectedWorktreePath: "/elsewhere" }));
add("move-changed-project", finished, move("/usr", { expectedProjectId: "project:none" }));
add("move-no-folder", finished, move("/usr/no/such/folder"));
add("move-no-project", finished, move(null, { projectId: "project:none" }));
add("move-other-project", [{ project: "project:other" }, ...finished], move(null, { projectId: "project:other" }));
add("move-side-chat-project", [{ project: "project:other" }, ...sideChat], {
  ...move(null, { projectId: "project:other" }),
  threadId: "thread:side",
});
add("move-archived", archived, move("/usr"));
add("move-deleted", deleted, move("/usr"));

// An agent moves its own thread into a worktree it made: the follow-up is in
// the same command.
const handoff = (continuation) =>
  command("thread.metadata.update", {
    branch: "feature/x",
    worktreePath: "/usr",
    expectedWorktreePath: null,
    continuation: { messageId: "message:continuation", ...continuation },
  });
const text = { text: "Carry on in the worktree." };
const resume = (n = 1) => ({ resumeRunId: run(n) });
add("continue-new", fresh, handoff(text));
add("continue-finished", finished, handoff(text));
add("continue-running", turn, handoff(text));
add("continue-queued", queued, handoff(text));
add("continue-archived", archived, handoff(text));
add("continue-deleted", deleted, handoff(text));
add("continue-resume-running", turn, handoff(resume()));
add("continue-resume-finished", finished, handoff(resume()));
add("continue-resume-other-run", turn, handoff(resume(9)));
add("continue-resume-stopped", [...turn, step("run.interrupt", { runId: run(1) }), later], handoff(resume()));

// Thread groups: `thread.group.set`, with Labs → Thread groups on.
const groups = { settings: { threadGroupsEnabled: true }, reads: true };
const one = { id: "group-one", name: "One" };
const flask = { kind: "lucide", name: "flask-conical", color: "teal" };
const group = (value, extra = {}) => command("thread.group.set", { group: value, ...extra });
const grouped = (value = one, thread = threadId) =>
  [{ dispatch: command("thread.group.set", { threadId: thread, group: value, commandId: `command:group:${thread}` }) }, later];
add("group-set", fresh, group(one), groups);
add("group-set-icon", turn, group({ ...one, icon: flask }), groups);
add("group-off", fresh, group(one), { reads: true });
add("group-expected", fresh, group(one, { expectedGroup: one }), groups);
add("group-expected-null", [...fresh, ...grouped()], group(one, { expectedGroup: null }), groups);
add("group-same", [...fresh, ...grouped()], group(one, { expectedGroup: one }), groups);
add("group-rename", [...fresh, ...grouped()], group({ ...one, name: "Uno", icon: flask }, { expectedGroup: one }), groups);
add("group-keeps-no-icon", [...fresh, ...grouped({ ...one, icon: flask })], group(one), groups);
add("group-remove", [...fresh, ...grouped()], group(null), groups);
add("group-remove-none", fresh, group(null), groups);
add("group-monogram", fresh, group({ ...one, icon: { kind: "monogram", text: "क्षब", color: "red" } }), groups);
add("group-monogram-long", fresh, group({ ...one, icon: { kind: "monogram", text: "abc", color: "red" } }), groups);
add("group-archived", archived, group(one), groups);
add("group-deleted", deleted, group(one), groups);

// Joining a group that sleeps. `thread:other` and `thread:third` are its members.
const member = (thread, until = tomorrow) => [
  { dispatch: createCommand(thread) },
  later,
  ...grouped(one, thread),
  ...(until === null ? [] : [step("thread.snooze", { threadId: thread, snoozedUntil: until, commandId: `command:snooze:${thread}` }), later]),
];
const afterTomorrow = "1970-01-03T00:00:00.000Z";
add("group-join-asleep", [...fresh, ...member("thread:other")], group(one), groups);
add("group-join-latest", [...fresh, ...member("thread:other", afterTomorrow), ...member("thread:third")], group(one), groups);
// A thread that joins a sleeping group sleeps too, so the awake one is woken.
const wake = (thread) => [step("thread.unsnooze", { threadId: thread, reason: "user", commandId: `command:wake:${thread}` }), later];
add("group-join-one-awake", [...fresh, ...member("thread:other"), ...member("thread:third", null), ...wake("thread:third")], group(one), groups);
const settledMember = [
  ...member("thread:third", null),
  step("thread.settle", { threadId: "thread:third", commandId: "command:settle:third" }),
  later,
];
add("group-join-settled-member", [...fresh, ...member("thread:other"), ...settledMember], group(one), groups);
add("group-join-only-settled", [...fresh, ...settledMember], group(one), groups);
add("group-join-running", [...turn, ...member("thread:other")], group(one), groups);
add("group-join-queued", [...queued, ...member("thread:other")], group(one), groups);
add("group-join-approval", [...approval, ...member("thread:other")], group(one), groups);
add("group-join-question", [...question, ...member("thread:other")], group(one), groups);
add("group-join-failed", [...limited, ...member("thread:other")], group(one), groups);
add("group-join-pinned", [...fresh, step("thread.pin"), later, ...member("thread:other")], group(one), groups);
add("group-join-snoozed", [...fresh, step("thread.snooze", { snoozedUntil: afterTomorrow }), later, ...member("thread:other")], group(one), groups);
add("group-join-recovery", [...limited, step("thread.metadata.update", recover(false)), later, ...member("thread:other")], group(one), groups);

// Guest links. The commands that open and use one are the server's own.
const day = "1970-01-02T00:00:00.000Z";
const open = { shareId: "share-one", host: "guest.example.org", expiresAt: day };
const redeem = { shareId: "share-one", guestName: "Ada" };
const file = (id, sizeBytes = 10) => ({ type: "file", id, name: `${id}.txt`, mimeType: "text/plain", sizeBytes });
const submit = (n, extra = {}) => ({ shareId: "share-one", guestMessageId: `guest-message:${n}`, text: `Guest ${n}`, ...extra });
const guestStep = (what, extra, n = 0) => step(what, { ...extra, commandId: `command:guest:${what}:${n}` });
const opened = (before = fresh) => [...before, guestStep("thread.guest-share.open", open), later];
const joined = (before = fresh) => [...opened(before), guestStep("thread.guest-share.redeem", redeem), later];
const said = (n, extra) => [guestStep("thread.guest-message.submit", submit(n, extra), n), later];
const dismiss = (n) => [guestStep("thread.guest-message.dismiss", { guestMessageId: `guest-message:${n}` }, n), later];
const share = (what, name, before, extra) => add(`guest-${name}`, before, command(`thread.guest-share.${what}`, extra));
const guest = (what, name, before, extra) => add(`guest-${name}`, before, command(`thread.guest-message.${what}`, extra));
const waiting = [...joined(), ...said(1, { attachments: [file("file-one"), file("file-two")] })];

share("open", "open", fresh, open);
share("open", "open-running", turn, open);
share("open", "open-archived", archived, open);
share("open", "open-deleted", deleted, open);
share("open", "open-again", joined(), { ...open, shareId: "share-two" });
share("open", "open-waiting", waiting, { ...open, shareId: "share-two" });
share("open", "open-answered", [...waiting, ...dismiss(1)], { ...open, shareId: "share-two" });
share("redeem", "redeem", opened(), redeem);
share("redeem", "redeem-twice", joined(), { ...redeem, guestName: "Bob" });
share("redeem", "redeem-other", opened(), { ...redeem, shareId: "share-two" });
share("redeem", "redeem-none", fresh, redeem);
share("redeem", "redeem-expired", [...opened(), { advance: 86_400_000 }], redeem);
share("redeem", "redeem-last-moment", [...opened(), { advance: 86_397_999 }], redeem);
share("redeem", "redeem-archived", [...opened(), step("thread.archive"), later], redeem);
share("close", "close", joined());
share("close", "close-none", fresh);
share("close", "close-waiting", waiting);
share("close", "close-deleted", deleted);
guest("submit", "submit", joined(), submit(1));
guest("submit", "submit-files", joined(), submit(1, { text: "", attachments: [file("file-one")] }));
guest("submit", "submit-before-joining", opened(), submit(1));
guest("submit", "submit-other", joined(), submit(1, { shareId: "share-two" }));
guest("submit", "submit-expired", [...joined(), { advance: 86_400_000 }], submit(1));
guest("submit", "submit-fourth", [...joined(), ...said(1), ...said(2), ...said(3)], submit(4));
guest("submit", "submit-after-dismissing", [...joined(), ...said(1), ...said(2), ...said(3), ...dismiss(2)], submit(4));
const large = 20 * 1024 * 1024;
guest("submit", "submit-files-full", [...joined(), ...said(1, { attachments: [file("file-one", large - 10)] })], submit(2, { attachments: [file("file-two", 10)] }));
guest("submit", "submit-files-over", [...joined(), ...said(1, { attachments: [file("file-one", large - 9)] })], submit(2, { attachments: [file("file-two", 10)] }));
guest("submit", "submit-text-full", [...joined(), ...said(1, { attachments: [file("file-one", large)] })], submit(2));
guest("submit", "submit-settled", [...joined(), step("thread.settle"), later], submit(1));
const answered = Array.from({ length: 21 }, (_, n) => [...said(n + 1), ...dismiss(n + 1)]).flat();
guest("submit", "submit-many-answered", [...joined(), ...answered], submit(30));
guest("dismiss", "dismiss-many-answered", [...joined(), ...said(30), ...answered, ...said(31)], { guestMessageId: "guest-message:31" });
guest("dismiss", "dismiss", [...waiting, ...said(2)], { guestMessageId: "guest-message:1" });
guest("dismiss", "dismiss-twice", [...waiting, ...dismiss(1)], { guestMessageId: "guest-message:1" });
guest("dismiss", "dismiss-unknown", waiting, { guestMessageId: "guest-message:9" });
guest("dismiss", "dismiss-none", fresh, { guestMessageId: "guest-message:1" });
add("guest-archive", waiting, command("thread.archive"));
add("guest-archive-nothing-waits", joined(), command("thread.archive"));

// `linkedPullRequest`, which the web sends when a branch has a newer pull
// request in place of a merged or closed one. It stands beside the links.
const linked = (number, extra = {}) => ({
  projectId: "project:example",
  repository: "owner/repo",
  number,
  url: `https://github.com/owner/repo/pull/${number}`,
  ...extra,
});
const gitcafe = linked(3, { url: "https://Git.Cafe/owner/repo/pull/3?tab=files#top" });
const point = (linkedPullRequest) => command("thread.metadata.update", { linkedPullRequest });
const pointed = (linkedPullRequest, n = 0) => [
  step("thread.metadata.update", { linkedPullRequest, commandId: `command:pointed:${n}` }),
  later,
];
const pullRequest = (number) => ({ host: "github.com", repository: "owner/repo", number });
const linkStep = (number, extra = {}) => [
  step("thread.pull-request.link", {
    ...pullRequest(number),
    url: linked(number).url,
    source: "agent",
    repositoryWebUrl: "https://github.com/owner/repo",
    commandId: `command:link:${number}`,
    ...extra,
  }),
  later,
];
const watchStep = (number, watching) => [
  step("thread.pull-request.watch", {
    ...pullRequest(number),
    watching,
    commandId: `command:watch:${watching}:${number}`,
  }),
  later,
];
add("pr-set-new", fresh, point(linked(1)));
add("pr-set-running", turn, point(linked(1)));
add("pr-set-archived", archived, point(linked(1)));
add("pr-set-deleted", deleted, point(linked(1)));
add("pr-replace", [...fresh, ...pointed(linked(1))], point(linked(2)));
add("pr-again", [...fresh, ...pointed(linked(1))], point(linked(1)));
add("pr-remove", [...fresh, ...pointed(linked(1))], point(null));
add("pr-remove-none", fresh, point(null));
add("pr-beside-others", [...fresh, ...pointed(linked(1)), ...linkStep(9)], point(linked(2)));
add("pr-already-linked", [...fresh, ...linkStep(2)], point(linked(2)));
add("pr-watched", [...fresh, ...linkStep(2), ...watchStep(2, true)], point(linked(2)));
add("pr-watch-ended", [...fresh, ...linkStep(2), ...watchStep(2, true), ...watchStep(2, false)], point(linked(2)));
add("pr-gitcafe", fresh, point(gitcafe));
add("pr-gitcafe-replace", [...fresh, ...pointed(gitcafe)], point(linked(4)));
add("pr-with-title", fresh, command("thread.metadata.update", { title: "Renamed", linkedPullRequest: linked(1) }));

export default cases;
