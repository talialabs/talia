// What Claude says, for the comparison with upstream. A step is one of
//   { turn: text }                      start a turn
//   { wake: true }                      start the turn of an offered wake
//   { retire: N }                       the run of the N-th offer is refused
//   { await: [task], awaited?, needsUserAction? }  the agent waits for tasks
//   { message: frame, process? }        one line of the CLI; "$prompt:N" is the
//                                       uuid of the N-th prompt
//   { advance: ms }                     time passes
//   { interrupt: true }                 the user stops the turn
//   { steer: text, requeuedIfUnread? }  a message into the running turn
//   { permission: {toolName, toolInput, toolUseID} }  Claude asks canUseTool
//   { stop: [job] }                     the Stop hook lists the scheduled jobs
//   { exit: null | text }               stdout ends, or the run fails
//   { file, text, replace? }            Claude writes to a file of its folder,
//                                       which `<config>` stands for in the lines
export interface Scenario {
  readonly name: string;
  readonly session?: string | undefined;
  readonly modelSelection?: Record<string, unknown>;
  readonly runtimePolicy?: Record<string, unknown>;
  // Claude gets a folder of its own for the files the steps write.
  readonly files?: boolean;
  readonly steps: ReadonlyArray<unknown>;
}

const SESSION = "11111111-1111-4111-8111-111111111111";
const MODEL = "claude-sonnet-4-6";
const USAGE = {
  input_tokens: 120,
  cache_creation_input_tokens: 30,
  cache_read_input_tokens: 1000,
  output_tokens: 45,
};

let uuids = 0;
const frame = (value: Record<string, unknown>) => {
  uuids += 1;
  return {
    message: {
      uuid: `f0000000-0000-4000-8000-${String(uuids).padStart(12, "0")}`,
      session_id: SESSION,
      ...value,
    },
  };
};
const system = (subtype: string, value: Record<string, unknown> = {}) =>
  frame({ type: "system", subtype, ...value });
const init = (value: Record<string, unknown> = {}) =>
  system("init", {
    cwd: "/workspace",
    model: MODEL,
    tools: ["Bash", "Read", "Edit", "Write", "TodoWrite"],
    mcp_servers: [],
    permissionMode: "bypassPermissions",
    apiKeySource: "none",
    claude_code_version: "2.1.200",
    output_style: "default",
    slash_commands: [],
    agents: [],
    skills: [],
    plugins: [],
    ...value,
  });
const lifecycle = (state: string, prompt = 0) =>
  frame({ type: "command_lifecycle", command_uuid: `$prompt:${prompt}`, state });
const started = (prompt = 0) => [lifecycle("queued", prompt), lifecycle("started", prompt)];
const stream = (event: Record<string, unknown>, parent: string | null = null) =>
  frame({ type: "stream_event", event, parent_tool_use_id: parent });
const messageStart = (id: string, usage: Record<string, unknown> = { ...USAGE, output_tokens: 1 }) =>
  stream({
    type: "message_start",
    message: { id, type: "message", role: "assistant", model: MODEL, content: [], usage },
  });
const blockStart = (index: number, content_block: Record<string, unknown>) =>
  stream({ type: "content_block_start", index, content_block });
const delta = (index: number, value: Record<string, unknown>) =>
  stream({ type: "content_block_delta", index, delta: value });
const blockStop = (index: number) => stream({ type: "content_block_stop", index });
const messageDelta = (stop_reason: string) =>
  stream({ type: "message_delta", delta: { stop_reason, stop_sequence: null }, usage: USAGE });
const messageStop = () => stream({ type: "message_stop" });
const text = (index: number, value: string) => delta(index, { type: "text_delta", text: value });
const thinking = (index: number, value: string) =>
  delta(index, { type: "thinking_delta", thinking: value });
const input = (index: number, value: string) =>
  delta(index, { type: "input_json_delta", partial_json: value });
const assistant = (
  id: string,
  content: ReadonlyArray<Record<string, unknown>>,
  value: Record<string, unknown> = {},
) =>
  frame({
    type: "assistant",
    message: {
      id,
      type: "message",
      role: "assistant",
      model: MODEL,
      content,
      stop_reason: null,
      stop_sequence: null,
      usage: USAGE,
    },
    parent_tool_use_id: null,
    ...value,
  });
const says = (id: string, value: string, more: Record<string, unknown> = {}) =>
  assistant(id, [{ type: "text", text: value }], more);
const uses = (id: string, tool: string, name: string, value: unknown, more = {}) =>
  assistant(id, [{ type: "tool_use", id: tool, name, input: value }], more);
const toolResult = (
  tool: string,
  content: unknown,
  more: Record<string, unknown> = {},
  error?: boolean,
) =>
  frame({
    type: "user",
    message: {
      role: "user",
      content: [
        {
          type: "tool_result",
          tool_use_id: tool,
          content,
          ...(error === undefined ? {} : { is_error: error }),
        },
      ],
    },
    parent_tool_use_id: null,
    ...more,
  });
const result = (value: Record<string, unknown> = {}) =>
  frame({
    type: "result",
    subtype: "success",
    is_error: false,
    duration_ms: 1200,
    duration_api_ms: 1000,
    num_turns: 1,
    result: "Done.",
    stop_reason: "end_turn",
    total_cost_usd: 0.0123,
    usage: USAGE,
    modelUsage: {
      [MODEL]: {
        inputTokens: 120,
        outputTokens: 45,
        cacheReadInputTokens: 1000,
        cacheCreationInputTokens: 30,
        webSearchRequests: 0,
        costUSD: 0.0123,
        contextWindow: 200000,
        maxOutputTokens: 32000,
      },
    },
    permission_denials: [],
    terminal_reason: "completed",
    ...value,
  });
const synthetic = (value: string) =>
  assistant("msg_synthetic", [{ type: "text", text: value }], {
    message: {
      id: "msg_synthetic",
      type: "message",
      role: "assistant",
      model: "<synthetic>",
      content: [{ type: "text", text: value }],
      stop_reason: "stop_sequence",
      stop_sequence: "",
      usage: { input_tokens: 0, output_tokens: 0 },
    },
  });
const inSession = (session: string, step: { message: Record<string, unknown> }) => ({
  message: { ...step.message, session_id: session },
});
const wait = (advance: number) => ({ advance });
/** When the recorder's clock starts. */
const START = Date.UTC(2026, 0, 2, 3, 4, 5);
const begin = (prompt = "Do it", index = 0) => [
  { turn: prompt },
  wait(5),
  ...started(index),
  init(),
];
const retry = (attempt: number, value: Record<string, unknown> = {}) =>
  system("api_retry", {
    attempt,
    max_retries: 10,
    retry_delay_ms: 500 * attempt,
    error_status: 529,
    error: "overloaded",
    ...value,
  });
const limit = (value: Record<string, unknown>) =>
  frame({ type: "rate_limit_event", rate_limit_info: value });

const TAPES = [
  "simple",
  "multi_turn",
  "multi_turn_restart",
  "claude_auto_mode",
  "claude_idle_resume",
  "claude_result_is_error",
  "claude_auto_mode_unavailable",
  "claude_background_subagent_after_root",
  "claude_background_subagent_lifecycle",
  "claude_background_task_interrupt",
  "claude_compact_after_peer_turn",
  "claude_compact_after_peer_turn_no_echo",
  "claude_subagent_resume_after_restart",
  "claude_local_bash_task",
  "claude_mcp_tool_presentation",
  "claude_nested_subagent_model",
  "command_output_streaming",
  "message_steering",
  "subagent",
  "tool_call_denied_write",
  "tool_call_read_only",
  "tool_call_read_only_on_request",
  "tool_call_workspace_never",
  "turn_interrupt",
  "turn_interrupt_mid_tool",
  "turn_interrupt_restart",
  "usage_limit",
  "web_search",
];

// ---- Work in the background, and the turns Claude starts by itself ----

const roster = (...tasks: ReadonlyArray<Record<string, unknown>>) =>
  system("background_tasks_changed", { tasks });
const shell = (task: string, description = "Build") => ({
  task_id: task,
  task_type: "local_bash",
  description,
});
const shellStarted = (task: string, tool: string, more: Record<string, unknown> = {}) =>
  system("task_started", { task_id: task, tool_use_id: tool, description: "Build", task_type: "local_bash", ...more });
const ended = (task: string, more: Record<string, unknown> = {}) =>
  system("task_notification", { task_id: task, status: "completed", output_file: "", summary: `Task ${task} completed`, ...more });
const inBackground = (task: string, tool: string, command = "make all", more: Record<string, unknown> = {}) => [
  uses(`msg_${tool}`, tool, "Bash", { command, run_in_background: true, description: "Build" }),
  shellStarted(task, tool, more),
  roster(shell(task)),
  toolResult(tool, `Command running in background with ID: ${task}`, {
    tool_use_result: { stdout: "", stderr: "", interrupted: false, backgroundTaskId: task },
  }),
];
const agentStarted = (task: string, tool: string, more: Record<string, unknown> = {}) =>
  system("task_started", { task_id: task, tool_use_id: tool, description: "Look around", task_type: "local_agent", subagent_type: "Explore", prompt: "Look at the files", is_backgrounded: true, ...more });
const agentInBackground = (task: string, tool: string) => [
  uses(`msg_${tool}`, tool, "Agent", { description: "Look around", prompt: "Look at the files", subagent_type: "Explore", run_in_background: true }),
  agentStarted(task, tool),
  toolResult(tool, [{ type: "text", text: "Async agent launched successfully.\nagentId: a1" }], {
    tool_use_result: { isAsync: true, status: "async_launched", agentId: task, description: "Look around", prompt: "Look at the files" },
  }),
];
const origin = (more: Record<string, unknown> = {}) => ({ origin: { kind: "task-notification", ...more } });
const nothing = () => result({ num_turns: 0, result: "", ...origin() });

// A wakeup Claude schedules `seconds` after the recording starts.
const wakeup = (tool: string, seconds: number, more: Record<string, unknown> = {}) => [
  uses(`msg_${tool}`, tool, "ScheduleWakeup", { delaySeconds: seconds, reason: "Look again", prompt: "Look again", ...more }),
  toolResult(tool, "Next wakeup scheduled.", {
    tool_use_result: { scheduledFor: seconds === 0 ? 0 : START + seconds * 1000, clampedDelaySeconds: seconds },
  }),
];
const job = (id: string, schedule: string) => ({ id, schedule, recurring: true, prompt: "Check the build" });

// A workflow Claude runs in its own session.
const workflowStarted = (task: string, tool: string, transcriptDir = "/nonexistent/wf_1") => [
  uses(`msg_${tool}`, tool, "Workflow", { script: "export const meta = { name: 'review' }" }),
  system("task_started", { task_id: task, tool_use_id: tool, description: "Review the files", task_type: "local_workflow", workflow_name: "review", prompt: "export const meta = { name: 'review' }" }),
  toolResult(tool, "Workflow launched in background.", {
    tool_use_result: { status: "async_launched", taskType: "local_workflow", taskId: task, runId: "wf_1", transcriptDir, scriptPath: "/nonexistent/review.js", workflowName: "review" },
  }),
];
const member = (index: number, state: string, more: Record<string, unknown> = {}) => ({
  type: "workflow_agent",
  index,
  label: `reader ${index}`,
  state,
  phaseIndex: 0,
  phaseTitle: "Read",
  queuedAt: 1_700_000_000_000,
  ...more,
});
const snapshot = (task: string, tool: string, members: ReadonlyArray<unknown>, more: Record<string, unknown> = {}) =>
  system("task_progress", {
    task_id: task,
    tool_use_id: tool,
    description: "Read",
    usage: { total_tokens: 500, tool_uses: 1, duration_ms: 20 },
    workflow_progress: [{ type: "workflow_phase", index: 0, title: "Read" }, ...members],
    ...more,
  });
const running = { startedAt: 1_700_000_001_000, agentId: "agent-one", model: "claude-haiku-4-5", promptPreview: "Read a.ts" };

// The transcripts of a workflow's agents.
const RUN = "projects/-workspace/s1/subagents/workflows/wf_1";
const writes = (uuid: string, type: string, message: Record<string, unknown>, more: Record<string, unknown> = {}) =>
  `${JSON.stringify({ type, uuid, timestamp: "2026-01-02T03:04:06.000Z", ...more, message: { role: type, ...message } })}\n`;
const replies = (uuid: string, id: string, content: ReadonlyArray<unknown>, stop_reason: string | null = null, more: Record<string, unknown> = {}) =>
  writes(uuid, "assistant", { id, content, stop_reason }, more);
const gets = (uuid: string, tool: string, content: string, more: Record<string, unknown> = {}) =>
  writes(uuid, "user", { content: [{ type: "tool_result", tool_use_id: tool, content, ...more }] });
const call = (id: string, name: string, input: unknown) => ({ type: "tool_use", id, name, input });
// What Claude keeps beside a subagent's transcript, and a reply in it.
const launched = (agent: string, toolUseId: string) => ({ file: `projects/-workspace/${SESSION}/subagents/agent-${agent}.meta.json`, text: JSON.stringify({ agentType: "Explore", toolUseId }) });
const answered = (uuid: string, parentUuid: string, model: string) =>
  writes(uuid, "assistant", { id: `m-${uuid}`, model, content: [{ type: "text", text: "Seen." }], stop_reason: "end_turn" }, { parentUuid });
const said = (value: string) => ({ type: "text", text: value });
const transcript = (agent: string, ...lines: ReadonlyArray<string>) => ({ file: `${RUN}/agent-${agent}.jsonl`, text: lines.join("") });
const done = { ...running, lastProgressAt: 1_700_000_005_000, resultPreview: "a.ts is fine" };
// The transcript of a subagent of the session.
const own = (agent: string, ...lines: ReadonlyArray<string>) => ({ file: `projects/-workspace/${SESSION}/subagents/agent-${agent}.jsonl`, text: lines.join("") });

export const scenarios = (tape: (name: string) => Scenario): ReadonlyArray<Scenario> => [
  ...TAPES.map(tape),
  {
    name: "text_streaming",
    steps: [
      ...begin("Say hello"),
      system("status", { status: "requesting" }),
      messageStart("msg_1"),
      blockStart(0, { type: "text", text: "" }),
      text(0, "Hel"),
      wait(20),
      text(0, "lo, "),
      wait(20),
      text(0, "wor"),
      wait(30),
      text(0, "ld."),
      wait(100),
      text(0, " More"),
      wait(10),
      says("msg_1", "Hello, world. More"),
      blockStop(0),
      messageDelta("end_turn"),
      messageStop(),
      wait(40),
      result({ result: "Hello, world. More" }),
      lifecycle("completed"),
    ],
  },
  {
    name: "reasoning_streaming",
    steps: [
      ...begin("Think"),
      messageStart("msg_1"),
      blockStart(0, { type: "thinking", thinking: "", signature: "" }),
      thinking(0, "First "),
      wait(60),
      thinking(0, "thought"),
      wait(10),
      delta(0, { type: "signature_delta", signature: "abc" }),
      assistant("msg_1", [{ type: "thinking", thinking: "First thought", signature: "abc" }]),
      blockStop(0),
      blockStart(1, { type: "thinking", thinking: "" }),
      thinking(1, "Second"),
      wait(70),
      assistant("msg_1", [{ type: "thinking", thinking: "Second", signature: "d" }]),
      blockStop(1),
      blockStart(2, { type: "text", text: "" }),
      text(2, "Answer"),
      wait(55),
      says("msg_1", "Answer"),
      blockStop(2),
      messageDelta("end_turn"),
      messageStop(),
      result({ result: "Answer" }),
      { turn: "Again" },
      ...started(1),
      init(),
      assistant("msg_2", [{ type: "redacted_thinking", data: "x" }]),
      assistant("msg_2", [{ type: "thinking", thinking: "", signature: "d" }]),
      says("msg_2", "Second answer"),
      wait(5),
      result({ result: "Second answer", total_cost_usd: 0.05 }),
    ],
  },
  {
    name: "tools_streaming",
    steps: [
      ...begin("Use tools"),
      messageStart("msg_1"),
      blockStart(0, { type: "text", text: "" }),
      text(0, "Looking."),
      wait(60),
      says("msg_1", "Looking."),
      blockStop(0),
      blockStart(1, { type: "tool_use", id: "toolu_1", name: "Bash", input: {} }),
      input(1, '{"command": "ls'),
      wait(60),
      input(1, ' -la", "description": "List'),
      wait(60),
      input(1, ' files"}'),
      uses("msg_1", "toolu_1", "Bash", { command: "ls -la", description: "List files" }),
      blockStop(1),
      messageDelta("tool_use"),
      messageStop(),
      wait(300),
      toolResult("toolu_1", "total 0\nfile.txt", {
        tool_use_result: { stdout: "total 0\nfile.txt", stderr: "", interrupted: false, isImage: false },
      }),
      messageStart("msg_2"),
      blockStart(0, { type: "tool_use", id: "toolu_2", name: "Write", input: {} }),
      input(0, '{"file_path": "/workspace/new.txt", "content": "one\\ntwo\\n'),
      wait(60),
      input(0, 'three\\n"}'),
      uses("msg_2", "toolu_2", "Write", {
        file_path: "/workspace/new.txt",
        content: "one\ntwo\nthree\n",
      }),
      blockStop(0),
      toolResult("toolu_2", "File created successfully at: /workspace/new.txt", {
        tool_use_result: {
          type: "create",
          filePath: "/workspace/new.txt",
          content: "one\ntwo\nthree\n",
          structuredPatch: [],
          originalFile: null,
        },
      }),
      uses("msg_3", "toolu_3", "Edit", {
        file_path: "/workspace/new.txt",
        old_string: "two",
        new_string: "2",
      }),
      toolResult("toolu_3", "The file /workspace/new.txt has been updated.", {
        tool_use_result: {
          filePath: "/workspace/new.txt",
          oldString: "two",
          newString: "2",
          originalFile: "one\ntwo\nthree\n",
          structuredPatch: [
            { oldStart: 1, oldLines: 3, newStart: 1, newLines: 3, lines: [" one", "-two", "+2", " three"] },
          ],
          userModified: false,
          replaceAll: false,
        },
      }),
      uses("msg_4", "toolu_4", "Edit", {
        file_path: "/workspace/none.txt",
        old_string: "a",
        new_string: "b",
      }),
      toolResult("toolu_4", "<tool_use_error>File does not exist.</tool_use_error>", {
        tool_use_result: "Error: File does not exist.",
      }, true),
      says("msg_5", "Done."),
      result(),
    ],
  },
  {
    name: "tools_kinds",
    steps: [
      ...begin("Use many tools"),
      assistant("msg_1", [
        { type: "tool_use", id: "toolu_r", name: "Read", input: { file_path: "/workspace/a.ts", offset: 3, limit: 9 } },
      ]),
      assistant("msg_1", [
        { type: "tool_use", id: "toolu_g", name: "Grep", input: { pattern: "foo", path: "/workspace/src" } },
      ]),
      assistant("msg_1", [
        { type: "tool_use", id: "toolu_l", name: "Glob", input: { pattern: "**/*.rs" } },
      ]),
      wait(30),
      toolResult("toolu_g", "src/a.ts:1:foo", { tool_use_result: { mode: "content", numFiles: 1, filenames: ["src/a.ts"], content: "src/a.ts:1:foo", numLines: 1 } }),
      toolResult("toolu_r", "1\tconst a = 1;", { tool_use_result: { type: "text", file: { filePath: "/workspace/a.ts", content: "const a = 1;", numLines: 1, startLine: 3, totalLines: 3 } } }),
      toolResult("toolu_l", "No files found", { tool_use_result: { filenames: [], durationMs: 3, numFiles: 0, truncated: false } }),
      uses("msg_2", "toolu_f", "WebFetch", { url: "https://example.com/a", prompt: "Summarise" }),
      toolResult("toolu_f", "An example.", { tool_use_result: { bytes: 10, code: 200, codeText: "OK", result: "An example.", durationMs: 5, url: "https://example.com/a" } }),
      uses("msg_2", "toolu_w", "WebSearch", { query: "rust" }),
      toolResult("toolu_w", 'Web search results for query: "rust"\n\nLinks: [{"title":"Rust","url":"https://rust-lang.org"}]', {
        tool_use_result: { query: "rust", results: [{ tool_use_id: "x", content: [{ title: "Rust", url: "https://rust-lang.org" }] }, "Rust is a language."], durationSeconds: 1 },
      }),
      uses("msg_3", "toolu_m", "mcp__docs__find_page", { title: "Start" }),
      toolResult("toolu_m", [{ type: "text", text: "Found" }], { tool_use_result: [{ type: "text", text: "Found" }] }),
      uses("msg_3", "toolu_b", "Bash", { command: "exit 3" }),
      toolResult("toolu_b", "Exit code 3\nno", { tool_use_result: "Error: Exit code 3\nno" }, true),
      uses("msg_3", "toolu_n", "NotebookEdit", { notebook_path: "/workspace/n.ipynb", new_source: "x = 1", cell_id: "c1", edit_mode: "replace" }),
      toolResult("toolu_n", "Updated cell c1", {}),
      uses("msg_3", "toolu_s", "Skill", { skill: "deploy", args: "now" }),
      toolResult("toolu_s", "Launching skill: deploy", { tool_use_result: { success: true, commandName: "deploy" } }),
      uses("msg_3", "toolu_u", "SomethingNew", { a: 1, b: ["x"] }),
      toolResult("toolu_u", [{ type: "text", text: "one" }, { type: "text", text: "two" }]),
      uses("msg_3", "toolu_d", "Bash", { command: "rm -rf /" }),
      toolResult("toolu_d", "The user doesn't want to proceed with this tool use. The tool use was rejected (eg. if it was a file edit, the new_string was NOT written to the file). STOP what you are doing and wait for the user to tell you how to proceed.", { tool_use_result: "User rejected tool use" }, true),
      uses("msg_4", "toolu_open", "Bash", { command: "sleep 1" }),
      says("msg_5", "All done."),
      result(),
    ],
  },
  {
    name: "plans",
    steps: [
      ...begin("Plan it"),
      uses("msg_1", "toolu_1", "TodoWrite", {
        todos: [
          { content: "First", status: "in_progress", activeForm: "Doing first" },
          { content: "Second", status: "pending", activeForm: "Doing second" },
        ],
      }),
      wait(10),
      toolResult("toolu_1", "Todos have been modified successfully.", {
        tool_use_result: { oldTodos: [], newTodos: [] },
      }),
      uses("msg_2", "toolu_2", "TodoWrite", {
        todos: [
          { content: "First", status: "completed", activeForm: "Doing first" },
          { content: "Second", status: "in_progress", activeForm: "Doing second" },
        ],
      }),
      toolResult("toolu_2", "Todos have been modified successfully.", {
        tool_use_result: { oldTodos: [], newTodos: [] },
      }),
      says("msg_3", "Done."),
      result(),
    ],
  },
  {
    name: "task_list",
    steps: [
      ...begin("Track it"),
      uses("msg_1", "toolu_1", "TaskCreate", { subject: "First", description: "Do the first", activeForm: "Doing first" }),
      toolResult("toolu_1", "Task #1 created successfully: First", { tool_use_result: { task: { id: "1", subject: "First" } } }),
      uses("msg_1", "toolu_2", "TaskCreate", { subject: "Second", description: "Do the second" }),
      toolResult("toolu_2", "Task #2 created successfully: Second", { tool_use_result: { task: { id: "2", subject: "Second" } } }),
      wait(10),
      uses("msg_2", "toolu_3", "TaskUpdate", { taskId: "1", status: "in_progress" }),
      toolResult("toolu_3", "Updated task #1 status", { tool_use_result: { success: true, taskId: "1", updatedFields: ["status"], statusChange: { from: "pending", to: "in_progress" } } }),
      uses("msg_3", "toolu_4", "TaskUpdate", { taskId: "1", status: "completed" }),
      toolResult("toolu_4", "Updated task #1 status", { tool_use_result: { success: true, taskId: "1", updatedFields: ["status"], statusChange: { from: "in_progress", to: "completed" } } }),
      uses("msg_3", "toolu_5", "TaskList", {}),
      toolResult("toolu_5", "#1 [completed] First\n#2 [pending] Second", { tool_use_result: { tasks: [{ id: "1", subject: "First", status: "completed", blockedBy: [] }, { id: "2", subject: "Second", status: "pending", blockedBy: [] }] } }),
      uses("msg_3", "toolu_6", "TaskUpdate", { taskId: "2", status: "deleted" }),
      toolResult("toolu_6", "Updated task #2 deleted", { tool_use_result: { success: true, taskId: "2", updatedFields: ["deleted"], statusChange: { from: "pending", to: "deleted" } } }),
      result(),
    ],
  },
  {
    name: "proposed_plan",
    runtimePolicy: { interactionMode: "plan" },
    steps: [
      { turn: "Propose" },
      ...started(),
      init({ permissionMode: "plan" }),
      says("msg_1", "Here is my plan."),
      uses("msg_1", "toolu_1", "ExitPlanMode", { plan: "# Plan\n\n1. Do it\n", planFilePath: "/workspace/plan.md" }),
      { permission: { toolName: "ExitPlanMode", toolInput: { plan: "# Plan\n\n1. Do it\n" }, toolUseID: "toolu_1" } },
      wait(10),
      toolResult("toolu_1", "The plan was shown.", {}, true),
      says("msg_2", "Waiting for you."),
      result(),
    ],
  },
  {
    name: "abandoned_attempts",
    steps: [
      ...begin("Try"),
      messageStart("msg_1"),
      blockStart(0, { type: "thinking", thinking: "" }),
      thinking(0, "Half a"),
      wait(60),
      blockStop(0),
      blockStart(1, { type: "text", text: "" }),
      text(1, "Half an answ"),
      wait(60),
      retry(1),
      wait(500),
      retry(2, { error_status: null, error: "unknown" }),
      wait(1000),
      messageStart("msg_2"),
      blockStart(0, { type: "text", text: "" }),
      text(0, "The whole answer"),
      wait(60),
      says("msg_2", "The whole answer"),
      blockStop(0),
      messageDelta("end_turn"),
      messageStop(),
      result({ result: "The whole answer" }),
    ],
  },
  {
    name: "abandoned_tool",
    steps: [
      ...begin("Try a tool"),
      messageStart("msg_1"),
      blockStart(0, { type: "tool_use", id: "toolu_1", name: "Bash", input: {} }),
      input(0, '{"command": "echo'),
      wait(60),
      messageStart("msg_2"),
      blockStart(0, { type: "tool_use", id: "toolu_2", name: "Bash", input: {} }),
      input(0, '{"command": "echo 2"}'),
      uses("msg_2", "toolu_2", "Bash", { command: "echo 2" }),
      blockStop(0),
      messageStop(),
      toolResult("toolu_2", "2", { tool_use_result: { stdout: "2", stderr: "", interrupted: false } }),
      says("msg_3", "Echoed."),
      result(),
    ],
  },
  {
    name: "api_error_result",
    steps: [
      ...begin("Fail"),
      retry(1),
      wait(500),
      says("msg_1", "API Error: 529 Overloaded", { error: "server_error", isApiErrorMessage: true }),
      result({ is_error: true, result: "API Error: 529 Overloaded", api_error_status: 529, terminal_reason: "api_error" }),
      { turn: "Again" },
      ...started(1),
      init(),
      says("msg_2", "Works."),
      result({ result: "Works." }),
    ],
  },
  {
    name: "signed_out",
    steps: [
      ...begin("Hi"),
      says("msg_1", "Not logged in · Please run /login", { error: "authentication_failed" }),
      result({ is_error: true, result: "Not logged in · Please run /login" }),
    ],
  },
  {
    name: "execution_errors",
    steps: [
      ...begin("Hi"),
      result({ subtype: "error_during_execution", is_error: true, result: undefined, errors: ["Something broke", "badly"], terminal_reason: undefined }),
      { turn: "Two" },
      ...started(1),
      init(),
      says("msg_1", "On it."),
      result({ subtype: "error_max_turns", is_error: true, result: undefined, errors: [], num_turns: 9, terminal_reason: "max_turns" }),
    ],
  },
  {
    name: "prompt_too_long",
    steps: [
      ...begin("Hi"),
      says("msg_1", "Prompt is too long", { error: "invalid_request" }),
      result({ is_error: true, result: "Prompt is too long", terminal_reason: "prompt_too_long" }),
    ],
  },
  {
    name: "limits",
    steps: [
      ...begin("Hi"),
      limit({ status: "allowed", resetsAt: 1767330000, rateLimitType: "five_hour", overageStatus: "allowed", isUsingOverage: false }),
      limit({ status: "allowed_warning", resetsAt: 1767330000, rateLimitType: "seven_day", utilization: 0.9 }),
      limit({ status: "rejected", resetsAt: 1767330000, rateLimitType: "five_hour", overageStatus: "rejected", overageDisabledReason: "org_level_disabled" }),
      says("msg_1", "You've hit your limit · resets 5am (UTC)", { error: "rate_limit" }),
      result({ is_error: true, result: "You've hit your limit · resets 5am (UTC)", api_error_status: 429 }),
    ],
  },
  {
    name: "compaction",
    steps: [
      ...begin("Go on"),
      system("status", { status: "compacting" }),
      wait(500),
      system("status", { status: null, compact_result: "success" }),
      init(),
      system("compact_boundary", { compact_metadata: { trigger: "auto", pre_tokens: 150000, post_tokens: 20000, duration_ms: 400 } }),
      frame({
        type: "user",
        message: { role: "user", content: "This session is being continued from a previous conversation. Summary: things." },
        parent_tool_use_id: null,
        isSynthetic: true,
        isReplay: false,
      }),
      says("msg_1", "Going on."),
      result({ result: "Going on." }),
    ],
  },
  {
    name: "compaction_failed",
    steps: [
      ...begin("/compact"),
      system("status", { status: "compacting" }),
      wait(100),
      system("status", { status: null, compact_result: "failed", compact_error: "Not enough messages to compact." }),
      result({ result: "", num_turns: 0 }),
    ],
  },
  {
    name: "process_failed",
    steps: [
      ...begin("Hi"),
      uses("msg_1", "toolu_1", "Bash", { command: "sleep 100" }),
      wait(10),
      { exit: "Claude Code process exited with code 1" },
      { turn: "Again" },
      ...started(1),
      init(),
      says("msg_2", "Back."),
      result(),
    ],
  },
  {
    name: "process_ended",
    steps: [
      ...begin("Hi"),
      messageStart("msg_1"),
      blockStart(0, { type: "text", text: "" }),
      text(0, "Half"),
      { exit: null },
    ],
  },
  {
    name: "interrupted_text",
    steps: [
      ...begin("Hi"),
      messageStart("msg_1"),
      blockStart(0, { type: "text", text: "" }),
      text(0, "Half a sen"),
      wait(60),
      text(0, "tence"),
      { interrupt: true },
      wait(100),
      { turn: "Again" },
      wait(10),
      ...started(1),
      init(),
      says("msg_2", "Hello again."),
      result(),
    ],
  },
  {
    name: "steers",
    steps: [
      ...begin("Hi"),
      uses("msg_1", "toolu_1", "Bash", { command: "ls" }),
      { steer: "Also this" },
      lifecycle("queued", 1),
      wait(10),
      toolResult("toolu_1", "a", { tool_use_result: { stdout: "a", stderr: "", interrupted: false } }),
      lifecycle("started", 1),
      says("msg_2", "Both done.", { user_message_uuids: ["$prompt:1"] }),
      lifecycle("completed", 1),
      result(),
    ],
  },
  {
    name: "silence",
    steps: [
      ...begin("Hi"),
      says("msg_1", "Working."),
      uses("msg_1", "toolu_1", "Bash", { command: "ls" }),
      toolResult("toolu_1", "a", { tool_use_result: { stdout: "a", stderr: "", interrupted: false } }),
      wait(5 * 60_000),
      wait(6 * 60_000),
    ],
  },
  {
    name: "subagents",
    steps: [
      ...begin("Delegate"),
      uses("msg_1", "toolu_a", "Agent", { description: "Look around", prompt: "Look at the files", subagent_type: "Explore" }),
      system("task_started", { task_id: "a1", tool_use_id: "toolu_a", description: "Look around", task_type: "local_agent", subagent_type: "Explore", prompt: "Look at the files" }),
      frame({ type: "user", message: { role: "user", content: [{ type: "text", text: "Look at the files" }] }, parent_tool_use_id: "toolu_a", subagent_type: "Explore", task_description: "Look around" }),
      wait(10),
      uses("msg_s1", "toolu_s1", "Read", { file_path: "/workspace/a.ts" }, { parent_tool_use_id: "toolu_a" }),
      system("task_progress", { task_id: "a1", tool_use_id: "toolu_a", description: "Reading a.ts", usage: { total_tokens: 500, tool_uses: 1, duration_ms: 20 }, last_tool_name: "Read" }),
      toolResult("toolu_s1", "1\ta", { parent_tool_use_id: "toolu_a" }),
      says("msg_s2", "There is one file.", { parent_tool_use_id: "toolu_a" }),
      system("task_notification", { task_id: "a1", tool_use_id: "toolu_a", status: "completed", output_file: "", summary: "Look around", usage: { total_tokens: 900, tool_uses: 1, duration_ms: 40 } }),
      wait(10),
      toolResult("toolu_a", [{ type: "text", text: "There is one file." }], {
        tool_use_result: { status: "completed", prompt: "Look at the files", agentId: "a1", agentType: "Explore", content: [{ type: "text", text: "There is one file." }], totalDurationMs: 40, totalTokens: 900, totalToolUseCount: 1, usage: USAGE },
      }),
      says("msg_2", "One file."),
      result(),
    ],
  },
  {
    name: "goals",
    steps: [
      ...begin("/goal ship it"),
      synthetic("Goal set: ship it"),
      says("msg_1", "Working on it."),
      frame({
        type: "user",
        message: { role: "user", content: "Stop hook feedback:\n[ship it]: tests still fail" },
        parent_tool_use_id: null,
        isSynthetic: true,
      }),
      wait(10),
      says("msg_2", "Shipped."),
      result({ result: "Shipped." }),
      { turn: "/goal clear" },
      ...started(1),
      init(),
      synthetic("Goal cleared: ship it"),
      result({ result: "Goal cleared: ship it", num_turns: 0 }),
    ],
  },
  {
    name: "notices",
    steps: [
      ...begin("Hi"),
      system("informational", { level: "info", content: "Quiet." }),
      system("informational", { level: "warning", content: "Careful with that." }),
      system("model_refusal_fallback", {
        trigger: "refusal",
        direction: "fallback",
        original_model: MODEL,
        fallback_model: "claude-haiku-4-5-20251001",
        request_id: null,
        content: "Switched to another model.",
      }),
      says("msg_1", "Hello."),
      system("informational", { level: "notice", content: "Stop says: fine" }),
      system("informational", { level: "warning", content: "Stopped by a hook.", prevent_continuation: true }),
      system("notification", { key: "k", text: "Something", priority: "low" }),
      system("local_command_output", { content: "Command output" }),
      result({ result: "Hello." }),
    ],
  },
  {
    name: "only_a_result",
    steps: [
      ...begin("/cost"),
      result({ result: "Total cost: $0", num_turns: 0 }),
      { turn: "/context" },
      ...started(1),
      synthetic("## Context Usage\n\n**Tokens:** 20k / 200k (10%)"),
      result({ result: "## Context Usage", num_turns: 0 }),
    ],
  },
  {
    name: "other_session",
    steps: [
      ...begin("Hi"),
      says("msg_1", "Hello."),
      result({ result: "Hello." }),
      { turn: "/clear" },
      ...started(1),
      inSession("22222222-2222-4222-8222-222222222222", init()),
      inSession("22222222-2222-4222-8222-222222222222", result({ result: "", num_turns: 0 })),
      wait(10),
      { turn: "New start" },
      ...started(2),
      inSession("22222222-2222-4222-8222-222222222222", init()),
      inSession("22222222-2222-4222-8222-222222222222", says("msg_2", "Fresh.")),
      inSession("22222222-2222-4222-8222-222222222222", result({ result: "Fresh." })),
    ],
  },
  {
    name: "before_the_echo",
    steps: [
      ...begin("Hi"),
      says("msg_1", "Hello."),
      result({ result: "Hello." }),
      lifecycle("completed"),
      { turn: "Next" },
      lifecycle("queued", 1),
      init(),
      says("msg_x", "Something else first."),
      result({ result: "Something else first." }),
      lifecycle("started", 1),
      init(),
      says("msg_2", "Now you."),
      result({ result: "Now you.", total_cost_usd: 0.04 }),
    ],
  },
  {
    name: "steer_unread",
    steps: [
      ...begin("Hi"),
      says("msg_1", "Working."),
      { steer: "Also this", requeuedIfUnread: true },
      lifecycle("queued", 1),
      { interrupt: true },
      wait(20),
    ],
  },
  {
    name: "steer_new_segment",
    steps: [
      ...begin("Hi"),
      says("msg_1", "Working."),
      { steer: "Also this" },
      lifecycle("queued", 1),
      result({ result: "Working." }),
      lifecycle("completed", 0),
      wait(20),
      lifecycle("started", 1),
      init(),
      says("msg_2", "Also done."),
      result({ result: "Also done.", total_cost_usd: 0.02 }),
      lifecycle("completed", 1),
    ],
  },
  {
    name: "patches",
    steps: [
      ...begin("Edit"),
      uses("msg_1", "toolu_1", "MultiEdit", {
        file_path: "/workspace/a.txt",
        edits: [
          { old_string: "a", new_string: "b" },
          { old_string: "c", new_string: "d" },
        ],
      }),
      toolResult("toolu_1", "Applied 2 edits"),
      uses("msg_2", "toolu_2", "Write", { file_path: "/workspace/a b.txt", content: "new\n" }),
      toolResult("toolu_2", "The file has been updated.", {
        tool_use_result: {
          type: "update",
          filePath: "/workspace/a b.txt",
          content: "new\n",
          structuredPatch: [{ oldStart: 1, oldLines: 1, newStart: 1, newLines: 1, lines: ["-old", "+new"] }],
          originalFile: "old\n",
        },
      }),
      uses("msg_3", "toolu_3", "Edit", { file_path: "/workspace/c.txt", old_string: "x\ny", new_string: "z", replace_all: true }),
      result(),
    ],
  },
  {
    name: "background_command",
    steps: [
      ...begin("Run it"),
      uses("msg_1", "toolu_1", "Bash", { command: "sleep 100", run_in_background: true, description: "Sleep" }),
      system("task_started", { task_id: "b1", tool_use_id: "toolu_1", description: "Sleep", task_type: "local_bash" }),
      toolResult("toolu_1", "Command running in background with ID: b1", {
        tool_use_result: { stdout: "", stderr: "", interrupted: false, backgroundTaskId: "b1" },
      }),
      says("msg_2", "Started."),
      result(),
    ],
  },
  {
    name: "images_and_long_output",
    steps: [
      ...begin("Look"),
      uses("msg_1", "toolu_1", "Read", { file_path: "/workspace/a.png" }),
      toolResult("toolu_1", [
        { type: "image", source: { type: "base64", media_type: "image/png", data: "iVBORw0KGgo=" } },
      ]),
      uses("msg_1", "toolu_2", "Bash", { command: "yes | head" }),
      toolResult("toolu_2", "y\n".repeat(20000)),
      uses("msg_1", "toolu_3", "mcp__shots__take", {}),
      toolResult("toolu_3", [
        { type: "text", text: "Here" },
        { type: "image", source: { type: "base64", media_type: "image/png", data: "iVBORw0KGgo=" } },
      ]),
      result(),
    ],
  },
  {
    name: "wake_command",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1"),
      says("msg_2", "Started."),
      result(),
      wait(5000),
      roster(),
      ended("b1"),
      init(),
      { wake: true },
      messageStart("msg_3"),
      blockStart(0, { type: "text", text: "" }),
      text(0, "It is built."),
      wait(100),
      blockStop(0),
      says("msg_3", "It is built."),
      result({ ...origin(), result: "It is built." }),
      ...begin("Thanks", 1),
      says("msg_4", "You are welcome."),
      result(),
    ],
  },
  {
    name: "wake_that_is_over",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1"),
      result(),
      wait(1000),
      ended("b1", { status: "failed", summary: "" }),
      roster(),
      wait(20),
      init(),
      uses("msg_3", "toolu_3", "Read", { file_path: "/workspace/log" }),
      toolResult("toolu_3", "1\tno rule"),
      says("msg_4", "It failed."),
      result({ ...origin(), result: "It failed." }),
      wait(50),
      { wake: true },
    ],
  },
  {
    name: "wake_of_a_subagent",
    steps: [
      ...begin("Delegate"),
      ...agentInBackground("a1", "toolu_a"),
      says("msg_2", "It looks around."),
      result(),
      wait(100),
      uses("msg_s1", "toolu_s1", "Read", { file_path: "/workspace/a.ts" }, { parent_tool_use_id: "toolu_a" }),
      toolResult("toolu_s1", "1\ta", { parent_tool_use_id: "toolu_a" }),
      system("task_progress", { task_id: "a1", tool_use_id: "toolu_a", description: "Reading a.ts" }),
      says("msg_s2", "One file.", { parent_tool_use_id: "toolu_a" }),
      ended("a1", { tool_use_id: "toolu_a", summary: "One file." }),
      { wake: true },
      init(),
      says("msg_3", "There is one file."),
      result(origin()),
    ],
  },
  {
    name: "wake_never_opened",
    steps: [
      ...begin("Delegate"),
      ...agentInBackground("a1", "toolu_a"),
      result(),
      ended("a1", { tool_use_id: "toolu_a", status: "stopped", summary: "Look around" }),
      { wake: true },
      wait(119999),
      wait(1),
      ...begin("Go on", 1),
      says("msg_3", "Yes."),
      result(),
    ],
  },
  {
    name: "wake_before_the_prompt",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1"),
      says("msg_2", "Started.", { user_message_uuid: "$prompt:0" }),
      result({ user_message_uuid: "$prompt:0" }),
      { turn: "And now?" },
      ended("b1"),
      roster(),
      init(),
      says("msg_3", "It is built."),
      result({ ...origin(), result: "It is built." }),
      ...started(1),
      init(),
      says("msg_4", "Now we test.", { user_message_uuid: "$prompt:1" }),
      result({ user_message_uuid: "$prompt:1" }),
      { wake: true },
    ],
  },
  {
    name: "wake_taken_in",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1"),
      result(),
      ended("b1"),
      init(),
      says("msg_3", "It is built."),
      { turn: "And now?" },
      ...started(1),
      says("msg_4", "Now we test.", { user_message_uuid: "$prompt:1" }),
      result({ user_message_uuid: "$prompt:1" }),
      { wake: true },
    ],
  },
  {
    name: "wake_retired",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1"),
      ...inBackground("b2", "toolu_2"),
      result(),
      ended("b1"),
      init(),
      says("msg_3", "One is built."),
      { retire: 0 },
      says("msg_4", "Nobody reads this."),
      result(origin()),
      ended("b2"),
      init(),
      says("msg_5", "Both are built."),
      { wake: true },
      result(origin()),
      { retire: 0 },
    ],
  },
  {
    name: "wake_retired_before_it_opened",
    steps: [
      ...begin("Delegate"),
      ...agentInBackground("a1", "toolu_a"),
      ...agentInBackground("a2", "toolu_b"),
      result(),
      ended("a1", { tool_use_id: "toolu_a", summary: "One file." }),
      { retire: 0 },
      nothing(),
      ended("a2", { tool_use_id: "toolu_b", summary: "Two files." }),
      init(),
      says("msg_5", "Two files."),
      result(origin()),
      { retire: 1 },
      ...begin("Go on", 1),
      says("msg_6", "Yes."),
      result(),
    ],
  },
  {
    name: "wake_of_a_dead_process",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1"),
      ...inBackground("b2", "toolu_2"),
      ...agentInBackground("a1", "toolu_a"),
      result(),
      ended("b1"),
      init(),
      says("msg_3", "One is"),
      { exit: "broken" },
      { wake: true },
    ],
  },
  {
    name: "wake_never_told",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1"),
      { await: ["b1"], needsUserAction: true },
      ...inBackground("b2", "toolu_2"),
      result(),
      ended("b1"),
      { exit: "broken" },
      ...begin("Go on", 1),
      says("msg_3", "Yes."),
      result(),
    ],
  },
  {
    name: "notified_in_the_turn",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1"),
      ...inBackground("b2", "toolu_2", "make test", { description: "Test" }),
      ended("b1", { run_id: "r1" }),
      roster(shell("b2", "Test")),
      uses("msg_3", "toolu_3", "Read", { file_path: "/workspace/log" }),
      toolResult("toolu_3", "1\tok"),
      ended("b2", { run_id: "r2", status: "failed" }),
      roster(),
      says("msg_4", "One is built."),
      result(),
      wait(10),
      init(),
      says("msg_5", "The test failed."),
      { wake: true },
      result({ ...origin({ runId: "r2" }), result: "The test failed." }),
      ...begin("Go on", 1),
      result(),
    ],
  },
  {
    name: "lifecycle_results",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1"),
      ended("b1", { run_id: "r1" }),
      result(),
      result({ num_turns: 0, result: "", ...origin({ runId: "r1" }) }),
      ...inBackground("b2", "toolu_2"),
      ended("b2"),
      nothing(),
      init(),
      nothing(),
      says("msg_5", "Hm."),
      { wake: true },
      nothing(),
      result(origin()),
      ...begin("Go on", 1),
      ended("b9"),
      result({ num_turns: 0, result: "", ...origin() }),
      says("msg_6", "Yes."),
      result({ ...origin(), result: "Yes." }),
    ],
  },
  {
    name: "waiting_for_tasks",
    steps: [
      ...begin("Build it"),
      { await: ["b1"] },
      ...inBackground("b1", "toolu_1"),
      { await: ["b1", "b1", "nope"], needsUserAction: true },
      roster(shell("b1", "Build all")),
      { await: ["b1"], awaited: false },
      { await: ["b1"] },
      ended("b1"),
      { await: ["b1"] },
      { await: ["nope"] },
      result(),
    ],
  },
  {
    name: "timers_and_monitors",
    steps: [
      ...begin("Watch it"),
      ...inBackground("t1", "toolu_1", "sleep 90; date"),
      ...inBackground("t2", "toolu_2", "sleep 5 && npm run dev"),
      uses("msg_3", "toolu_3", "Monitor", { command: "tail -f log", description: "log lines" }),
      shellStarted("m1", "toolu_3", { description: "log lines" }),
      roster(shell("t1"), shell("t2"), shell("m1", "log lines")),
      toolResult("toolu_3", "Monitor started (task m1)"),
      result(),
      wait(100),
      init(),
      { wake: true },
      says("msg_4", "A line came."),
      result(origin()),
      init(),
      says("msg_5", "Another line."),
      result(origin()),
      ended("m1", { status: "stopped", summary: "Monitor ended" }),
      init(),
      says("msg_6", "It stopped."),
      result(origin()),
      { wake: true },
      { wake: true },
    ],
  },
  {
    name: "subagents_that_go_on",
    steps: [
      ...begin("Delegate"),
      ...agentInBackground("a1", "toolu_a"),
      result(),
      ended("a1", { tool_use_id: "toolu_a", summary: "One file." }),
      init(),
      says("msg_3", "One file."),
      result(origin()),
      { wake: true },
      wait(10),
      agentStarted("a1", "toolu_a", { run_id: "r2", prompt: undefined }),
      says("msg_s1", "Again.", { parent_tool_use_id: "toolu_a" }),
      { wake: true },
      ended("a1", { tool_use_id: "toolu_a", summary: "Two files.", run_id: "r2" }),
      init(),
      says("msg_4", "Two files."),
      result(origin()),
    ],
  },
  {
    name: "a_wake_with_subagents",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1"),
      result(),
      ended("b1"),
      init(),
      uses("msg_a", "toolu_a", "Agent", { description: "Look around", prompt: "Look at the files", subagent_type: "Explore" }),
      agentStarted("a1", "toolu_a", { is_backgrounded: undefined }),
      says("msg_s1", "One file.", { parent_tool_use_id: "toolu_a" }),
      agentStarted("n1", "toolu_n", { spawn_depth: 2 }),
      ended("n1", { tool_use_id: "toolu_n", summary: "Nested." }),
      ended("a1", { tool_use_id: "toolu_a", summary: "One file." }),
      toolResult("toolu_a", [{ type: "text", text: "One file." }]),
      says("msg_3", "It is built, with one file."),
      result(origin()),
      { wake: true },
    ],
  },
  {
    name: "several_tasks_end",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1", "make a"),
      ...inBackground("b2", "toolu_2", "make b", { description: "x".repeat(90) }),
      shellStarted("b3", "toolu_9", { description: undefined }),
      ...agentInBackground("a1", "toolu_a"),
      result(),
      ended("b1"),
      ended("b2", { status: "failed", summary: undefined }),
      init(),
      { wake: true },
      result(origin()),
      ended("b3", { status: "stopped" }),
      ended("a1", { tool_use_id: "toolu_a", summary: "One file." }),
      init(),
      result(origin()),
      { wake: true },
    ],
  },
  {
    name: "a_long_command_ends",
    steps: [
      ...begin("Build it"),
      ...inBackground("b2", "toolu_2", "make b", { description: `make ${"x".repeat(90)}` }),
      result(),
      frame({ type: "rate_limit_event", rate_limit_info: { status: "allowed", rateLimitType: "five_hour" } }),
      roster(shell("b2", `make ${"x".repeat(90)}`)),
      ended("b2"),
      init(),
      { wake: true },
      result(origin()),
    ],
  },
  {
    name: "stopped_with_work",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1"),
      { interrupt: true },
      ...begin("Go on", 1),
      uses("msg_3", "toolu_3", "Bash", { command: "make" }),
      shellStarted("b2", "toolu_3", { is_backgrounded: false }),
      wait(3000),
      roster(shell("b2")),
      result(),
    ],
  },
  {
    name: "failed_with_work",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1"),
      result({ subtype: "error_during_execution", errors: ["Broken."], result: undefined, terminal_reason: undefined }),
      ended("b1"),
      init(),
      says("msg_4", "It is built."),
      result(origin()),
      { wake: true },
    ],
  },
  {
    name: "workflow",
    steps: [
      ...begin("Review it"),
      ...workflowStarted("w1", "toolu_w"),
      roster({ task_id: "w1", task_type: "local_workflow", description: "Review the files" }),
      snapshot("w1", "toolu_w", [member(0, "start"), member(1, "queued")]),
      wait(10),
      says("msg_2", "It reviews.", { user_message_uuids: ["$prompt:0"] }),
      result(),
      wait(100),
      snapshot("w1", "toolu_w", [member(0, "start", running), member(1, "start", { ...running, agentId: "agent-two" })]),
      wait(100),
      // Progress without a snapshot says nothing of a workflow.
      system("task_progress", { task_id: "w1", tool_use_id: "toolu_w", description: "still reading" }),
      snapshot("w1", "toolu_w", [member(0, "done", { ...running, lastProgressAt: 1_700_000_005_000, resultPreview: "a.ts is fine", tokens: 90, toolCalls: 2, durationMs: 4000 }), member(1, "error", { ...running, agentId: "agent-two", lastProgressAt: 1_700_000_006_000 })]),
      wait(100),
      // A second attempt, and a report that is older than what is known.
      snapshot("w1", "toolu_w", [member(0, "start", running), member(1, "start", { ...running, agentId: "agent-two", attempt: 2 })]),
      wait(100),
      system("task_notification", { task_id: "w1", tool_use_id: "toolu_w", status: "completed", output_file: "", summary: "Both read.", usage: { total_tokens: 900, tool_uses: 3, duration_ms: 40 } }),
      { wake: true },
      init(),
      says("msg_3", "The review is done."),
      result(origin()),
    ],
  },
  {
    name: "workflow_stopped",
    steps: [
      ...begin("Review it"),
      ...workflowStarted("w1", "toolu_w"),
      // No agent id, so that upstream looks for no transcript, which would take
      // it past this step.
      snapshot("w1", "toolu_w", [member(0, "start", { ...running, agentId: undefined }), member(1, "queued")]),
      wait(10),
      { interrupt: true },
      wait(10),
    ],
  },
  {
    // What the CLI says when a workflow is stopped between turns.
    name: "workflow_stop_reported",
    steps: [
      ...begin("Review it"),
      ...workflowStarted("w1", "toolu_w"),
      snapshot("w1", "toolu_w", [member(0, "start", { ...running, agentId: undefined }), member(1, "queued")]),
      says("msg_2", "It reviews.", { user_message_uuids: ["$prompt:0"] }),
      result(),
      wait(100),
      snapshot("w1", "toolu_w", [member(0, "error", { endedWithRun: "stopped", lastProgressAt: 1_700_000_005_000 }), member(1, "error", { endedWithRun: "stopped" })]),
      roster(),
      system("task_notification", { task_id: "w1", tool_use_id: "toolu_w", status: "stopped", output_file: "", summary: "Review the files" }),
      { wake: true },
      says("msg_3", "The review was stopped."),
      result(origin()),
    ],
  },
  {
    name: "wakeup_scheduled",
    steps: [
      ...begin("Look again later"),
      ...wakeup("toolu_s", 600),
      says("msg_2", "I will look again."),
      result(),
      wait(600_000),
      init(),
      { wake: true },
      says("msg_3", "Looking now."),
      result(),
    ],
  },
  {
    name: "wakeup_taken_back",
    steps: [
      ...begin("Look again later"),
      ...wakeup("toolu_s", 600),
      result(),
      ...begin("Do not", 1),
      ...wakeup("toolu_t", 0, { stop: true }),
      result(),
      ...begin("After all", 2),
      ...wakeup("toolu_u", 900),
      result({ subtype: "error_during_execution", is_error: true, errors: ["It broke."] }),
      ...begin("Once more", 3),
      wait(100),
      { interrupt: true },
      wait(10),
    ],
  },
  {
    // A turn that starts near the wakeup's time is the wakeup's, not a
    // Monitor's line.
    name: "wakeup_beside_a_monitor",
    steps: [
      ...begin("Watch and look again"),
      uses("msg_m", "toolu_m", "Monitor", { command: "tail -f log", description: "log lines" }),
      shellStarted("m1", "toolu_m", { description: "log lines" }),
      roster(shell("m1", "log lines")),
      toolResult("toolu_m", "Monitor started (task m1)"),
      ...wakeup("toolu_s", 600),
      result(),
      wait(500_000),
      init(),
      { wake: true },
      says("msg_2", "Looking."),
      result(),
    ],
  },
  {
    name: "scheduled_jobs",
    steps: [
      ...begin("Check every five minutes"),
      uses("msg_c", "toolu_c", "CronCreate", { cron: "*/5 * * * *", prompt: "Check the build" }),
      toolResult("toolu_c", "Scheduled recurring job c1."),
      says("msg_2", "It is scheduled."),
      { stop: [job("c1", "*/5 * * * *")] },
      result(),
      wait(300_000),
      init(),
      { wake: true },
      says("msg_3", "The build passes."),
      { stop: [job("c1", "*/5 * * * *")] },
      result(),
      ...begin("Stop checking", 1),
      { stop: [] },
      result(),
    ],
  },
  // Last, so that the lines of the others keep their ids.
  {
    name: "workflow_transcripts",
    files: true,
    steps: (() => {
      const agents = (first: string, second: string, third: string, more: Record<string, unknown> = done) =>
        snapshot("w1", "toolu_w", [
          member(0, first, first === "done" ? more : { ...running, agentId: "a1" }),
          member(1, second, { ...(second === "done" ? done : running), agentId: "a2", cached: true }),
          member(2, third, { ...running, agentId: "a3" }),
        ]);
      const meta = [{ id: "toolu_m", display_name: "Find tickets", server_display_name: "Tracker" }];
      const half = replies("a1-3", "m2", [said("Now the tickets.")], null, { effort: "high" });
      return [
        ...begin("Review it"),
        ...workflowStarted("w1", "toolu_w", `<config>/${RUN}`),
        agents("start", "start", "start"),
        says("msg_2", "It reviews.", { user_message_uuids: ["$prompt:0"] }),
        result(),
        transcript(
          "a1",
          writes("a1-1", "user", { content: "Read a.ts" }),
          replies("a1-2", "m1", [{ type: "thinking", thinking: "Let me look." }], null, { effort: "low" }),
          replies("a1-4", "m1", [call("toolu_r", "Read", { file_path: "/workspace/a.ts" })], "tool_use", { effort: "low" }),
          half.slice(0, 40),
        ),
        transcript(
          "a2",
          replies("a2-1", "m1", [said("An earlier answer,")]),
          replies("a2-2", "m1", [said("in two blocks.")], "end_turn"),
        ),
        wait(1000),
        transcript(
          "a1",
          half.slice(40),
          gets("a1-5", "toolu_r", "export const a = 1;"),
          writes("a1-6", "user", { content: "Caveat" }, { isMeta: true }),
          `not a line\n${JSON.stringify({ type: "attachment", uuid: "a1-7" })}\n`,
          writes("a1-8", "assistant", { id: "m3", content: [call("toolu_m", "mcp__claude_ai_tracker__find_tickets", { q: "a.ts" })], stop_reason: "tool_use", usage: { speed: "fast" } }, { tool_use_meta: meta, effort: "medium" }),
          replies("a1-9", "m4", [call("toolu_b", "Bash", { command: "false" })], "tool_use"),
          gets("a1-10", "toolu_b", "Exit code 1", { is_error: true }),
          // A result whose call was not read.
          gets("a1-11", "toolu_lost", "late"),
        ),
        wait(1000),
        agents("done", "done", "start"),
        wait(1000),
        transcript("a1", replies("a1-12", "m5", [said("a.ts is fine, and there are no tickets.")], "end_turn")),
        system("task_notification", { task_id: "w1", tool_use_id: "toolu_w", status: "completed", output_file: "", summary: "Read." }),
        { wake: true },
        init(),
        says("msg_3", "The review is done."),
        result(origin()),
      ];
    })(),
  },
  {
    name: "workflow_transcript_replaced",
    files: true,
    steps: [
      ...begin("Review it"),
      ...workflowStarted("w1", "toolu_w", `<config>/${RUN}`),
      snapshot("w1", "toolu_w", [member(0, "start", running)]),
      says("msg_2", "It reviews.", { user_message_uuids: ["$prompt:0"] }),
      result(),
      transcript("agent-one", replies("b-1", "m1", [said("Looking.")]), replies("b-2", "m1", [call("toolu_r", "Read", { file_path: "/workspace/a.ts" })], "tool_use")),
      wait(1000),
      { ...transcript("agent-one", replies("b-3", "m2", [said("Again.")])), replace: true },
      wait(1000),
      // Another attempt ends the calls of the one before.
      snapshot("w1", "toolu_w", [member(0, "start", { ...running, attempt: 2 })]),
      transcript("agent-one", replies("b-4", "m3", [call("toolu_s", "Grep", { pattern: "a" })], "tool_use")),
      wait(1000),
      snapshot("w1", "toolu_w", [member(0, "error", { ...running, attempt: 2, lastProgressAt: 1_700_000_005_000 })]),
      system("task_notification", { task_id: "w1", tool_use_id: "toolu_w", status: "failed", output_file: "", summary: "It failed." }),
    ],
  },
  {
    name: "subagent_effort",
    files: true,
    steps: [
      ...begin("Delegate"),
      ...agentInBackground("a1", "toolu_a"),
      ...agentInBackground("a2", "toolu_b"),
      wait(10),
      // Claude writes its first reply some time after the start.
      own("a1", replies("e-1", "m1", [said("Looking.")], null, { effort: "medium" })),
      // To the second after the start, when upstream looks.
      wait(990),
      // This one ends before anything was read.
      own("a2", replies("e-2", "m1", [said("Done.")], "end_turn", { effort: "low" })),
      ended("a2"),
      wait(1000),
      ended("a1"),
      says("msg_2", "Both looked."),
      result(),
    ],
  },
  {
    name: "forked_skill",
    files: true,
    steps: [
      ...begin("/review"),
      system("task_started", { task_id: "f1", description: "/review", task_type: "local_agent", prompt: "Review it" }),
      wait(10),
      own("f1",
        writes("f-1", "user", { content: "Review it" }),
        replies("f0000000-fork-2", "m1", [call("toolu_f", "Read", { file_path: "/workspace/a.ts" })], "tool_use"),
      ),
      wait(1000),
      // Shown from the file already.
      uses("m1", "toolu_f", "Read", { file_path: "/workspace/a.ts" }, { parent_tool_use_id: "forked-command-review", uuid: "f0000000-fork-2" }),
      toolResult("toolu_f", "1\ta", { parent_tool_use_id: "forked-command-review" }),
      own("f1",
        gets("f-3", "toolu_f", "1\ta"),
        replies("f-4", "m2", [said("The report:")]),
        replies("f-5", "m2", [said("a.ts is fine.")], "end_turn"),
      ),
      ended("f1", { summary: "/review" }),
      says("msg_2", "It is fine."),
      result(),
    ],
  },
  // A SendMessage to a subagent of an earlier session: only the files Claude
  // keeps say which call started it, and which model answered.
  {
    name: "resumed_subagent",
    files: true,
    steps: [
      ...begin("Carry on"),
      { file: `projects/-workspace/${SESSION}.jsonl`, text: writes("s-1", "user", { content: "Carry on" }) },
      launched("a1", "toolu_launch"),
      own("a1", writes("r-1", "user", { content: "Look at the files" }), answered("r-2", "r-1", "claude-haiku-4-5")),
      uses("msg_1", "toolu_send", "SendMessage", { to: "a1", message: "And the tests" }),
      agentStarted("a1", "toolu_send", { prompt: "And the tests" }),
      toolResult("toolu_send", [{ type: "text", text: "Sent." }]),
      // Without files it is taken for a new one.
      uses("msg_2", "toolu_other", "SendMessage", { to: "a2", message: "Hello" }),
      agentStarted("a2", "toolu_other", { prompt: "Hello" }),
      toolResult("toolu_other", [{ type: "text", text: "Sent." }]),
      // No line of this one names a model: its transcript does.
      uses("msg_3", "toolu_c", "Agent", { description: "Look around", prompt: "Look at the files", subagent_type: "Explore" }),
      agentStarted("a3", "toolu_c", { is_backgrounded: false }),
      launched("a3", "toolu_c"),
      own("a3", writes("t-1", "user", { content: "Look at the files" }), answered("t-2", "t-1", "claude-opus-4-6")),
      ended("a3"),
      toolResult("toolu_c", [{ type: "text", text: "Seen." }]),
      ended("a1"),
      ended("a2"),
      says("msg_4", "All answered."),
      result(),
    ],
  },
  // ---- Cases of upstream's own tests that no recording showed ----
  {
    name: "retries_outlast_the_budget",
    steps: [
      ...begin("Summarize"),
      retry(1, { error_status: 503, error: "server_error" }),
      wait(9 * 60_000),
      wait(60_000),
      wait(20_000),
    ],
  },
  {
    name: "retries_go_silent",
    steps: [
      ...begin("Summarize"),
      ...Array.from({ length: 12 }, (_, at) => [
        retry(at + 1, { max_retries: 400, retry_delay_ms: 60_000, error_status: null, error: "unknown" }),
        wait(60_000),
      ]).flat(),
      wait(9 * 60_000),
      wait(60_000),
      wait(20_000),
    ],
  },
  ...(["allowed", "rejected"] as const).map((status) => ({
    name: `blocking_limit_${status}`,
    steps: [
      ...begin("Continue"),
      limit({ status, rateLimitType: "five_hour", resetsAt: 1767330000 }),
      says("msg_1", "Prompt is too long", { error: "invalid_request" }),
      result({ is_error: true, result: "Prompt is too long", terminal_reason: "blocking_limit" }),
    ],
  })),
  ...([false, true] as const).map((answeredAfter) => ({
    name: answeredAfter ? "limit_then_answer_then_api_error" : "limit_then_api_error",
    steps: [
      ...begin("Continue"),
      limit({ status: "rejected", rateLimitType: "five_hour", resetsAt: 1767330000 }),
      says("msg_1", "You've hit your limit", { error: "rate_limit" }),
      ...(answeredAfter ? [says("msg_2", "Going on after all.")] : []),
      result({ is_error: true, result: "API Error", terminal_reason: "api_error" }),
    ],
  })),
  {
    name: "completed_without_starting",
    steps: [{ turn: "Bump this PR" }, wait(5), lifecycle("completed"), wait(1000)],
  },
  {
    name: "rejected_wake_limit",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1"),
      result(),
      roster(),
      ended("b1"),
      limit({ status: "rejected", rateLimitType: "five_hour", resetsAt: 1767330000, overageStatus: "rejected" }),
      says("msg_2", "You've hit your session limit", { error: "rate_limit" }),
      result({ is_error: true, result: "You've hit your session limit", api_error_status: 429, terminal_reason: "api_error", ...origin() }),
      init(),
      nothing(),
      { wake: true },
      wait(1000),
    ],
  },
  ...([false, true] as const).map((later) => ({
    name: later ? "two_notices_the_second_later" : "two_notices_together",
    steps: [
      ...begin("Watch, run and reply"),
      ...inBackground("m1", "toolu_m"),
      ...inBackground("b1", "toolu_1", "echo token"),
      ended("m1", { run_id: "run-monitor" }),
      ...(later ? [] : [ended("b1", { run_id: "run-command" })]),
      says("msg_2", "Three lines."),
      result(),
      init(),
      says("msg_3", "event"),
      { wake: true },
      ...(later ? [ended("b1", { run_id: "run-command" })] : []),
      result({ result: "event", ...origin() }),
      result({ num_turns: 0, result: "", ...origin({ runId: "run-monitor" }) }),
      init(),
      says("msg_4", "The token."),
      { wake: true },
      result({ result: "The token.", ...origin() }),
      wait(1000),
    ],
  })),
  {
    name: "wakeup_that_came_early",
    steps: [
      ...begin("Build and check in two minutes"),
      ...inBackground("b1", "toolu_1"),
      ...wakeup("toolu_s", 120),
      result(),
      wait(10_000),
      roster(),
      ended("b1"),
      nothing(),
      wait(80_000),
      init(),
      { wake: true },
      says("msg_2", "Built."),
      result({ result: "Built." }),
      wait(1000),
    ],
  },
  {
    name: "empty_wake_result_then_the_wake",
    steps: [
      ...begin("Audit both in the background"),
      ...agentInBackground("a1", "toolu_a"),
      ...agentInBackground("a2", "toolu_b"),
      result({ result: "Started." }),
      ended("a1", { tool_use_id: "toolu_a" }),
      ended("a2", { tool_use_id: "toolu_b" }),
      init(),
      nothing(),
      init(),
      { wake: true },
      says("msg_3", "Both audited."),
      result({ result: "Both audited.", ...origin() }),
      wait(1000),
    ],
  },
  ...([true, false] as const).map((focused) => ({
    name: focused ? "mod_pane_that_wants_focus" : "mod_pane_beside",
    steps: [
      ...begin("Run rm -r build"),
      system("ui_panes", {
        panes: [{ id: "blast-radius", title: "Blast Radius", plugin: "blast-radius", rows: 10 }],
        shown_id: "blast-radius",
        focused_id: null,
        focus_requested_id: focused ? "blast-radius" : null,
      }),
      system("ui_invalidate", { event: "ui.render" }),
      wait(1000),
    ],
  })),
  ...(["before", "between"] as const).map((other) => {
    const inside = { parent_tool_use_id: "toolu_a", subagent_type: "Explore" };
    const another = () => agentStarted("a2", "toolu_b", { description: "Check the changelog" });
    const reported = () =>
      system("task_progress", { task_id: "a1", tool_use_id: "toolu_a", description: "Reading", usage: { total_tokens: 1, tool_uses: 1, duration_ms: 1 } });
    const bashDone = () => toolResult("toolu_bash", "a", inside);
    return {
      name: `late_progress_names_the_call_${other}`,
      steps: [
        ...begin("Audit in the background"),
        // No call is named until the progress.
        agentStarted("a1", "toolu_a", { tool_use_id: undefined }),
        result({ result: "Auditing." }),
        ...(other === "before" ? [another()] : []),
        says("msg_s1", "First.", inside),
        uses("msg_s1", "toolu_bash", "Bash", { command: "ls" }, inside),
        ...(other === "between" ? [another(), bashDone(), reported()] : [reported(), bashDone()]),
        says("msg_s2", "Second.", inside),
        ended("a1", { tool_use_id: "toolu_a", summary: "Second." }),
        { wake: true },
        result({ result: "The auditor finished.", ...origin() }),
        wait(1000),
      ],
    };
  }),
  {
    name: "frames_before_the_subagent_starts",
    steps: [
      ...begin("Run an auditor"),
      says("msg_s1", "Starting early.", { parent_tool_use_id: "toolu_a" }),
      uses("msg_s1", "toolu_bash", "Bash", { command: "ls" }, { parent_tool_use_id: "toolu_a" }),
      toolResult("toolu_bash", "a", { parent_tool_use_id: "toolu_a" }),
      agentStarted("a1", "toolu_a"),
      says("msg_s2", "Still working.", { parent_tool_use_id: "toolu_a" }),
      system("task_progress", { task_id: "a1", description: "Checking the diffs", usage: { total_tokens: 1, tool_uses: 1, duration_ms: 1 } }),
      says("msg_s3", "Early auditor done.", { parent_tool_use_id: "toolu_a" }),
      ended("a1", { tool_use_id: "toolu_a", summary: "Early auditor done." }),
      result({ result: "The auditor finished." }),
      wait(1000),
    ],
  },
  ...(["api_error", "aborted_streaming"] as const).map((reason) => ({
    name: `workflow_after_root_${reason}`,
    steps: [
      ...begin("Run the workflow"),
      ...workflowStarted("w1", "toolu_w"),
      snapshot("w1", "toolu_w", [member(0, "start", { ...running, agentId: undefined }), member(1, "queued")]),
      wait(10),
      result({ result: "Root turn ended.", terminal_reason: reason, is_error: reason === "api_error" }),
      wait(1000),
    ],
  })),
  {
    name: "goal_at_the_stop_hook_block_cap",
    steps: [
      ...begin("/goal never.txt exists"),
      synthetic("Goal set: never.txt exists"),
      says("msg_1", "The file does not exist."),
      ...["goal-check-1", "goal-check-2"].map((id) =>
        frame({
          type: "user",
          message: { role: "user", content: "Stop hook feedback:\n[never.txt exists]: missing" },
          parent_tool_use_id: null,
          isSynthetic: true,
        }),
      ),
      system("notification", {
        key: "stop-hook-block-cap",
        text: "A hook blocked the turn from ending 2 consecutive times — overriding and ending turn.",
        priority: "high",
        color: "warning",
      }),
      result({ result: "The file is still missing." }),
      wait(1000),
    ],
  },
  ...(
    [
      ["503_cooldown", 503, `API Error: 503 [claude/claude-opus-5-5] [429]: {"type":"error","error":{"type":"rate_limit_error","message":"Please try again later."}} (reset after 4m 6s).`, undefined],
      ["503_overloaded", 503, `API Error: 503 [claude/claude-opus-5-5] [429]: {"type":"error","error":{"type":"overloaded_error","message":"Please try again later."}} (reset after 4m 6s).`, undefined],
      ["429_beside_an_earlier_reset", 429, "API Error: Request rejected (429) · All credentials for model claude-opus-5-5 are cooling down (reset after 1h2m3s) (last error: rate_limit_error: Please try again later.)", 60],
      ["429_short_retry_after", 429, "API Error: Request rejected (429) · This request would exceed your account's rate limit. Please try again later. (retry after 4m16s)", undefined],
      ["429_retry_before_last_error", 429, "API Error: Request rejected (429) · All credentials for model claude-opus-5-5 are cooling down via provider anthropic (retry after 1m) (last error: rate_limit_error (retry after 1h))", undefined],
      ["429_nested_retry", 429, "API Error: Request rejected (429) · All credentials for model claude-opus-5-5 are cooling down (last error: rate_limit_error (retry after 1h))", undefined],
      ["429_without_cooldown", 429, "API Error: Request rejected (429) · All credentials for model claude-opus-5-5 are cooling down", undefined],
    ] as const
  ).map(([name, status, value, reset]) => ({
    name: `gateway_${name}`,
    steps: [
      ...begin("Continue"),
      ...(reset === undefined
        ? []
        : [limit({ status: "rejected", rateLimitType: "five_hour", resetsAt: START / 1000 + reset })]),
      says("msg_1", value, { error: status === 503 ? "server_error" : "rate_limit" }),
      result({ is_error: true, result: value, terminal_reason: "api_error", api_error_status: status }),
    ],
  })),
  {
    name: "organization_restricts_the_model",
    steps: [
      ...begin("Hello"),
      system("informational", { level: "warning", content: "A warning that names no model." }),
      ...[["claude-fable-5-2", "claude-opus-4-8"], [MODEL, "claude-opus-4-6"]].map(([requested, effective]) =>
        system("informational", {
          level: "warning",
          content: `Model "${requested}" is restricted by your organization's settings. Using ${effective} instead.`,
          model_restriction: { requested_model: requested, effective_model: effective, at: "start" },
        }),
      ),
      says("msg_1", "Hello."),
      result(),
    ],
  },
  {
    // Seen of the real CLI 2.1.353: the process was killed between two turns, and the one that
    // resumes the session closes the lost command with a turn of its own that asks the model
    // nothing. Whether it is done with that before the next prompt is chance.
    name: "lost_command_closed_behind_the_prompt",
    steps: [
      ...begin("Build it"),
      ...inBackground("b1", "toolu_1"),
      result(),
      { exit: "broken" },
      { turn: "Go on" },
      ended("b1", { status: "stopped", summary: "Background shell command didn't finish before the previous session ended" }),
      init(),
      nothing(),
      ...started(1),
      init(),
      says("msg_3", "Yes.", { user_message_uuid: "$prompt:1" }),
      result({ user_message_uuid: "$prompt:1" }),
      wait(1000),
    ],
  },
  // The same three lines read before the prompt is sent, and with the prompt between them.
  ...[2, 3].map((before) => {
    const lines = [
      ended("b1", { status: "stopped", summary: "Background shell command didn't finish before the previous session ended" }),
      init(),
      nothing(),
    ];
    return {
      name: before === 3 ? "empty_wake_before_the_prompt" : "empty_wake_around_the_prompt",
      steps: [
        ...begin("Build it"),
        ...inBackground("b1", "toolu_1"),
        result(),
        ...lines.slice(0, before),
        { turn: "Go on" },
        ...lines.slice(before),
        ...started(1),
        init(),
        says("msg_3", "Yes.", { user_message_uuid: "$prompt:1" }),
        result({ user_message_uuid: "$prompt:1" }),
        { wake: true },
        wait(1000),
      ],
    };
  }),
];
