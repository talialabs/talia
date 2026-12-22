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

const sonnet = { model: "claude-sonnet-4-6" };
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
const restarted = [[answer(10, "Hi.")], [answer(11, "Hi again.")]];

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
export const scenarios = [
  { ...base, name: "text" },
  { ...base, name: "tool", play: [[tool]] },
  { ...base, name: "two turns", steps: [hello, again()], play: twice },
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
];
