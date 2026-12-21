// The threads the cases of this crate start from. Plain data: nothing of
// upstream's is imported, so the case files stay readable without it.
export const threadId = "thread:control";
export const model = { instanceId: "claudeAgent", model: "claude-opus-5-5" };

export const project = { project: "project:control" };
export const create = {
  dispatch: {
    type: "thread.create",
    commandId: "command:create",
    threadId,
    projectId: "project:control",
    title: "Control",
    modelSelection: model,
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    createdBy: "user",
    creationSource: "web",
  },
};

export const message = (n, extra = {}) => ({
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

/** The ids upstream gives the thread's first turn; the same in every run. */
export const providerThread = "provider-thread:L4fudtakyAtlPJHpwdWdni";
export const providerTurn = "provider-turn:run-attempt:zRNlM0AQveIdtFtQAPnXay:1";

export const run = (ordinal) => `run:thread:${encodeURIComponent(threadId)}:ordinal:${ordinal}`;

export const interrupt = (extra = {}) => ({
  type: "run.interrupt",
  commandId: "command:interrupt",
  threadId,
  runId: run(1),
  ...extra,
});

export const stop = (extra = {}) => ({
  type: "thread.stop",
  commandId: "command:stop",
  threadId,
  ...extra,
});

/** A message sent, its turn still waiting to be started. */
export const starting = [project, create, { dispatch: message(1) }];
/** A turn the agent has reported as running. */
export const running = [...starting, { work: true }, { emit: ["turnRunning", threadId] }];
/** A turn that finished, and everything after it. */
export const finished = [
  ...running,
  { emit: ["assistantMessage", threadId, "Done"] },
  { emit: ["turnCompleted", threadId] },
  { work: true },
];

export const item = (value) => ({ emit: ["turnItem", threadId, value] });

export const approval = (id = "request:approval", extra = {}) => [
  { emit: ["approvalRequest", threadId, { id, ...extra.request }] },
  item({
    id: `item:${id}`,
    type: "approval_request",
    status: "waiting",
    requestId: id,
    requestKind: "command",
    prompt: "Run ls?",
    ...extra.item,
  }),
];

export const questions = [
  {
    id: "color",
    header: "Color",
    question: "Which color?",
    options: [
      { label: "Deep red", value: "red", description: "Warm" },
      { label: "Sea blue", value: "blue", description: "Cool" },
    ],
  },
  {
    id: "sizes",
    header: "Sizes",
    question: "Which sizes?",
    options: [
      { label: "Small", description: "S" },
      { label: "Large", description: "L" },
    ],
    multiSelect: true,
    required: false,
  },
  {
    id: "note",
    header: "Note",
    question: "Anything else?",
    options: [],
    required: false,
  },
];

/** A question the running turn asks and waits for. */
export const question = (id = "request:question", asked = questions) => [
  { emit: ["userInputRequest", threadId, { id }] },
  item({
    id: `item:${id}`,
    type: "user_input_request",
    status: "waiting",
    requestId: id,
    questions: asked,
  }),
];

/** Turns the pending question into one that is answered with a message. */
export const byMessage = {
  sql: `UPDATE orchestration_v2_projection_runtime_requests
    SET payload_json = json_set(payload_json, '$.responseCapability', json('{"type":"message"}'))`,
};

/** The provider thread now names a session this server does not hold. */
export const sessionGone = {
  sql: `UPDATE orchestration_v2_projection_provider_threads
    SET payload_json = json_set(payload_json, '$.providerSessionId', 'provider-session:gone')`,
};

/** Work the provider thread still has after its turn. */
export const backgroundTasks = {
  sql: `UPDATE orchestration_v2_projection_provider_threads
    SET payload_json = json_set(payload_json, '$.pendingBackgroundTasks',
      json('[{"taskId":"task:watch","kind":"background_task","description":"Watching"}]'))`,
};

export const respond = (extra = {}) => ({
  type: "runtime-request.respond",
  commandId: "command:respond",
  threadId,
  requestId: "request:question",
  ...extra,
});

/** Changes a field of the stored thread. */
export const threadSet = (path, value) => ({
  sql: `UPDATE orchestration_v2_projection_threads
    SET payload_json = json_set(payload_json, '$.${path}', json('${JSON.stringify(value)}'))`,
});

/** Changes how the pending request can be answered. */
export const capability = (value) => ({
  sql: `UPDATE orchestration_v2_projection_runtime_requests
    SET payload_json = json_set(payload_json, '$.responseCapability', json('${JSON.stringify(value)}'))`,
});
