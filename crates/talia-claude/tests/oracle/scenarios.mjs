// The cases of turns.mjs. `play` is what the fake CLI answers: for each process,
// for each prompt, a list of messages.
const init = {
  type: "system",
  subtype: "init",
  cwd: "/work",
  model: "claude-sonnet-4-6",
  tools: ["Bash", "Read"],
  mcp_servers: [],
  permissionMode: "bypassPermissions",
  slash_commands: [],
  claude_code_version: "2.1.353",
  uuid: "00000000-0000-4000-8000-000000000001",
};
const assistant = (n, content) => ({
  type: "assistant",
  uuid: `00000000-0000-4000-8000-0000000001${n}`,
  parent_tool_use_id: null,
  message: {
    id: `msg_${n}`,
    type: "message",
    role: "assistant",
    model: "claude-sonnet-4-6",
    content,
    stop_reason: null,
    usage: { input_tokens: 10, output_tokens: 5 },
  },
});
const say = (n, text) => assistant(n, [{ type: "text", text }]);
const result = (n, text) => ({
  type: "result",
  subtype: "success",
  uuid: `00000000-0000-4000-8000-0000000002${n}`,
  is_error: false,
  duration_ms: 10,
  duration_api_ms: 8,
  num_turns: 1,
  result: text,
  stop_reason: "end_turn",
  total_cost_usd: 0.01,
  usage: { input_tokens: 10, output_tokens: 5 },
  modelUsage: {},
  permission_denials: [],
});
/** What Claude says after it answered an interrupt. */
const interrupted = {
  interrupted: [
    {
      ...result(30),
      subtype: "error_during_execution",
      is_error: true,
      stop_reason: null,
      modelUsage: {
        "claude-sonnet-4-6": {
          inputTokens: 10,
          outputTokens: 7,
          cacheReadInputTokens: 0,
          cacheCreationInputTokens: 0,
          webSearchRequests: 0,
          costUSD: 0.01,
          contextWindow: 200000,
          maxOutputTokens: 32000,
        },
      },
      errors: [],
    },
  ],
};
const lifecycle = (state) => ({
  type: "command_lifecycle",
  uuid: "00000000-0000-4000-8000-000000000401",
  command_uuid: "{{prompt}}",
  state,
});
const answer = (n, text) => [init, say(n, text), result(n, text)];
const tool = [
  init,
  assistant(20, [
    { type: "tool_use", id: "toolu_1", name: "Bash", input: { command: "echo hi", description: "Say hi" } },
  ]),
  {
    type: "user",
    uuid: "00000000-0000-4000-8000-000000000301",
    parent_tool_use_id: null,
    message: {
      role: "user",
      content: [{ type: "tool_result", tool_use_id: "toolu_1", content: "hi", is_error: false }],
    },
    tool_use_result: { stdout: "hi", stderr: "", interrupted: false, isImage: false },
  },
  say(21, "It said hi."),
  result(20, "It said hi."),
];

/** The CLI says that the command of the call runs, which has printed this. */
const prints = (output, flags) => [
  { output, task: "bk1" },
  {
    type: "system",
    subtype: "task_started",
    uuid: "00000000-0000-4000-8000-000000000501",
    task_id: "bk1",
    tool_use_id: "toolu_1",
    description: "Say hi",
    task_type: "local_bash",
    ...flags,
  },
];
const printing = (flags) => [...tool.slice(0, 2), ...prints("hi\nho\n", flags), ...tool.slice(2)];

/** The command of the first call goes on after the turn, which says this. */
const inBackground = (said) => [
  init,
  assistant(20, [
    {
      type: "tool_use",
      id: "toolu_1",
      name: "Bash",
      input: { command: "make", description: "Build", run_in_background: true },
    },
  ]),
  { ...prints("", {}).at(-1), description: "Build" },
  {
    type: "system",
    subtype: "background_tasks_changed",
    uuid: "00000000-0000-4000-8000-000000000502",
    tasks: [{ task_id: "bk1", task_type: "local_bash", description: "Build" }],
  },
  {
    type: "user",
    uuid: "00000000-0000-4000-8000-000000000301",
    parent_tool_use_id: null,
    message: {
      role: "user",
      content: [
        {
          type: "tool_result",
          tool_use_id: "toolu_1",
          content: "Command running in background with ID: bk1",
          is_error: false,
        },
      ],
    },
    tool_use_result: { stdout: "", stderr: "", interrupted: false, backgroundTaskId: "bk1" },
  },
  say(21, said),
  result(20, said),
];
/** It ends between two turns, and Claude goes on by itself. */
const wakes = [
  { sleep: 600 },
  {
    type: "system",
    subtype: "background_tasks_changed",
    uuid: "00000000-0000-4000-8000-000000000503",
    tasks: [],
  },
  {
    type: "system",
    subtype: "task_notification",
    uuid: "00000000-0000-4000-8000-000000000504",
    task_id: "bk1",
    status: "completed",
    output_file: "",
    summary: "Build completed",
  },
  init,
  say(31, "It is built."),
  { ...result(31, "It is built."), origin: { kind: "task-notification" } },
];

const system = (n, line) => ({
  type: "system",
  uuid: `00000000-0000-4000-8000-0000000006${n}`,
  ...line,
});
const compacting = system("01", { subtype: "status", status: "compacting" });
const compacted = (outcome) => system("02", { subtype: "status", status: null, ...outcome });
const boundary = (metadata) =>
  system("03", {
    subtype: "compact_boundary",
    compact_metadata: { pre_tokens: 37296, post_tokens: 4835, duration_ms: 4005, ...metadata },
  });
const echo = (n, content, flags) => ({
  type: "user",
  uuid: `00000000-0000-4000-8000-0000000007${n}`,
  parent_tool_use_id: null,
  message: { role: "user", content },
  ...flags,
});
const summarised = echo("01", "This session is being continued. Summary: a greeting.", {
  isSynthetic: true,
  isReplay: false,
});
/** `/compact` answers itself: no model speaks. */
const compactResult = (text) => ({
  ...result(40, text),
  num_turns: 0,
  stop_reason: null,
  local_command: "compact",
  usage: { input_tokens: 0, output_tokens: 0 },
});
const compactSays = (text) => ({
  ...assistant(41, [{ type: "text", text }]),
  message: {
    ...assistant(41, [{ type: "text", text }]).message,
    model: "<synthetic>",
    usage: { input_tokens: 0, output_tokens: 0 },
  },
  local_command_source: `<local-command-stderr>${text}</local-command-stderr>`,
});
const compactsWell = [
  init,
  compacting,
  compacted({ compact_result: "success" }),
  boundary({ trigger: "manual" }),
  summarised,
  echo("02", "<local-command-stdout>Compacted </local-command-stdout>", { isReplay: true }),
  compactResult(""),
];
/** The five hour limit is used up. */
const limited = {
  type: "rate_limit_event",
  uuid: "00000000-0000-4000-8000-000000000901",
  rate_limit_info: { status: "rejected", rateLimitType: "five_hour", resetsAt: 1791991200 },
};
const compactFails = (error, ...before) => [
  init,
  ...before,
  compacting,
  compacted({ compact_result: "failed", compact_error: error }),
  compactSays(error),
  compactResult(""),
];
const limitHit = "Error during compaction: You've hit your session limit \u00b7 resets 5:20pm (Europe/Berlin).";
/** A line of a session's transcript. */
const line = (type, uuid, parentUuid, content, more) => ({
  type,
  uuid,
  parentUuid,
  isSidechain: false,
  message: { role: type, content },
  ...more,
});
const replied = (n, parent, text) => line("assistant", say(n, text).uuid, parent, [{ type: "text", text }]);
const asked = line("user", "00000000-0000-4000-8000-000000000c00", null, "Hello");
const written = [asked, replied(10, asked.uuid, "Working."), replied(12, say(10, "").uuid, "Done.")];
const after = written[2].uuid;
const typed = line("user", "00000000-0000-4000-8000-000000000c03", after, "Typed in terminal");
/** Two answers, then a transcript, then another turn. */
const warm = (name, lines, runs) => ({
  ...base,
  name,
  steps: [hello, { transcript: lines }, again()],
  play: runs,
});
const spoke = [init, say(10, "Working."), say(12, "Done."), result(12, "Done.")];
const stays = [[spoke, answer(11, "Hi again.")]];
const held = {
  "attachments/a-1.png": "not really a png",
  "attachments/a-2.pdf": "%PDF-1.4\n1 0 obj<</Type /Page>>endobj\n%%EOF\n",
};
const picture = { type: "image", id: "a-1", name: "one.png", mimeType: "image/png", sizeBytes: 16 };
const paper = { type: "file", id: "a-2", name: "two.pdf", mimeType: "application/pdf", sizeBytes: 48 };
/** Attachments, then a restart: what the conversation holds still counts. */
const holds = (name, pathsInBudget, first, after) => ({
  ...base,
  name,
  budgets: true,
  // The notes of each turn name the attached files by their path.
  pathsInBudget,
  files: held,
  steps: [
    { turn: { text: "Look", attachments: [picture, paper] } },
    { restart: { transcript: saved } },
    after,
  ],
  play: [[first], [answer(11, "Hi again.")]],
});
const autoCompacts = (more) => [
  init,
  compacting,
  compacted({ compact_result: "success" }),
  boundary({ trigger: "auto", ...more }),
  summarised,
  say(12, "On it."),
  result(12, "On it."),
];
const command = (name, tool, content, failed, outcome) => ({
  ...base,
  name,
  commands: true,
  play: [
    [
      [
        ...uses(tool, { command: "ls src/does-not-exist" }),
        {
          ...outcomeOf(content, failed)[0],
          tool_use_result: outcome,
        },
        ...outcomeOf(content, failed).slice(1),
      ],
    ],
  ],
});
const missed = "Exit code 2\nls: cannot access 'src/does-not-exist': No such file or directory";
const noon = [{ key: "time", text: "It is noon." }];
/** A turn with notes, then `compact`, then the same notes again. */
const compacts = (name, turn, play, more) => ({
  ...base,
  name,
  budgets: true,
  steps: [
    { turn: { text: "Hello", appContext: noon } },
    { turn: { text: "/compact", compact: true, ...turn } },
    again({ appContext: noon }),
  ],
  play: [[answer(10, "Hi."), play, answer(11, "Hi again.")]],
  ...more,
});

/** A line of the session's transcript. */
const savedLine = (n, parentUuid, type, message, more) => ({
  type,
  uuid: `00000000-0000-4000-8000-000000000${n}`,
  parentUuid,
  isSidechain: false,
  cwd: "<dir>/work",
  timestamp: "2026-01-01T00:00:00.000Z",
  ...(message && { message }),
  ...more,
});
const uuidOf = (n) => `00000000-0000-4000-8000-000000000${n}`;
/** One prompt and its answer; the answer has the id that `say` gives it. */
const exchange = (asked, parent, n, prompt, text) => [
  savedLine(asked, parent, "user", { role: "user", content: prompt }),
  savedLine(`1${n}`, uuidOf(asked), "assistant", {
    id: `msg_${n}`,
    type: "message",
    role: "assistant",
    model: "claude-sonnet-4-6",
    content: [{ type: "text", text }],
    stop_reason: "end_turn",
    usage: { input_tokens: 10, output_tokens: 5 },
  }),
];
const copiedTurn = exchange("801", null, 10, "Hello", "Hi.");
const laterTurn = exchange("802", uuidOf("110"), 11, "Again", "Hi again.");
/** What `/compact` writes to the copy. */
const summaryRows = [
  savedLine("901", null, "system", undefined, {
    subtype: "compact_boundary",
    content: "Conversation compacted",
    compactMetadata: { trigger: "manual", preTokens: 37296 },
  }),
  savedLine("902", uuidOf("901"), "user", { role: "user", content: "Summary: a greeting." }, {
    isCompactSummary: true,
  }),
];

/** A turn that left a command running. */
const backgroundTurn = [
  copiedTurn[0],
  savedLine("110", uuidOf("801"), "assistant", {
    ...copiedTurn[1].message,
    content: [{ type: "tool_use", id: "toolu_b", name: "Bash", input: {} }],
    stop_reason: "tool_use",
  }),
  savedLine(
    "803",
    uuidOf("110"),
    "user",
    { role: "user", content: [{ type: "tool_result", tool_use_id: "toolu_b", content: "Running." }] },
    { toolUseResult: { backgroundTaskId: "bk9", stdout: "" } },
  ),
  savedLine("112", uuidOf("803"), "assistant", {
    ...copiedTurn[1].message,
    id: "msg_12",
    content: [{ type: "text", text: "Started." }],
  }),
];
/** What a resumed CLI says first of a command of the session it came from. */
const inherited = {
  type: "system",
  subtype: "task_notification",
  uuid: "00000000-0000-4000-8000-000000000505",
  task_id: "bk9",
  tool_use_id: "toolu_b",
  status: "stopped",
  output_file: "",
  summary: "Stopped",
};
/** And what it writes to the copy instead of compacting it. */
const notice =
  "<task-notification>\n<task-id>bk9</task-id>\n<status>stopped</status>\n</task-notification>";
const queued = (operation, content) => ({
  type: "queue-operation",
  operation,
  ...(content && { content }),
});
const notifiedRows = [
  queued("enqueue", notice),
  queued("dequeue"),
  queued("enqueue", "/compact"),
  savedLine("950", uuidOf("110"), "user", { role: "user", content: notice }, {
    origin: { kind: "task-notification" },
    promptSource: "system",
    queueTranscriptOnly: true,
  }),
  queued("dequeue"),
];

const sonnet = { model: "claude-sonnet-4-6" };
/** A turn and what follows it, on a CLI for the session and one for its copy. */
const prepares = (name, steps, more) => ({
  ...base,
  name,
  backgroundCompaction: true,
  steps,
  play: [
    [answer(10, "Hi.")],
    [[{ rows: summaryRows }, ...compactsWell]],
    [answer(12, "Going on.")],
  ],
  ...more,
});
const fellBack = {
  type: "system",
  subtype: "model_refusal_fallback",
  original_model: "claude-sonnet-4-6",
  fallback_model: "claude-opus-4-6",
  content: "Switched to another model.",
  uuid: "00000000-0000-4000-8000-000000000501",
};
const fullAccess = { runtimeMode: "full-access", interactionMode: "default" };
const base = {
  title: "A thread",
  selection: sonnet,
  policy: fullAccess,
  steps: [{ turn: { text: "Hello" } }],
  play: [[answer(10, "Hi.")]],
};
const hello = { turn: { text: "Hello" } };
const again = (options) => ({ turn: { text: "Again", ...options } });
const twice = [[answer(10, "Hi."), answer(11, "Hi again.")]];
/** A turn, and a moment later what Claude thinks is said next. */
const suggests = (turn, ...suggestions) => [
  ...turn,
  { sleep: 100 },
  ...suggestions.map((suggestion, n) => ({
    type: "prompt_suggestion",
    uuid: `00000000-0000-4000-8000-0000000003${n}0`,
    suggestion,
  })),
];
const suggested = [
  [
    suggests(answer(10, "Hi."), "  Run the tests  "),
    // Nothing to offer: a lone dash, a report that imitates a task's or a pull
    // request's, and the text that stands for an upload.
    suggests(
      answer(11, "Hi again."),
      "-",
      "Delegated task one [done]",
      "Update on pull request #4: it failed",
      "Ultrathink: [User attached one or more files without additional text.",
      "Now ship it",
    ),
  ],
];
const restarted = [[answer(10, "Hi.")], [answer(11, "Hi again.")]];

/** What the server's own MCP endpoint expects of the thread's agent. */
const mcp = (n, capabilities = ["preview", "background-wait"]) => ({
  providerSessionId: `credential-${n}`,
  endpoint: "http://127.0.0.1:4000/mcp",
  authorizationHeader: `Bearer token-${n}`,
  capabilities,
});
const open = { sensitive: false };
const userTools = {
  servers: [
    {
      name: "files",
      transport: {
        type: "stdio",
        command: "files-mcp",
        args: ["--root", "/work"],
        env: [
          { name: "LEVEL", value: "debug", ...open },
          { name: "GONE", value: "", sensitive: true, valueRedacted: true },
        ],
      },
    },
    {
      name: "tickets",
      transport: {
        type: "http",
        url: "https://tickets.example/mcp",
        headers: [{ name: "X-Team", value: "one", ...open }],
        oauth: { clientId: "client-1", clientSecret: { value: "hush", sensitive: true } },
      },
    },
  ],
  disabledSkills: ["deploy"],
  disabledAgentMcpServers: ["b"],
  fingerprint: "1",
};

/** A row of a saved conversation. */
const row = (n, type, content, more = {}) => ({
  type,
  uuid: `00000000-0000-4000-8000-0000000009${n}0`,
  parentUuid: n === 1 ? null : `00000000-0000-4000-8000-0000000009${n - 1}0`,
  isSidechain: false,
  cwd: "/work",
  timestamp: `2026-10-01T00:00:0${n}.000Z`,
  message: { role: type, content, ...(type === "assistant" && { model: "claude-sonnet-4-6" }), ...more },
});
const saved = [
  row(1, "user", "Hello"),
  row(2, "assistant", [{ type: "text", text: "Let me" }]),
];
const stopped = [{ type: "text", text: "[Request interrupted by user]" }];
/** A session that was cut off, and what the next CLI is told to resume at. */
const cutOff = (name, rows) => {
  // Names, not ids, which are numbered as they come: the case is which one is named.
  const named = (uuid) => uuid && `message-${uuid.at(-2)}`;
  const transcript = rows.map((it) => ({ ...it, uuid: named(it.uuid), parentUuid: named(it.parentUuid) }));
  return {
    ...base,
    name: `resume after ${name}`,
    steps: [hello, { restart: { transcript } }, { turn: { text: "", resume: true } }],
    play: restarted,
  };
};
const run = row(1, "user", "Run the task");
const call = (n) => row(n, "assistant", [{ type: "tool_use", id: "pending", name: "Bash", input: {} }]);
const came = (n, id, content, failed = false) =>
  row(n, "user", [{ type: "tool_result", tool_use_id: id, content, is_error: failed }]);
const refused = "The user doesn't want to proceed with this tool use. STOP";
/** A steer Claude took while it worked, as it is saved. */
const taken = (n, prompt) => ({
  ...row(n, "user", ""),
  type: "attachment",
  message: undefined,
  attachment: { type: "queued_command", prompt, commandMode: "prompt" },
});
const resumed = (name, transcript) => ({
  ...base,
  name,
  steps: [hello, { restart: { transcript } }, { turn: { text: "", resume: true } }],
  play: restarted,
});

const supervised = { ...fullAccess, runtimeMode: "approval-required" };
const bash = { command: "rm -r build", description: "Remove the build" };
const wants = (name, input, more = {}) => ({
  subtype: "can_use_tool",
  tool_name: name,
  input,
  tool_use_id: "toolu_1",
  ...more,
});
const uses = (name, input) => [
  init,
  assistant(20, [{ type: "tool_use", id: "toolu_1", name, input }]),
];
const outcomeOf = (content, failed = false) => [
  {
    type: "user",
    uuid: "00000000-0000-4000-8000-000000000301",
    parent_tool_use_id: null,
    message: {
      role: "user",
      content: [{ type: "tool_result", tool_use_id: "toolu_1", content, is_error: failed }],
    },
  },
  say(21, "Done."),
  result(20, "Done."),
];
const pending = "runtime_request.updated pending";
/** Claude asks for a tool. `during` is what the person does. */
const asks = (name, request, during, more = {}) => ({
  ...base,
  policy: supervised,
  name,
  steps: [{ turn: { text: "Hello", during } }],
  play: [
    [
      [
        ...uses(request.tool_name, request.input),
        { ask: request },
        ...outcomeOf("ok", during[0]?.respond?.decision !== "accept"),
      ],
    ],
  ],
  ...more,
});
const answered = (name, request, respond, more) =>
  asks(name, request, [{ after: pending, respond }], more);
const suggestions = [
  {
    type: "addRules",
    rules: [{ toolName: "Bash", ruleContent: "rm:*" }],
    behavior: "allow",
    destination: "localSettings",
  },
  { type: "setMode", mode: "acceptEdits", destination: "session" },
];
const question = {
  questions: [
    {
      question: "Which one?",
      header: "Choice",
      multiSelect: true,
      options: [
        { label: "Red", description: "Like a rose" },
        { label: " Blue ", preview: "sky" },
        { description: "no label" },
      ],
    },
    { question: " And why? ", options: [] },
    { header: "nothing asked" },
  ],
};
const resumeDialog = {
  subtype: "request_user_dialog",
  dialog_kind: "resume_return",
  payload: { sessionAgeMinutes: 135.7, estimatedTokens: 123456.9 },
};
const dialog = (name, ask, during, settings = {}) => ({
  ...base,
  name,
  settings,
  steps: [{ turn: { text: "Hello", during } }],
  play: [[[{ ask }, ...answer(10, "Hi.")]]],
});

const working = "turn_item.updated assistant_message completed";

const said = (n) => `00000000-0000-4000-8000-0000000001${n}`;
const entry = (uuid, parentUuid, more = {}) => ({ type: "assistant", uuid, parentUuid, ...more });
const memory = "home/.claude/projects/-notes/memory";
/** A chain of entries that write files, starting after `parent`. */
const writes = (parent, prefix, results) => {
  const uuid = (at) => `00000000-0000-4000-8000-00000000${prefix}${String(at).padStart(2, "0")}`;
  return results.map(([file, more], at) => ({
    ...entry(uuid(at), at === 0 ? parent : uuid(at - 1)),
    type: "user",
    toolUseResult: { filePath: `<dir>/${file}`, ...more },
  }));
};
const stamped = (text, time) => `---\nname: note\nmodified: ${time}\n---\n${text}`;
const plain = (text) => `---\nname: note\n---\n${text}`;
const kept = [[`${memory}/kept.md`, { originalFile: null, content: "of the first turn" }]];
const removed = [
  [`${memory}/new.md`, { originalFile: null, content: "new" }],
  [`${memory}/twice.md`, { originalFile: stamped("one", "1"), oldString: "one", newString: "two $&" }],
  [`${memory}/twice.md`, { originalFile: stamped("two $&", "2"), content: stamped("three", "2") }],
  [`${memory}/stamped.md`, { originalFile: null, content: plain("no stamp yet") }],
  [`${memory}/all.md`, { originalFile: "a b a", oldString: "a", newString: "c", replaceAll: true }],
  [`${memory}/changed.md`, { originalFile: "before", content: "after" }],
  [`${memory}/between.md`, { originalFile: "first", content: "second" }],
  [`${memory}/between.md`, { originalFile: "of another session", content: "third" }],
  [`${memory}/gone.md`, { originalFile: "was here", content: "and removed" }],
  [`${memory}/../secret.md`, { originalFile: "outside", content: "not a note" }],
  ["work/readme.md", { originalFile: "old readme", content: "new readme" }],
  [`${memory}/odd.md`, { originalFile: 1, content: "odd" }],
];
const notes = {
  [`${memory}/kept.md`]: "of the first turn",
  [`${memory}/new.md`]: "new",
  [`${memory}/twice.md`]: stamped("three", "3"),
  [`${memory}/stamped.md`]: stamped("no stamp yet", "3"),
  [`${memory}/all.md`]: "c b c",
  [`${memory}/changed.md`]: "after, and by a person",
  [`${memory}/between.md`]: "third",
  "home/.claude/projects/-notes/secret.md": "not a note",
  "work/readme.md": "new readme",
  [`${memory}/odd.md`]: "odd",
};
/** What Claude leaves of two turns that end with `say(10)` and `say(11)`. */
const firstTurn = writes(null, "0a", kept);
const secondTurn = writes(said(10), "0b", removed);
const twoTurns = [
  { type: "summary", summary: "no entry" },
  ...firstTurn,
  entry(said(10), firstTurn.at(-1).uuid),
  ...secondTurn,
  { ...entry("00000000-0000-4000-8000-000000000b99", said(10)), isSidechain: true },
  entry(said(11), secondTurn.at(-1).uuid),
];
const other = "00000000-0000-4000-8000-0000000c0001";
const third = "00000000-0000-4000-8000-0000000c0002";
// Not in the form of an id, so that the fixture shows which one was taken.
const copied = "the copy";
const from = (sessionId, messageUuid) => ({ forkedFrom: { sessionId, messageUuid } });
/** Two turns as Claude writes them down. */
const talk = [
  ["user", "00000000-0000-4000-8000-000000000001", "Hello"],
  ["assistant", said(10), [{ type: "text", text: "Hi." }]],
  ["user", "00000000-0000-4000-8000-000000000002", "Again"],
  ["assistant", said(11), [{ type: "text", text: "Hi again." }]],
].map(([type, uuid, content], at, all) => ({
  ...entry(uuid, at === 0 ? null : all[at - 1][1]),
  type,
  timestamp: "2026-01-02T03:04:05.000Z",
  message: { role: type, content },
}));
const forks = (name, fork) => ({
  ...base,
  name,
  steps: [hello, again(), { fork }, { turn: { text: "Otherwise", nativeThreadHasTurns: false } }],
  play: [twice[0], [answer(14, "Fine.")]],
});
const lines = (entries) => entries.map((it) => `${JSON.stringify(it)}\n`).join("");
const silent = [init, result(12, "")];
const thrice = [[answer(10, "Hi."), silent, answer(11, "Hi again.")]];
const skillFiles = {
  "home/.claude/skills/review/SKILL.md": "---\ndescription: Reads a diff\n---\nRead it.\n",
  "work/.claude/skills/ship/SKILL.md": "---\ndisable-model-invocation: true\n---\nShip it.\n",
  "attachments/a-1.png": "not really a png",
};
const skilled = (name, turn) => ({ ...base, name, files: skillFiles, steps: [{ turn }] });
/** The turn ends without a steer. */
const unread = [[[init, say(10, "Working."), { sleep: 700 }, result(10, "Working.")]]];
/** Claude Code that names the prompts it reads. */
const capable = { ...init, capabilities: ["msg_lifecycle_v1"], user_message_uuids: ["{{prompt}}"] };
/** A turn that says "Working.", then gets the steer and answers it. */
const steered = (name, steer, { turn, ...more } = {}) => ({
  ...base,
  name,
  // `pathsInBudget`: how many paths into the case's folder the budget counts.
  budgets: true,
  steps: [{ turn: { text: "Hello", ...turn, during: [{ after: working, steer }] } }],
  play: [
    [
      [init, say(10, "Working.")],
      [lifecycle("queued"), lifecycle("started"), say(11, "One, two, three."), result(11, "One, two, three.")],
    ],
  ],
  ...more,
});

/** An MCP server of Claude's asks the person something. */
const serverWants = (more = {}) => ({
  subtype: "elicitation",
  mcp_server_name: "tickets",
  message: "Create the ticket?",
  mode: "form",
  requested_schema: { type: "object", properties: {} },
  ...more,
});
const fields = (properties, more = {}) => serverWants({ requested_schema: { type: "object", properties, ...more } });
const forSession = fields({ answer: { type: "string", enum: ["once", "session"] } });
const ticket = () => uses("mcp__tickets__create", { title: "A ticket" });
const serverAsks = (name, asks, during, more = {}) => ({
  ...base,
  name: `server asks: ${name}`,
  steps: [{ turn: { text: "Hello", during } }],
  play: [[[...ticket(), ...asks.map((ask) => ({ ask })), ...outcomeOf("ok")]]],
  ...more,
});
const says = (...decisions) => decisions.map((decision) => ({ after: pending, respond: { decision } }));

/** The server stops while the person is still asked, and the conversation goes on. */
const openAtRestart = (name, request) => ({
  ...base,
  policy: supervised,
  name: `${name} open at a restart`,
  steps: [
    { turn: { text: "Hello", leave: pending } },
    {
      restart: {
        transcript: [
          row(1, "user", "Hello"),
          row(2, "assistant", [{ type: "tool_use", id: "toolu_1", name: request.tool_name, input: request.input }]),
        ],
      },
    },
    again(),
  ],
  play: [[[...uses(request.tool_name, request.input), { ask: request }]], [answer(11, "Hi again.")]],
});

/**
 * Claude goes on by itself when the command has ended, and asks before it does
 * more: `after` so many milliseconds, by when the server may have its turn.
 */
const wakesAsking = (after) => [
  ...wakes.slice(0, 4),
  ...(after > 0 ? [{ sleep: after }] : []),
  assistant(30, [{ type: "tool_use", id: "toolu_2", name: "Bash", input: bash }]),
  { ask: wants("Bash", bash, { tool_use_id: "toolu_2" }) },
  {
    type: "user",
    uuid: "00000000-0000-4000-8000-000000000302",
    parent_tool_use_id: null,
    message: { role: "user", content: [{ type: "tool_result", tool_use_id: "toolu_2", content: "ok" }] },
  },
  ...wakes.slice(4),
];
const asksOnWaking = (name, after, during) => ({
  ...base,
  policy: supervised,
  name,
  steps: [hello, { turn: { text: "Build completed", wakes: true, during } }],
  play: [[[...inBackground("Started."), ...wakesAsking(after)]]],
});

export const scenarios = [
  openAtRestart("a permission", wants("Bash", bash)),
  openAtRestart("questions", wants("AskUserQuestion", question)),
  asksOnWaking("a permission asked in a turn Claude started", 1500, [
    { after: pending, respond: { decision: "accept" } },
  ]),
  // Nobody is asked: the server has no turn yet.
  asksOnWaking("a permission asked before the server has Claude's own turn", 0, []),
  // Claude has named a prompt before, so the answer is held until it names this
  // one, which it does only after the permission.
  {
    ...base,
    policy: supervised,
    name: "a permission asked before Claude names the prompt",
    steps: [hello, again({ during: [{ after: pending, respond: { decision: "accept" } }] })],
    play: [
      [
        [init, { ...say(10, "One."), user_message_uuid: "{{prompt}}" }, { ...result(10, "One."), user_message_uuid: "{{prompt}}" }],
        [...uses("Bash", bash).slice(1), { ask: wants("Bash", bash) }, ...outcomeOf("ok")],
      ],
    ],
  },
  {
    ...base,
    name: "a path at the start of a message",
    steps: [
      { turn: { text: "/review /private/traces", appContext: noon } },
      { turn: { text: "/private/traces", appContext: noon } },
    ],
    play: twice,
  },
  { ...base, name: "text" },
  { ...base, name: "tool", play: [[tool]] },
  { ...base, name: "two turns", steps: [hello, again()], play: twice },
  // The message Claude predicts comes after the result; `suggestions` is the
  // server's setting.
  { ...base, name: "suggestion", suggestions: true, steps: [hello, again()], play: suggested },
  { ...base, name: "suggestion switched off", play: [suggested[0].slice(0, 1)] },
  { ...base, name: "approval required", policy: { ...fullAccess, runtimeMode: "approval-required" } },
  { ...base, name: "accept edits", policy: { ...fullAccess, runtimeMode: "auto-accept-edits" } },
  { ...base, name: "plan", policy: { ...fullAccess, interactionMode: "plan" } },
  {
    ...base,
    name: "options",
    selection: {
      model: "claude-opus-4-6",
      options: [
        { id: "effort", value: "max" },
        { id: "fastMode", value: true },
        { id: "contextWindow", value: "1m" },
      ],
    },
  },
  {
    ...base,
    name: "no thinking",
    selection: { model: "claude-haiku-4-5", options: [{ id: "thinking", value: false }] },
  },
  {
    ...base,
    name: "ultrathink",
    selection: { ...sonnet, options: [{ id: "effort", value: "ultrathink" }] },
  },
  {
    ...base,
    name: "settings",
    settings: {
      autoCompactWindow: "300000",
      launchArgs: "--verbose --add-dir ../other --append-system-prompt 'Be brief.'",
    },
    environment: { T3CODE_THREAD_ID: "stale", CLAUDE_CODE_TASK_LIST_ID: " mine " },
    files: {
      "home/.claude/settings.json": JSON.stringify({ env: { FROM_USER: "1" }, model: "opus" }),
    },
  },
  {
    ...base,
    name: "workspace",
    policy: {
      ...fullAccess,
      workspace: {
        folders: [{ name: "api", path: "/repos/api", isGitRepository: true }],
        extraRoots: ["/repos/api"],
      },
    },
  },
  {
    ...base,
    name: "attachments",
    files: { "attachments/a-1.png": "not really a png", "attachments/a-2.txt": "some text\n" },
    steps: [
      {
        turn: {
          text: "Look",
          attachments: [
            { type: "image", id: "a-1", name: "one.png", mimeType: "image/png", sizeBytes: 16 },
            { type: "file", id: "a-2", name: "two.txt", mimeType: "text/plain", sizeBytes: 10 },
          ],
        },
      },
    ],
  },
  {
    ...base,
    name: "context",
    steps: [
      { turn: { text: "Hello", appContext: [{ key: "time", text: "It is noon." }] } },
      again({ appContext: [{ key: "time", text: "It is noon." }, { key: "place", text: "Here." }] }),
    ],
    play: twice,
  },
  {
    ...base,
    name: "slash command",
    steps: [{ turn: { text: "/review the diff" } }],
  },
  skilled("skill", { text: "$review the diff" }),
  skilled("skill in the middle", { text: "Please $review the diff" }),
  skilled("skills of a person", { text: "$ship, then $review it" }),
  skilled("skill that is not there", { text: "$nothing to do" }),
  skilled("skill in a goal", { text: "/goal ship it with $review" }),
  skilled("skill with notes", { text: "$review", appContext: [{ key: "time", text: "It is noon." }] }),
  skilled("skill with a file", {
    text: "Look, $review it",
    attachments: [
      { type: "image", id: "a-1", name: "one.png", mimeType: "image/png", sizeBytes: 16 },
    ],
  }),
  skilled("skill in the history", {
    text: "User: 数 $review\n\nNow $ship it ",
    inlineContextLength: 17,
  }),
  skilled("skill only in the history", {
    text: "User: 数 $review\n\nNow ship it",
    inlineContextLength: 17,
  }),
  {
    ...base,
    name: "other model",
    steps: [hello, again({ selection: { model: "claude-opus-4-6" } })],
    play: twice,
  },
  {
    ...base,
    name: "other effort",
    selection: { ...sonnet, options: [{ id: "effort", value: "low" }] },
    steps: [hello, again({ selection: { ...sonnet, options: [{ id: "effort", value: "high" }] } })],
    play: twice,
  },
  {
    ...base,
    name: "thinking off later",
    selection: { model: "claude-haiku-4-5" },
    steps: [
      hello,
      again({ selection: { model: "claude-haiku-4-5", options: [{ id: "thinking", value: false }] } }),
    ],
    play: restarted,
  },
  {
    ...base,
    name: "plan later",
    steps: [hello, again({ policy: { interactionMode: "plan" } })],
    play: restarted,
  },
  {
    ...base,
    name: "interrupt during text",
    steps: [
      {
        turn: {
          text: "Hello",
          during: [{ after: "turn_item.updated assistant_message completed", interrupt: {} }],
        },
      },
      again(),
    ],
    play: [[[interrupted, init, say(10, "Let me")]], [answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "interrupt before an answer is complete",
    steps: [
      {
        turn: {
          text: "Hello",
          during: [{ after: "provider_session.updated ready", interrupt: {} }],
        },
      },
      again(),
    ],
    // As claude 2.1.353 says it: the turn used nothing, the model did.
    play: [
      [
        [
          {
            interrupted: [
              { ...interrupted.interrupted[0], usage: { input_tokens: 0, output_tokens: 0 } },
            ],
          },
          init,
        ],
      ],
      [answer(11, "Hi again.")],
    ],
  },
  {
    ...base,
    name: "interrupt without a result",
    steps: [
      {
        turn: {
          text: "Hello",
          during: [
            {
              after: "turn_item.updated assistant_message completed",
              interrupt: { silent: true },
            },
          ],
        },
      },
      again(),
    ],
    play: [[[init, say(10, "Let me")]], [answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "interrupt before the first line",
    // Upstream may send the interrupt before the prompt.
    anyOrder: true,
    steps: [
      { turn: { text: "Hello", during: [{ after: "provider_turn.updated running", interrupt: { silent: true } }] } },
      again(),
    ],
    play: [[[]], [answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "interrupt during a tool",
    steps: [
      {
        turn: {
          text: "Hello",
          during: [{ after: "turn_item.updated command_execution running", interrupt: {} }],
        },
      },
      again(),
    ],
    play: [[[interrupted, ...tool.slice(0, 2)]], [answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "interrupt of an ended turn",
    steps: [hello, { interrupt: {} }, { interrupt: { restart: true } }, again()],
    play: restarted,
  },
  {
    ...base,
    name: "dies during text",
    steps: [hello, again()],
    play: [[[init, say(10, "Let me"), { exit: 1 }]], [answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "dies before the first line",
    steps: [hello, again()],
    play: [[[{ stderr: "something private\n" }, { exit: 3 }]], [answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "refuses to run as root",
    play: [
      [
        [
          {
            stderr:
              "--dangerously-skip-permissions cannot be used with root/sudo privileges for security reasons\n",
          },
          { exit: 1 },
        ],
      ],
    ],
  },
  {
    ...base,
    name: "ends without a result",
    steps: [hello, again()],
    play: [[[init, say(10, "Let me"), { exit: 0 }]], [answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "killed during a tool",
    steps: [hello, again()],
    play: [[[...tool.slice(0, 2), { kill: "SIGKILL" }]], [answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "dies between turns",
    steps: [hello, again()],
    play: [[[...answer(10, "Hi."), { exit: 1 }]], [answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "restart",
    steps: [hello, { restart: { transcript: saved } }, again()],
    play: restarted,
  },
  {
    ...base,
    name: "restart without a transcript",
    steps: [hello, { restart: {} }, again()],
    play: restarted,
  },
  {
    ...base,
    name: "restart with an empty transcript",
    steps: [hello, { restart: { transcript: [] } }, again()],
    play: restarted,
  },
  {
    ...base,
    name: "conversation not found",
    steps: [hello, { restart: { transcript: saved } }, again(), again()],
    play: [
      [answer(10, "Hi.")],
      [
        [
          {
            ...result(12, ""),
            subtype: "error_during_execution",
            is_error: true,
            errors: ["No conversation found with session ID: x"],
          },
          { exit: 1 },
        ],
      ],
      [answer(13, "Hi.")],
    ],
  },
  resumed("resume turn", saved),
  resumed("resume turn after an interrupt", [...saved, row(3, "user", stopped)]),
  resumed("resume turn after an interrupted tool", [
    ...saved,
    row(3, "assistant", [{ type: "tool_use", id: "toolu_9", name: "Bash", input: { command: "ls" } }]),
    row(4, "user", [
      {
        type: "tool_result",
        tool_use_id: "toolu_9",
        is_error: true,
        content: "The user doesn't want to proceed with this tool use. The tool use was rejected.",
      },
    ]),
    row(5, "user", [{ type: "text", text: "[Request interrupted by user for tool use]" }]),
  ]),
  resumed("resume turn after a failed request", [
    ...saved,
    row(3, "assistant", [{ type: "text", text: "API Error: 500" }], { model: "<synthetic>" }),
  ]),
  {
    ...base,
    name: "resume turn in the same session",
    steps: [
      { turn: { text: "Hello" } },
      { turn: { text: "", resume: true } },
    ],
    play: [[[init, say(10, "Let me"), { exit: 1 }]], [answer(11, "Hi again.")]],
  },
  // Claude says "Working." and gets the steer while it goes on.
  steered("steer", { text: "And count to three" }),
  steered("steer that waits for its own turn", { text: "/usage" }, {
    play: [[[init, say(10, "Working.")], [lifecycle("queued"), lifecycle("discarded"), result(11)]]],
  }),
  steered("steer with a path", { text: "/etc/hosts\nis the file" }),
  steered("steer with a slash later", { text: "/usage of a/b" }),
  steered("steer that thinks more", { text: "Think" }, {
    selection: { model: "claude-sonnet-4-6", options: [{ id: "effort", value: "ultrathink" }] },
  }),
  steered(
    "steer with files",
    {
      text: "Look",
      attachments: [
        { type: "image", id: "a-1", name: "one.png", mimeType: "image/png", sizeBytes: 16 },
      ],
    },
    { files: { "attachments/a-1.png": "not a picture" }, pathsInBudget: 1 },
  ),
  steered("steer with a skill", { text: "Then $review it" }, { files: skillFiles, play: unread }),
  steered("steer with a skill that is not there", { text: "Then $nothing" }, { files: skillFiles }),
  steered("steer with an unreadable file", {
    text: "Look",
    attachments: [{ type: "image", id: "a-9", name: "one.png", mimeType: "image/png", sizeBytes: 16 }],
  }, {
    play: [[[init, say(10, "Working."), { sleep: 700 }, result(10, "Working.")]]],
  }),
  steered("steer with notes", {
    text: "Look",
    appContext: [{ key: "board", text: "Two cards" }, { key: "map", text: "Zoomed" }],
  }, { turn: { appContext: [{ key: "board", text: "Two cards" }] } }),
  steered("steer with another effort", {
    text: "Harder",
    selection: { ...sonnet, options: [{ id: "effort", value: "high" }] },
  }, { selection: { ...sonnet, options: [{ id: "effort", value: "low" }] } }),
  steered("steer with another model", { text: "Harder", selection: { model: "claude-opus-4-6" } }),
  steered("steer with the same model", { text: "Harder", selection: sonnet }),
  steered("steer with a refused model", { text: "Harder", selection: { model: "claude-opus-4-6" } }, {
    play: [
      [[init, { refuse: "set_model" }, say(10, "Working."), { sleep: 700 }, result(10, "Working.")]],
    ],
  }),
  {
    ...base,
    name: "steer of an ended turn",
    steps: [hello, { steer: { text: "Too late" } }],
  },
  {
    ...base,
    name: "steer that nobody read before the stop",
    // Upstream may write the interrupt before the steer.
    anyOrder: true,
    steps: [
      { turn: { text: "Hello", during: [{ after: working, steer: { text: "Read this" } }, { interrupt: {} }] } },
    ],
    play: [[[interrupted, capable, say(10, "Working.")], [lifecycle("queued")]]],
  },
  {
    ...base,
    name: "steer that comes again before the stop",
    anyOrder: true,
    steps: [
      {
        turn: {
          text: "Hello",
          during: [
            { after: working, steer: { text: "Read this", requeuedIfUnread: true } },
            { interrupt: {} },
          ],
        },
      },
    ],
    play: [[[interrupted, capable, say(10, "Working.")], [lifecycle("queued")]]],
  },
  {
    ...base,
    name: "steer during a command",
    // Upstream waits three seconds before it moves the command.
    takesTime: true,
    steps: [
      {
        turn: {
          text: "Hello",
          during: [
            { after: "turn_item.updated command_execution running", steer: { text: "And then?" } },
          ],
        },
      },
      again(),
    ],
    play: [
      [
        [{ moved: [tool[2], lifecycle("started"), ...tool.slice(3)] }, ...tool.slice(0, 2)],
        [lifecycle("queued")],
        answer(11, "Hi again."),
      ],
    ],
  },
  {
    ...base,
    name: "steer before a command",
    takesTime: true,
    steps: [{ turn: { text: "Hello", during: [{ after: working, steer: { text: "And then?" } }] } }],
    play: [
      [
        [{ moved: tool.slice(2) }, init, say(10, "Working.")],
        [lifecycle("queued"), ...tool.slice(1, 2)],
      ],
    ],
  },
  {
    ...base,
    name: "selection of an idle session",
    selection: { ...sonnet, options: [{ id: "effort", value: "low" }] },
    steps: [
      hello,
      { select: { ...sonnet, options: [{ id: "effort", value: "high" }] } },
      { select: { ...sonnet, options: [{ id: "effort", value: "high" }] } },
      { select: { model: "claude-opus-4-6", options: [{ id: "effort", value: "high" }] } },
      again({ selection: { model: "claude-opus-4-6", options: [{ id: "effort", value: "high" }] } }),
    ],
    play: twice,
  },
  {
    ...base,
    name: "selection without a session",
    steps: [{ select: { model: "claude-opus-4-6" } }, { title: "Another name" }, hello],
  },
  {
    ...base,
    name: "selection during a turn",
    selection: { ...sonnet, options: [{ id: "effort", value: "low" }] },
    steps: [
      {
        turn: {
          text: "Hello",
          during: [
            { after: working, select: { ...sonnet, options: [{ id: "effort", value: "high" }] } },
            { select: { model: "claude-opus-4-6", options: [{ id: "effort", value: "high" }] } },
            { title: "Another name" },
          ],
        },
      },
      { title: "Another name" },
      { title: "A third name" },
    ],
    play: [[[init, say(10, "Working."), { sleep: 700 }, result(10, "Working.")]]],
  },
  {
    ...base,
    name: "selection taken back during a turn",
    steps: [
      {
        turn: {
          text: "Hello",
          during: [{ after: working, select: { model: "claude-opus-4-6" } }, { select: sonnet }],
        },
      },
    ],
    play: [[[init, say(10, "Working."), { sleep: 700 }, result(10, "Working.")]]],
  },
  {
    ...base,
    name: "selection that is refused",
    selection: { ...sonnet, options: [{ id: "effort", value: "low" }] },
    steps: [
      hello,
      { select: { ...sonnet, options: [{ id: "effort", value: "high" }] } },
      again({ selection: { ...sonnet, options: [{ id: "effort", value: "high" }] } }),
    ],
    play: [[[...answer(10, "Hi."), { refuse: "apply_flag_settings" }]], [answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "title that is refused",
    steps: [
      { turn: { text: "Hello" } },
      { title: "Another name" },
      again(),
    ],
    play: [[[...answer(10, "Hi."), { refuse: "rename_session" }], answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "closed during text",
    steps: [{ turn: { text: "Hello", leave: working } }],
    play: [[[init, say(10, "Working.")]]],
  },
  {
    ...base,
    name: "closed during a command",
    steps: [{ turn: { text: "Hello", leave: "turn_item.updated command_execution running" } }],
    play: [[tool.slice(0, 2)]],
  },
  {
    ...asks("closed while a person is asked", wants("Bash", bash), []),
    steps: [{ turn: { text: "Hello", leave: pending } }],
  },
  { ...base, name: "mcp", mcp: mcp(1) },
  {
    ...base,
    name: "mcp with devices, the user's servers and switches",
    settings: {
      launchArgs: `--settings '{"skillOverrides":{"deploy":"on","old":"off"},"deniedMcpServers":[{"serverName":"a"}]}'`,
    },
    mcp: { ...mcp(1, ["preview", "device"]), tools: userTools },
  },
  { ...base, name: "mcp without a browser", mcp: mcp(1, ["background-wait"]) },
  {
    ...base,
    name: "mcp in a read-only sandbox",
    mcp: mcp(1),
    policy: {
      ...fullAccess,
      approvalPolicy: "never",
      sandboxPolicy: { type: "readOnly", access: { type: "fullAccess" } },
    },
  },
  {
    ...base,
    name: "mcp with the same credential",
    mcp: mcp(1),
    steps: [hello, { mcp: mcp(1) }, again()],
    play: twice,
  },
  {
    ...base,
    name: "mcp with a new credential",
    mcp: mcp(1),
    steps: [hello, { mcp: mcp(2) }, again()],
    play: restarted,
  },
  answered("approval accepted", wants("Bash", bash, { title: "Claude wants to run rm" }), {
    decision: "accept",
  }),
  answered(
    "approval for the session",
    wants("Bash", bash, { permission_suggestions: suggestions, description: "Removes files" }),
    { decision: "acceptForSession" },
  ),
  answered("approval for the session, no suggestions", wants("Write", { file_path: "a.txt", content: "x" }), {
    decision: "acceptForSession",
  }),
  answered(
    "approval declined",
    wants("Edit", { file_path: "a.txt", old_string: "a", new_string: "b" }, {
      decision_reason: "\u001b[1mOutside\u001b[0m the folder",
      suppress_always_allow_rule: true,
    }),
    { decision: "decline" },
  ),
  answered("approval declined with words", wants("Read", { file_path: "/etc/hosts" }), {
    decision: "decline",
    feedback: " Use the other file. ",
  }),
  answered("approval cancelled", wants("mcp__files__list", { path: "" }), { decision: "cancel" }),
  answered("approval without a decision", wants("Bash", bash), {}, {
    steps: [
      {
        turn: {
          text: "Hello",
          during: [
            { after: pending, respond: {} },
            { respond: { decision: "accept" } },
          ],
        },
      },
      { respond: { decision: "accept" } },
    ],
  }),
  {
    ...asks("approval withdrawn", wants("Bash", bash), []),
    // The lines after the withdrawal overtake what it leads to.
    anyOrder: true,
    play: [
      [
        [
          ...uses("Bash", bash),
          { ask: wants("Bash", bash), wait: false },
          { withdraw: 0 },
          ...outcomeOf("gone", true),
        ],
      ],
    ],
  },
  {
    ...asks("interrupt while a person is asked", wants("Bash", bash), [
      { after: pending, interrupt: {} },
    ]),
    // Whether the denial is still written depends on how fast the CLI ends.
    anyOrder: true,
    play: [
      [[interrupted, ...uses("Bash", bash), { ask: wants("Bash", bash), wait: false }]],
    ],
  },
  {
    ...asks("dies while a person is asked", wants("Bash", bash), []),
    anyOrder: true,
    play: [[[...uses("Bash", bash), { ask: wants("Bash", bash), wait: false }, { exit: 1 }]]],
  },
  asks("asked in full access", wants("Bash", bash), [{ after: pending, respond: { decision: "accept" } }], { policy: fullAccess }),
  asks("asked in full access by a rule", wants("Bash", bash, { matched_ask_rule: { source: "userSettings", ruleContent: "rm:*" } }), [{ after: pending, respond: { decision: "accept" } }], { policy: fullAccess }),
  asks(
    "a removal in full access",
    wants("Bash", bash, { decision_reason: "Dangerous rm operation: build" }),
    [],
    { policy: fullAccess },
  ),
  asks("asked in plan mode", wants("Bash", bash), [{ after: pending, respond: { decision: "accept" } }], {
    policy: { ...supervised, interactionMode: "plan" },
  }),
  asks("asked in plan mode with full access", wants("Bash", bash), [{ after: pending, respond: { decision: "accept" } }], {
    policy: { ...fullAccess, interactionMode: "plan" },
  }),
  asks("asked in plan mode without approvals", wants("Bash", bash), [], {
    policy: { ...fullAccess, interactionMode: "plan", approvalPolicy: "never" },
  }),
  asks("asked with accept edits", wants("Bash", bash), [{ after: pending, respond: { decision: "accept" } }], {
    policy: { ...fullAccess, runtimeMode: "auto-accept-edits" },
  }),
  asks("a plan", wants("ExitPlanMode", { plan: "1. Do it\n" }), [], {
    policy: { ...fullAccess, interactionMode: "plan" },
  }),
  answered(
    "questions",
    wants("AskUserQuestion", question),
    { answers: { "Which one?": ["Red", "Blue"], "And why?": "Because" } },
    { policy: fullAccess },
  ),
  answered("questions without answers", wants("AskUserQuestion", question), {}),
  {
    ...asks("questions withdrawn", wants("AskUserQuestion", question), []),
    anyOrder: true,
    play: [
      [
        [
          ...uses("AskUserQuestion", question),
          { ask: wants("AskUserQuestion", question), wait: false },
          { withdraw: 0 },
          ...outcomeOf("gone", true),
        ],
      ],
    ],
  },
  dialog("resume dialog: compact", resumeDialog, [
    {
      after: pending,
      respond: {
        answers: {
          "This session is 2h 15m old and uses 123,456 tokens. Compact it before continuing?":
            "Compact and continue",
        },
      },
    },
  ]),
  dialog("resume dialog: no answer", { ...resumeDialog, payload: {} }, [
    { after: pending, respond: { answers: {} } },
  ]),
  dialog("resume dialog turned off", resumeDialog, [], { idleCompaction: "off" }),
  dialog("another dialog", { ...resumeDialog, dialog_kind: "other" }, []),
  forks("fork of the first turn", { of: 1, transcript: talk }),
  forks("fork of the last turn", { of: 2, transcript: talk }),
  forks("fork without a turn", { transcript: talk, budget: { bytesUsed: 5, pagesUsed: 1 } }),
  forks("fork of a turn without a cursor", { of: 1, unnamed: [1], transcript: talk }),
  forks("fork of a last turn without a cursor", { of: 2, unnamed: [2], transcript: talk }),
  forks("fork of a session whose head was moved", {
    of: 2, unnamed: [2], head: said(10), transcript: talk,
  }),
  forks("fork of a compaction", {
    of: 2,
    unnamed: [2],
    transcript: talk,
    message: { role: "user", text: "/compact", attachments: [] },
  }),
  forks("fork of a turn that is not there", { of: 9, transcript: talk }),
  forks("fork of a turn that the transcript lacks", { of: 2, transcript: talk.slice(0, 2) }),
  forks("fork without a transcript", { of: 1 }),
  {
    ...base,
    name: "fork during a turn",
    steps: [
      hello,
      {
        turn: {
          text: "Again",
          during: [
            { after: "provider_turn.updated running", fork: { of: 1, transcript: talk } },
            { interrupt: {} },
          ],
        },
      },
    ],
    play: [[answer(10, "Hi."), [interrupted, init]]],
  },
  {
    ...base,
    name: "back to a turn",
    budgets: true,
    files: notes,
    steps: [
      { turn: { text: "Hello", appContext: [{ key: "board", text: "Two cards" }] } },
      again(),
      { rollback: { to: 1, transcript: twoTurns } },
      { turn: { text: "Otherwise", appContext: [{ key: "board", text: "Two cards" }] } },
      again(),
    ],
    play: [twice[0], [answer(14, "Fine."), answer(15, "Fine again.")]],
  },
  {
    ...base,
    name: "back to the start",
    files: notes,
    steps: [
      hello,
      again(),
      { rollback: { to: 0, transcript: twoTurns } },
      { turn: { text: "Otherwise", nativeThreadHasTurns: false } },
    ],
    play: [twice[0], [answer(14, "Fine.")]],
  },
  {
    ...base,
    name: "back twice, after a restart",
    files: notes,
    steps: [
      hello,
      again(),
      { restart: { transcript: twoTurns } },
      { rollback: { to: 2 } },
      { rollback: { to: 1 } },
      again(),
    ],
    play: [twice[0], [answer(14, "Fine.")]],
  },
  {
    ...base,
    name: "back to the start of a fork",
    files: notes,
    steps: [hello, again(), { rollback: { to: 0, forkHead: said(10), transcript: twoTurns } }, again()],
    play: [twice[0], [answer(14, "Fine.")]],
  },
  {
    ...base,
    name: "back to a turn that a copy holds",
    steps: [
      hello,
      again(),
      { rollback: { to: 1, transcript: [entry(copied, null, from(other, said(10)))] } },
      again(),
    ],
    play: [twice[0], [answer(14, "Fine.")]],
  },
  {
    ...base,
    name: "back to a turn that a copy of a copy holds",
    files: {
      [`home/.claude/projects/-a/${other}.jsonl`]: lines([
        entry("a copy between", null, from(third, said(10))),
      ]),
      [`home/.claude/projects/-b/${third}.jsonl`]: lines([entry(said(10), null, from(other, "x"))]),
    },
    steps: [
      hello,
      again(),
      {
        rollback: {
          to: 1,
          transcript: [
            entry("another copy", null, from(third, "another")),
            entry(copied, null, from(other, "a copy between")),
          ],
        },
      },
      again(),
    ],
    play: [twice[0], [answer(14, "Fine.")]],
  },
  {
    ...base,
    name: "back to a turn that the transcript lacks",
    files: notes,
    steps: [hello, again(), { rollback: { to: 1, transcript: twoTurns.slice(-3) } }, again()],
    play: [twice[0], [answer(14, "Fine.")]],
  },
  {
    ...base,
    name: "back to a turn without an answer",
    steps: [hello, again(), again(), { rollback: { to: 2 } }, again()],
    play: [thrice[0], [answer(14, "Fine.")]],
  },
  {
    ...base,
    name: "back to a last turn without an answer",
    steps: [hello, again(), { rollback: { to: 2 } }, again()],
    play: [thrice[0], [answer(14, "Fine.")]],
  },
  {
    ...base,
    name: "back to a compaction without an answer",
    steps: [
      hello,
      again(),
      again(),
      { rollback: { to: 2, message: { role: "user", text: " /Compact ", attachments: [] } } },
      again(),
    ],
    play: [thrice[0], [answer(14, "Fine.")]],
  },
  {
    ...base,
    name: "back to a turn of another thread",
    steps: [hello, { rollback: { to: 1, ofThread: "provider-thread:other" } }, again()],
    play: restarted,
  },
  {
    ...base,
    name: "back during a turn",
    steps: [{ turn: { text: "Hello", during: [{ after: working, rollback: { to: 0 } }] } }],
    play: [[[init, say(10, "Wait."), { sleep: 700 }, result(10, "Wait.")]]],
  },
  {
    ...base,
    name: "a running command shows what it prints",
    environment: { TMPDIR: "../tmp" },
    play: [[printing({ is_backgrounded: false })]],
  },
  {
    ...base,
    name: "the turn ends before the command that prints",
    environment: { TMPDIR: "../tmp" },
    play: [[[...tool.slice(0, 2), ...prints("hi\n", { is_backgrounded: false }), result(20, "Done.")]]],
  },
  {
    ...base,
    name: "an older CLI does not say whether the command is in the background",
    environment: { TMPDIR: "../tmp" },
    play: [[printing({})]],
  },
  {
    ...base,
    name: "a command in the background shows nothing",
    environment: { TMPDIR: "../tmp" },
    play: [[printing({ is_backgrounded: true })]],
  },
  {
    ...base,
    name: "a command that ends after the turn wakes the thread",
    steps: [hello, { turn: { text: "Build completed", wakes: true } }, again()],
    play: [[[...inBackground("Started."), ...wakes], answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "the thread has another model when it wakes",
    steps: [
      hello,
      { turn: { text: "Build completed", wakes: true, selection: { model: "claude-opus-4-8" } } },
      again({ selection: { model: "claude-opus-4-8" } }),
    ],
    play: [[[...inBackground("Started."), ...wakes], answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "a change that would end a command in the background",
    steps: [hello, again({ policy: { runtimeMode: "approval-required" } }), again()],
    play: [[inBackground("Started."), answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "stop ends a command in the background",
    steps: [hello, { interrupt: { restart: true } }, again()],
    play: [[inBackground("Started.")], [answer(11, "Hi again.")]],
  },
  compacts("a compaction that the usage limit stopped", {}, compactFails(limitHit, limited)),
  compacts("a compaction that fails without a limit", {}, compactFails("Not enough messages to compact.")),
  compacts("a compaction that works under a limit", {}, [init, limited, ...compactsWell.slice(1)]),
  {
    ...base,
    name: "a compaction of its own that fails under a limit",
    play: [[[
      init,
      limited,
      compacting,
      compacted({ compact_result: "failed", compact_error: limitHit }),
      say(10, "Done."),
      result(10, "Done."),
    ]]],
  },
  {
    ...base,
    name: "custom models named like Claude Code's own",
    settings: { customModels: ["haiku", "sonnet"] },
    selection: { model: "claude-haiku-4-5" },
    steps: [
      hello,
      again({ selection: { model: "haiku" } }),
      again({ selection: { model: "sonnet" } }),
      again({ selection: { model: "claude-haiku-4-5" } }),
    ],
    play: [1, 2, 3, 4].map((run) =>
      [0, 1, 2, 3].map((n) => answer(run * 10 + n, "Hi.")),
    ),
  },
  warm(
    "a warm process that missed what a terminal added",
    [
      ...written,
      typed,
      // A long reply pushes the last emitted message out of the first read.
      line("assistant", "00000000-0000-4000-8000-000000000c04", typed.uuid, [
        { type: "text", text: "Answered.".repeat(2048) },
      ]),
    ],
    [[spoke], [answer(11, "Hi again.")]],
  ),
  warm("a warm process whose transcript lags", written.slice(0, 2), stays),
  warm(
    "a warm process with only bookkeeping after its reply",
    [
      ...written,
      { type: "system", subtype: "turn_duration", uuid: "sys-1", parentUuid: after },
      { type: "last-prompt", leafUuid: after },
      line("assistant", "side-1", after, [{ type: "text", text: "x" }], { isSidechain: true }),
      line("user", "meta-1", after, "Caveat", { isMeta: true }),
      line("user", "stop-1", after, "[Request interrupted by user]"),
    ],
    stays,
  ),
  holds("attachments count after a restart", [2, 3], answer(10, "Hi."), again({ attachments: [picture] })),
  holds("attachments count after a resumed turn", [2, 2], answer(10, "Hi."), { turn: { text: "", resume: true } }),
  holds("a compaction frees what was attached", [2, 1], autoCompacts(), again({ attachments: [picture] })),
  holds(
    "a compaction that keeps messages keeps the attachments counted",
    [2, 3],
    autoCompacts({ preserved_messages: { anchor_uuid: "b", uuids: ["a", "c"] } }),
    again({ attachments: [picture] }),
  ),
  command("a command that failed", "Bash", missed, true, `Error: ${missed}`),
  command("a PowerShell command", "PowerShell", "README.md", false, {
    stdout: "README.md",
    stderr: "",
    interrupted: false,
  }),
  {
    ...base,
    name: "a warm process with a command in the background is kept",
    steps: [hello, { transcript: [...written, typed] }, again()],
    play: [[inBackground("Started."), answer(11, "Hi again.")]],
  },
  cutOff("an interrupted reply", [
    run,
    row(2, "assistant", [{ type: "text", text: "Partial response" }]),
    row(3, "user", stopped),
  ]),
  cutOff("an interrupted tool", [
    run,
    came(2, "done", "Saved"),
    call(3),
    came(4, "pending", refused, true),
    row(5, "user", "[Request interrupted by user for tool use]"),
  ]),
  cutOff("a refusal", [run, call(2), came(3, "pending", refused, true)]),
  cutOff("a steer Claude took", [
    run,
    call(2),
    came(3, "done", "Saved"),
    taken(4, "Also tell me what 2+2 is."),
    row(5, "user", stopped),
  ]),
  asks(
    "sent back where Auto cannot run",
    wants("Bash", bash),
    [{ after: pending, respond: { decision: "decline" } }],
    {
      policy: { ...fullAccess, runtimeMode: "auto" },
      // Claude Code says twice what it runs in; the person is told once.
      play: [[[...[{ ...init, permissionMode: "default" }, ...uses("Bash", bash).slice(1)], { ask: wants("Bash", bash) }, { ...init, permissionMode: "default" }, ...outcomeOf("no", true)]]],
    },
  ),
  {
    ...base,
    name: "a CLI that exits before and after it starts",
    steps: [hello, again(), again()],
    play: [[[{ exit: 1 }]], [[init, { exit: 1 }]], [answer(11, "Hi.")]],
  },
  {
    ...base,
    name: "a prompt completed that never started",
    play: [[[init, lifecycle("completed")]]],
  },
  {
    ...base,
    name: "a prompt completed after it started",
    play: [[[init, lifecycle("queued"), lifecycle("started"), lifecycle("completed"), result(10, "Done.")]]],
  },
  compacts("a compaction", {}, compactsWell),
  compacts("a compaction typed otherwise", { text: " /Compact " }, compactsWell),
  compacts("nothing to compact", {}, [
    init,
    compactSays("Error: No messages to compact"),
    compactResult("Error: No messages to compact"),
  ]),
  compacts("a compaction that fails", {}, [
    init,
    compacting,
    compacted({ compact_result: "failed", compact_error: "Not enough messages to compact." }),
    compactSays("Error: Not enough messages to compact."),
    compactResult("Error: Not enough messages to compact."),
  ]),
  compacts(
    "a compaction that is stopped",
    { during: [{ after: "turn_item.updated compaction running", interrupt: {} }] },
    [],
    {
      play: [
        [
          answer(10, "Hi."),
          [
            init,
            {
              interrupted: [
                compacted({ compact_result: "failed", compact_error: "Compaction canceled." }),
                ...interrupted.interrupted,
              ],
            },
            compacting,
          ],
        ],
        [answer(11, "Hi again.")],
      ],
    },
  ),
  compacts("the CLI dies while it compacts", {}, [init, compacting, { exit: 1 }], {
    play: [
      [answer(10, "Hi."), [init, compacting, { exit: 1 }]],
      [answer(11, "Hi again.")],
    ],
  }),
  compacts("Claude compacts by itself", { text: "Go on", compact: false }, [
    init,
    compacting,
    compacted({ compact_result: "success" }),
    boundary({
      trigger: "auto",
      preserved_segment: { head_uuid: "a", anchor_uuid: "b", tail_uuid: "c" },
      preserved_messages: { anchor_uuid: "b", uuids: ["a", "c"], all_uuids: ["a", "c"] },
    }),
    summarised,
    say(12, "On it."),
    result(12, "On it."),
  ]),
  compacts("Claude compacts during its work", { text: "Go on", compact: false }, [
    ...tool.slice(0, -2),
    compacting,
    compacted({ compact_result: "success" }),
    boundary({ trigger: "auto" }),
    summarised,
    ...tool.slice(-2),
  ]),
  compacts("Claude cannot compact by itself", { text: "Go on", compact: false }, [
    init,
    compacting,
    compacted({ compact_result: "failed", compact_error: "too_few_groups" }),
    say(12, "On it."),
    result(12, "On it."),
  ]),
  {
    ...base,
    name: "a compaction after a restart",
    steps: [
      hello,
      { restart: { transcript: saved } },
      { turn: { text: "/compact", compact: true } },
      again(),
    ],
    play: [[answer(10, "Hi.")], [compactsWell, answer(11, "Hi again.")]],
  },
  serverAsks("approved", [serverWants()], says("accept")),
  serverAsks("declined", [serverWants({ title: "Tickets" })], says("decline")),
  serverAsks("dismissed", [serverWants({ display_name: "Ticket tracker", title: "Tickets" })], says("cancel")),
  serverAsks("approved while supervised", [serverWants()], says("accept"), { policy: supervised }),
  serverAsks("allowed for the session", [
    forSession,
    forSession,
    { ...forSession, message: "Close the ticket?" },
  ], says("acceptForSession", "accept")),
  serverAsks("asked again where the session is not offered", [serverWants(), serverWants()], says("acceptForSession", "decline")),
  serverAsks("a choice of this time", [
    fields({ answer: { enum: ["deny", "allow_once", "always"] }, remember: { type: "boolean", title: "Always allow" } }, { required: ["answer"] }),
  ], says("accept")),
  serverAsks(
    "this time however it is spelled",
    ["allow_once", "Allow", "accept_once", "Approve once", "allow_this_time", "allow_once_only"].map(
      (choice) => fields({ decision: { type: "string", enum: ["disallow", choice, "always"] } }, { required: ["decision"] }),
    ),
    says("accept", "accept", "accept", "accept", "accept", "accept"),
  ),
  serverAsks("a page to sign in", [serverWants({ mode: "url", url: "https://example.test/sign-in", elicitation_id: "e-1", requested_schema: undefined })], []),
  serverAsks("something to type", [fields({ name: { type: "string", default: "Ann" } }, { required: ["name"] })], []),
  {
    ...serverAsks("withdrawn", [], []),
    anyOrder: true,
    play: [[[...ticket(), { ask: serverWants(), wait: false }, { withdraw: 0 }, ...outcomeOf("gone", true)]]],
  },
  {
    ...serverAsks("interrupted", [], [{ after: pending, interrupt: {} }]),
    anyOrder: true,
    play: [[[interrupted, ...ticket(), { ask: serverWants(), wait: false }]]],
  },
  {
    ...serverAsks("closed", [], []),
    steps: [{ turn: { text: "Hello", leave: pending } }],
    play: [[[...ticket(), { ask: serverWants(), wait: false }]]],
  },
  {
    ...base,
    name: "another model after claude was updated",
    installed: true,
    steps: [hello, { update: true }, again({ selection: { model: "claude-opus-4-6" } })],
    play: [[answer(10, "Hi.")], [answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "the same model after claude was updated",
    installed: true,
    steps: [hello, { update: true }, again()],
    play: twice,
  },
  // Claude refused and went on with another model; the user picks the first again.
  {
    ...base,
    name: "the first model again after claude switched",
    steps: [hello, again({ selection: sonnet })],
    play: [[[init, fellBack, say(10, "Hi."), result(10, "Hi.")], answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "mcp with agent feedback",
    mcp: mcp(1),
    steps: [{ turn: { ...hello.turn, agentFeedback: "auto" } }],
  },
  { ...base, name: "agent feedback without mcp", steps: [{ turn: { ...hello.turn, agentFeedback: "on-request" } }] },
  // A model or effort change keeps the process, and its command; thinking
  // needs another process.
  {
    ...base,
    name: "another model and effort beside a command in the background",
    steps: [
      hello,
      again({ selection: { model: "claude-opus-4-6" } }),
      again({ selection: { model: "claude-opus-4-6", options: [{ id: "effort", value: "low" }] } }),
    ],
    play: [[inBackground("Started."), answer(11, "Hi again."), answer(12, "And again.")]],
  },
  {
    ...base,
    name: "thinking off beside a command in the background",
    selection: { model: "claude-haiku-4-5" },
    steps: [
      hello,
      again({ selection: { model: "claude-haiku-4-5", options: [{ id: "thinking", value: false }] } }),
    ],
    play: [[inBackground("Started.")]],
  },
  {
    ...base,
    name: "thinking off beside a subagent, and after a stop",
    selection: { model: "claude-haiku-4-5" },
    steps: [
      hello,
      again({ selection: { model: "claude-haiku-4-5", options: [{ id: "thinking", value: false }] } }),
      { interrupt: { restart: true } },
      again({ selection: { model: "claude-haiku-4-5", options: [{ id: "thinking", value: false }] } }),
    ],
    play: [
      [
        [
          init,
          assistant(20, [
            {
              type: "tool_use",
              id: "toolu_1",
              name: "Agent",
              input: { description: "Look", prompt: "Look around", run_in_background: true },
            },
          ]),
          system("04", {
            subtype: "task_started",
            task_id: "a1",
            tool_use_id: "toolu_1",
            description: "Look",
            task_type: "local_agent",
            subagent_type: "general-purpose",
            prompt: "Look around",
            is_backgrounded: true,
          }),
          say(21, "Started."),
          result(20, "Started."),
        ],
      ],
      [answer(11, "Hi again.")],
    ],
  },
  {
    ...base,
    name: "auto mode that claude opened otherwise, and another effort and model",
    policy: { ...fullAccess, runtimeMode: "auto" },
    steps: [
      hello,
      again({ selection: { ...sonnet, options: [{ id: "effort", value: "low" }] } }),
      again({ selection: { model: "claude-opus-4-6" } }),
    ],
    play: ["default", "default"].map((permissionMode) =>
      [10, 11, 12].map((n) => [{ ...init, permissionMode }, say(n, "Hi."), result(n, "Hi.")]),
    ),
  },
  // The Read after it waits for the command: moved away, it would read too early.
  {
    ...base,
    name: "steer during a command that a later call waits on",
    takesTime: true,
    steps: [
      {
        turn: {
          text: "Hello",
          during: [
            { after: "turn_item.updated command_execution running", steer: { text: "And then?" } },
          ],
        },
      },
    ],
    play: [
      [
        [
          init,
          assistant(20, [
            { type: "tool_use", id: "toolu_1", name: "Bash", input: { command: "make out.txt" } },
            { type: "tool_use", id: "toolu_2", name: "Read", input: { file_path: "out.txt" } },
          ]),
        ],
        [
          lifecycle("queued"),
          { sleep: 5000 },
          ...["toolu_1", "toolu_2"].map((id, n) => ({
            type: "user",
            uuid: `00000000-0000-4000-8000-00000000031${n}`,
            parent_tool_use_id: null,
            message: {
              role: "user",
              content: [{ type: "tool_result", tool_use_id: id, content: "ok" }],
            },
          })),
          lifecycle("started"),
          say(21, "Both done."),
          result(20, "Both done."),
        ],
      ],
    ],
  },
  // Folders alone do not end a command in the background.
  {
    ...base,
    name: "the project's repositories change beside a command in the background",
    steps: [
      {
        turn: {
          text: "Hello",
          policy: {
            workspace: {
              folders: [{ name: "api", path: "/repos/api", isGitRepository: true }],
              extraRoots: [],
            },
          },
        },
      },
      again(),
    ],
    play: [[inBackground("Started."), answer(11, "Hi again.")]],
  },
  // Compaction in the background. The transcript is what Claude Code saved.
  prepares("a copy compacted in the background and taken", [
    hello,
    { prepare: { transcript: copiedTurn } },
    { apply: { transcript: [...copiedTurn, ...laterTurn] } },
    { restart: {} },
    { turn: { text: "Go on" } },
  ]),
  prepares("a copy taken without anything new", [
    hello,
    { prepare: { transcript: copiedTurn } },
    { apply: {} },
  ]),
  prepares("a copy that is not used", [hello, { prepare: { transcript: copiedTurn } }, { discard: true }]),
  // The CLI of the copy registers the servers of the session's CLI.
  prepares("a copy of a thread with mcp tools", [hello, { prepare: { transcript: copiedTurn } }], {
    mcp: mcp(1),
  }),
  // What tells the CLI to go on with a cut-off turn is not for the copy's.
  prepares("a copy after a turn that resumed", [
    { turn: { text: "Hello", resume: true } },
    { prepare: { transcript: copiedTurn } },
  ]),
  prepares("no copy while claude compacts by itself", [hello, { prepare: { transcript: copiedTurn } }], {
    play: [
      [
        [
          init,
          compacting,
          compacted({ compact_result: "success" }),
          boundary({ trigger: "auto" }),
          summarised,
          say(10, "Hi."),
          result(10, "Hi."),
        ],
      ],
    ],
  }),
  prepares("no copy with precompute switched off", [hello, { prepare: { transcript: copiedTurn } }], {
    files: { "work/.claude/settings.json": JSON.stringify({ precomputeCompactionEnabled: false }) },
  }),
  prepares("a copy claude does not compact", [hello, { prepare: { transcript: copiedTurn } }], {
    play: [[answer(10, "Hi.")], [[init, { ...compactResult(""), is_error: true }]]],
  }),
  prepares("a copy without its size", [hello, { prepare: { transcript: copiedTurn } }], {
    play: [[answer(10, "Hi.")], [[{ rows: summaryRows }, init, compactResult("")]]],
  }),
  prepares("a copy of a session that compacted since", [
    hello,
    { prepare: { transcript: copiedTurn } },
    { apply: { transcript: [...copiedTurn, ...summaryRows, ...laterTurn] } },
  ]),
  prepares("another model than the one that runs", [
    hello,
    { prepare: { transcript: copiedTurn, select: { model: "claude-opus-4-6" } } },
  ]),
  // The copy reports the command of the session, and ends that turn, before it
  // reads `/compact`.
  prepares(
    "a copy of a session with a command that runs",
    [hello, { prepare: { transcript: backgroundTurn } }, { apply: {} }],
    { play: [[answer(10, "Hi.")], [[inherited, result(13, ""), { rows: summaryRows }, ...compactsWell]]] },
  ),
  prepares("a copy that only answered a notification", [hello, { prepare: { transcript: copiedTurn } }], {
    play: [[answer(10, "Hi.")], [[{ rows: notifiedRows }, inherited, result(13, ""), result(14, "")]]],
  }),
  // Somebody opened the copy and went on in it: it is theirs now.
  prepares(
    "a copy that somebody went on with",
    [hello, { prepare: { transcript: copiedTurn } }, { apply: {} }, { discard: true }],
    {
      play: [
        [answer(10, "Hi.")],
        [
          [
            { rows: [...summaryRows, savedLine("960", uuidOf("902"), "user", { role: "user", content: "Mine" })] },
            ...compactsWell,
          ],
        ],
      ],
    },
  ),
  // The conversation is the copy now: what a terminal adds to the copy counts.
  prepares(
    "a warm process on a compacted copy that missed what a terminal added",
    [
      hello,
      { prepare: { transcript: copiedTurn } },
      { apply: {} },
      { restart: {} },
      { turn: { text: "Go on" } },
      {
        transcript: [
          asked,
          replied(11, asked.uuid, "Hi again."),
          line("user", "00000000-0000-4000-8000-000000000c03", say(11, "").uuid, "Typed in terminal"),
        ],
      },
      again(),
    ],
    {
      play: [
        [answer(10, "Hi.")],
        [[{ rows: summaryRows }, ...compactsWell]],
        [answer(11, "Hi again.")],
        [answer(13, "And again.")],
      ],
    },
  ),
  prepares("a copy of a session that went another way since", [
    hello,
    { prepare: { transcript: copiedTurn } },
    {
      apply: {
        transcript: [copiedTurn[0], ...exchange("804", uuidOf("801"), 13, "Instead", "Another answer.")],
      },
    },
    { discard: true },
  ]),
];
