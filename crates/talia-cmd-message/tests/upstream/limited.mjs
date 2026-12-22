// The continuation the server sends by itself once a usage limit reset
// (`message.dispatch` with `usageLimitContinuationOfRunId`), for
// tools/upstream-decide. The clock starts at 1970-01-01T00:00:00Z.
const threadId = "thread:message";
const run = (n) => `run:thread:${encodeURIComponent(threadId)}:ordinal:${n}`;
const HOUR = 60 * 60 * 1000;

const thread = [
  { project: "project:message" },
  {
    dispatch: {
      type: "thread.create",
      commandId: "command:create",
      threadId,
      projectId: "project:message",
      title: "Limited",
      modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: null,
      createdBy: "user",
      creationSource: "web",
    },
  },
  { advance: 1000 },
];
const message = (n, over = {}) => ({
  type: "message.dispatch",
  commandId: `command:message:${n}`,
  threadId,
  messageId: `message:${n}`,
  text: `Message ${n}`,
  attachments: [],
  dispatchMode: { type: "start_immediately" },
  createdBy: "user",
  creationSource: "web",
  ...over,
});
const send = (n) => ({ dispatch: message(n) });
const work = { work: true };
const emit = (name, ...args) => ({ emit: [name, threadId, ...args] });
const hitsLimit = (resetInMs) => [
  work,
  emit("turnRunning"),
  emit("turnFailed", {
    message: "Usage limit reached.",
    class: "usage_limit",
    ...(resetInMs === undefined ? {} : { resetInMs }),
  }),
  work,
];
// The turn fails at 1 s and the limit resets an hour later.
const limited = [...thread, send(1), ...hitsLimit(HOUR)];
const reset = "1970-01-01T01:00:01.000Z";

const other = (type, over = {}) => ({
  dispatch: { type, commandId: `command:${type}`, threadId, ...over },
});
const arm = (commandId, n, resetAt, autoResume = true) => ({
  dispatch: {
    type: "thread.metadata.update",
    commandId,
    threadId,
    limitRecovery: { runId: run(n), resetAt, autoResume },
  },
});
const armed = [...limited, arm("command:arm", 1, reset)];
const later = { advance: 2 * HOUR };

const resume = (id, n, asked) => ({
  type: "message.dispatch",
  commandId: `limit-resume:${id}`,
  threadId,
  messageId: `limit-resume:${id}`,
  text: "Continue where you left off.",
  attachments: [],
  dispatchMode: { type: "start_immediately" },
  createdBy: "agent",
  creationSource: "server",
  usageLimitContinuationOfRunId: run(n),
  usageLimitRecoveryRequestId: asked,
});
const first = resume("1", 1, "command:arm");

// The continuation is refused by the limit too, with no later reset: it is
// tried again two minutes later.
const refusedAgain = [
  ...armed,
  later,
  { dispatch: first },
  ...hitsLimit(),
  arm("command:arm:2", 2, "1970-01-01T02:02:01.000Z"),
];

export default [
  { name: "limit-resume", prepare: [...armed, later], command: first },
  { name: "limit-resume-early", prepare: armed, command: first },
  {
    name: "limit-resume-other-request",
    prepare: [...armed, later],
    command: resume("1", 1, "command:before"),
  },
  { name: "limit-resume-not-armed", prepare: [...limited, later], command: first },
  {
    name: "limit-resume-off",
    prepare: [...limited, arm("command:arm", 1, reset, false), later],
    command: first,
  },
  {
    name: "limit-resume-snoozed",
    prepare: [
      ...armed,
      other("thread.snooze", { snoozedUntil: "1970-01-05T00:00:00.000Z" }),
      later,
    ],
    command: first,
  },
  {
    name: "limit-resume-settled",
    prepare: [...armed, other("thread.settle"), later],
    command: first,
  },
  {
    name: "limit-resume-archived",
    prepare: [...armed, other("thread.archive"), later],
    command: first,
  },
  {
    name: "limit-resume-after-a-turn",
    prepare: [
      ...armed,
      later,
      send(2),
      work,
      emit("turnRunning"),
      emit("turnCompleted"),
      work,
    ],
    command: first,
  },
  {
    name: "limit-resume-refused-again",
    prepare: [...refusedAgain, { advance: 3 * 60 * 1000 }],
    command: resume("2", 2, "command:arm:2"),
  },
  {
    name: "limit-resume-refused-again-early",
    prepare: [...refusedAgain, { advance: 60 * 1000 }],
    command: resume("2", 2, "command:arm:2"),
  },
];
