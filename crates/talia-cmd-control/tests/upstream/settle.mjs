// `thread.background-work.settle` and `thread.interrupt.unresponsive`, the
// commands the server sends itself once it has asked an agent to stop.
import {
  approval,
  backgroundTasks,
  finished,
  interrupt,
  item,
  message,
  providerThread,
  providerTurn,
  run,
  running,
  threadId,
} from "./threads.mjs";

const settle = (extra = {}) => ({
  type: "thread.background-work.settle",
  commandId: "command:settle",
  threadId,
  providerThreadId: providerThread,
  providerTurnId: providerTurn,
  ...extra,
});

const unresponsive = (extra = {}) => ({
  type: "thread.interrupt.unresponsive",
  commandId: "command:unresponsive",
  threadId,
  providerThreadId: providerThread,
  providerTurnId: providerTurn,
  ...extra,
});

/** The running turn after Stop, before the agent says anything. */
const stopped = [...running, { advance: 1000 }, { dispatch: interrupt() }, { advance: 1000 }];
const interrupted = [...stopped, { emit: ["turnInterrupted", threadId] }, { work: true }];

const command = {
  id: "item:command",
  type: "command_execution",
  status: "running",
  input: "sleep 100",
};

const assistant = {
  emit: [
    "assistantSnapshot",
    threadId,
    { id: "message:assistant", text: "Working on", streaming: true },
  ],
};

const child = "thread:native-child";
const worker = (status, extra = {}) => ({
  emit: ["nativeChild", threadId, { child, status, ...extra }],
});
const subagent = (outcome, stoppedAt = "1970-01-01T00:00:09.000Z") =>
  settle({
    subagent: {
      id: `node:native:${child}`,
      stoppedAt,
      outcome: { completedAt: "1970-01-01T00:00:08.000Z", ...outcome },
    },
  });
const workerRunning = [...running, { advance: 1000 }, worker("running"), { advance: 10000 }];

export default [
  { name: "settle-running", prepare: stopped, command: settle() },
  { name: "settle-reason", prepare: stopped, command: settle({ reason: "Force stopped" }) },
  {
    name: "settle-approval",
    prepare: [...running, ...approval(), { dispatch: interrupt() }],
    command: settle(),
  },
  {
    name: "settle-streaming",
    prepare: [...running, assistant, item(command), { dispatch: interrupt() }],
    command: settle(),
  },
  { name: "settle-without-stop", prepare: running, command: settle() },
  { name: "settle-interrupted", prepare: interrupted, command: settle() },
  { name: "settle-finished", prepare: finished, command: settle() },
  {
    name: "settle-background",
    prepare: [
      ...running,
      item(command),
      { emit: ["turnCompleted", threadId] },
      { work: true },
      backgroundTasks,
    ],
    command: settle(),
  },
  {
    name: "settle-newer-run",
    prepare: [...interrupted, { dispatch: message(2) }, { work: true }],
    command: settle(),
  },
  {
    name: "settle-unknown-turn",
    prepare: stopped,
    command: settle({ providerTurnId: "provider-turn:none" }),
  },
  {
    name: "settle-native-child",
    prepare: [...running, worker("running"), { dispatch: interrupt() }],
    command: settle(),
  },
  {
    name: "settle-subagent",
    prepare: workerRunning,
    command: subagent({ status: "cancelled", result: null }),
  },
  {
    name: "settle-subagent-completed",
    prepare: workerRunning,
    command: subagent({ status: "completed", result: "All done" }),
  },
  {
    name: "settle-subagent-started-after",
    prepare: workerRunning,
    command: subagent({ status: "cancelled", result: null }, "1970-01-01T00:00:00.500Z"),
  },
  {
    name: "settle-subagent-ended",
    prepare: [...running, worker("completed", { result: "Done" })],
    command: subagent({ status: "cancelled", result: null }),
  },
  { name: "unresponsive-running", prepare: stopped, command: unresponsive() },
  {
    name: "unresponsive-twice",
    prepare: [...stopped, { dispatch: unresponsive({ commandId: "command:first" }) }],
    command: unresponsive(),
  },
  { name: "unresponsive-settled", prepare: interrupted, command: unresponsive() },
  { name: "unresponsive-without-stop", prepare: running, command: unresponsive() },
  {
    name: "unresponsive-unknown-turn",
    prepare: stopped,
    command: unresponsive({ providerTurnId: "provider-turn:none" }),
  },
];
