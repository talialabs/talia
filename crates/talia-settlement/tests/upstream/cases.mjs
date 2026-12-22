// `thread.auto-settle` against upstream's orchestrator, for
// tools/upstream-decide. Run regenerate.sh after changing them. The clock
// starts at 1970-01-01T00:00:00Z.
const threadId = "thread:example";
const project = { project: "project:example" };

const create = {
  dispatch: {
    type: "thread.create",
    commandId: "command:create",
    threadId,
    projectId: "project:example",
    title: "Example",
    modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    createdBy: "user",
    creationSource: "web",
  },
};
const message = (n, mode = "start_immediately") => ({
  dispatch: {
    type: "message.dispatch",
    commandId: `command:message:${n}`,
    threadId,
    messageId: `message:${n}`,
    text: `Message ${n}`,
    attachments: [],
    dispatchMode: { type: mode },
    createdBy: "user",
    creationSource: "web",
  },
});
const command = (type, extra = {}) => ({
  type,
  commandId: "command:before",
  threadId,
  ...extra,
});
const emit = (name, ...args) => ({ emit: [name, threadId, ...args] });
const work = { work: true };
const minute = 60_000;

const running = [project, create, { advance: 1000 }, message(1), work, emit("turnRunning")];
const finished = [...running, emit("turnCompleted"), work, { advance: minute }];

/** What the sweep sends: `later` than the thread's last change unless told. */
const auto = (extra = {}) => ({
  type: "thread.auto-settle",
  commandId: "command:decide",
  threadId,
  snapshotAt: "1970-01-10T00:00:00.000Z",
  settledAt: "1970-01-01T00:00:01.000Z",
  ...extra,
});
const untimed = () => {
  const { settledAt: _, ...rest } = auto();
  return rest;
};

const settle = { dispatch: command("thread.settle") };
const unsettle = {
  dispatch: command("thread.unsettle", { commandId: "command:unsettle", reason: "user" }),
};
const snooze = {
  dispatch: command("thread.snooze", {
    commandId: "command:snooze",
    snoozedUntil: "1970-01-05T00:00:00.000Z",
  }),
};

export default [
  { name: "idle", prepare: finished, command: auto() },
  { name: "idle-without-time", prepare: finished, command: untimed() },
  {
    name: "changed",
    prepare: finished,
    command: auto({ snapshotAt: "1970-01-01T00:00:00.000Z" }),
  },
  { name: "settled", prepare: [...finished, settle], command: auto() },
  { name: "kept-active", prepare: [...finished, settle, unsettle], command: auto() },
  {
    name: "kept-active-snoozed",
    prepare: [...finished, settle, unsettle, snooze],
    command: auto(),
  },
  {
    name: "kept-active-snoozed-without-time",
    prepare: [...finished, settle, unsettle, snooze],
    command: untimed(),
  },
  {
    name: "kept-active-woken",
    prepare: [...finished, settle, unsettle, snooze, { advance: 6 * 24 * 60 * minute }],
    command: auto(),
  },
  { name: "snoozed", prepare: [...finished, snooze], command: auto() },
  {
    name: "waiting-for-a-question",
    prepare: [...running, emit("userInputRequest", { id: "request:1" })],
    command: auto(),
  },
  { name: "running", prepare: running, command: auto() },
  {
    name: "queued-run-may-start",
    prepare: [
      ...running,
      message(2, "queue_after_active"),
      emit("turnFailed", { message: "It broke." }),
      work,
      { advance: minute },
    ],
    command: auto(),
  },
  {
    name: "queued-run-long-held",
    prepare: [
      ...running,
      message(2, "queue_after_active"),
      emit("turnFailed", { message: "It broke." }),
      work,
      { advance: 3 * minute },
    ],
    command: auto(),
  },
  { name: "without-a-run", prepare: [project, create, { advance: minute }], command: auto() },
];
