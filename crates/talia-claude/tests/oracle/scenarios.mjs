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
];
