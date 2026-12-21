// `run.interrupt`.
import {
  approval,
  create,
  interrupt,
  item,
  message,
  project,
  question,
  run,
  running,
  sessionGone,
  starting,
  finished,
  threadId,
  backgroundTasks,
} from "./threads.mjs";

const queued = [
  ...running,
  { dispatch: message(2, { dispatchMode: { type: "queue_after_active" } }) },
];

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

export default [
  { name: "interrupt-running", prepare: [...running, { advance: 1000 }], command: interrupt() },
  {
    name: "interrupt-reason",
    prepare: [...running, { advance: 1000 }],
    command: interrupt({ reason: "Changed my mind" }),
  },
  { name: "interrupt-starting", prepare: starting, command: interrupt() },
  {
    name: "interrupt-starting-reason",
    prepare: starting,
    command: interrupt({ reason: "Changed my mind" }),
  },
  { name: "interrupt-before-turn", prepare: [...starting, { work: true }], command: interrupt() },
  {
    name: "interrupt-preparing",
    prepare: [
      project,
      create,
      {
        dispatch: message(1, {
          dispatchMode: {
            type: "defer_start",
            workspaceStrategy: { type: "worktree", baseRef: "main" },
          },
        }),
      },
    ],
    command: interrupt(),
  },
  { name: "interrupt-approval", prepare: [...running, ...approval()], command: interrupt() },
  { name: "interrupt-question", prepare: [...running, ...question()], command: interrupt() },
  {
    name: "interrupt-twice",
    prepare: [...running, { dispatch: interrupt({ commandId: "command:first" }) }],
    command: interrupt(),
  },
  { name: "interrupt-finished", prepare: finished, command: interrupt() },
  { name: "interrupt-missing-run", prepare: running, command: interrupt({ runId: run(9) }) },
  {
    name: "interrupt-unsupported",
    providers: { claudeAgent: { capabilities: { turns: { supportsInterrupt: false } } } },
    prepare: running,
    command: interrupt(),
  },
  {
    name: "interrupt-dead-session",
    prepare: [...running, item(command), assistant, ...approval(), sessionGone],
    command: interrupt(),
  },
  {
    name: "interrupt-dead-session-question",
    prepare: [...running, ...question(), sessionGone],
    command: interrupt({ reason: "Gone" }),
  },
  { name: "interrupt-background", prepare: [...finished, backgroundTasks], command: interrupt() },
  {
    name: "interrupt-background-dead-session",
    prepare: [...finished, backgroundTasks, sessionGone],
    command: interrupt(),
  },
  {
    name: "interrupt-background-command",
    prepare: [
      ...running,
      item(command),
      { emit: ["turnCompleted", threadId] },
      { work: true },
    ],
    command: interrupt(),
  },
  { name: "interrupt-hold-queue", prepare: queued, command: interrupt({ holdQueue: true }) },
  { name: "interrupt-keep-queue", prepare: queued, command: interrupt() },
  {
    name: "interrupt-hold-starting",
    prepare: starting,
    command: interrupt({ holdQueue: true }),
  },
];
