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

/** What the server's own MCP endpoint expects of the thread's agent. */
const mcp = (n, capabilities = ["preview", "background-wait"]) => ({
  providerSessionId: `credential-${n}`,
  endpoint: "http://127.0.0.1:4000/mcp",
  authorizationHeader: `Bearer token-${n}`,
  capabilities,
});
const plain = { sensitive: false };
const userTools = {
  servers: [
    {
      name: "files",
      transport: {
        type: "stdio",
        command: "files-mcp",
        args: ["--root", "/work"],
        env: [
          { name: "LEVEL", value: "debug", ...plain },
          { name: "GONE", value: "", sensitive: true, valueRedacted: true },
        ],
      },
    },
    {
      name: "tickets",
      transport: {
        type: "http",
        url: "https://tickets.example/mcp",
        headers: [{ name: "X-Team", value: "one", ...plain }],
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
const resumed = (name, transcript) => ({
  ...base,
  name,
  steps: [hello, { restart: { transcript } }, { turn: { text: "", resume: true } }],
  play: restarted,
});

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
    play: [[[init, say(10, "Let me")]], [answer(11, "Hi again.")]],
  },
  {
    ...base,
    name: "interrupt before the first line",
    // Upstream may send the interrupt before the prompt.
    anyOrder: true,
    steps: [
      { turn: { text: "Hello", during: [{ after: "provider_turn.updated running", interrupt: {} }] } },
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
    play: [[tool.slice(0, 2)], [answer(11, "Hi again.")]],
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
];
