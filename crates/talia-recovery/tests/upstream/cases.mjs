// The states a server can stop in. Plain data; the steps are in generate.mjs.
const threadId = "thread:one";
const model = { instanceId: "claudeAgent", model: "claude-opus-5-5" };

const create = {
  dispatch: {
    type: "thread.create",
    commandId: "command:create",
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
};
const message = (n, more = {}) => ({
  dispatch: {
    type: "message.dispatch",
    commandId: `command:message:${n}`,
    threadId,
    messageId: `message:${n}`,
    text: `Message ${n}`,
    attachments: [],
    dispatchMode: { type: "start_immediately" },
    createdBy: "user",
    creationSource: "web",
    ...more,
  },
});
const emit = (name, ...args) => ({ emit: [name, threadId, ...args] });
const work = { work: true };
const wait = { advance: 1000 };

/** The agent works on the first message. */
const running = [create, message(1), work, emit("turnRunning"), wait];
/** With an answer, half of another one, and a command. */
const busy = [
  ...running,
  emit("assistantMessage", "Looking."),
  emit("assistantSnapshot", { id: "message:partial", text: "And th", streaming: true }),
  emit("commandItem", { id: "item:command", command: "sleep 100" }),
  wait,
];

export default [
  { name: "orderly-running", stop: "orderly", prepare: busy },
  {
    name: "orderly-running-no-continue",
    stop: "orderly",
    settings: { continueThreadsAfterServerUpdate: false },
    prepare: busy,
  },
];
