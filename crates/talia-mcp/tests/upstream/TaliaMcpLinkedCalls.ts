// talia: every tool, called by linked environments of each access level on three threads:
// one their own link started, and two of the user's (one in the narrowest mode, so that only
// the fence can refuse it, and one in the broadest). Then the same from clients that signed in
// themselves and are no link, at three levels. Not upstream code. See record.sh.
import type * as McpInvocationContext from "./McpInvocationContext.ts";

export const levels = [
  "read-only",
  "approval-required",
  "auto-accept-edits",
  "auto",
  "full-access",
] as const;
export type Level = (typeof levels)[number];
export const labelOf = (level: Level) => `T3 Code · ${level}`;
export const tokenOf = (level: Level) => `link${level.replace(/-/g, "")}.signature`;
export const outsideTokenOf = (level: Level) => `outside${level.replace(/-/g, "")}.signature`;

export const clientScope = (
  environmentId: McpInvocationContext.McpInvocationScope["environmentId"],
  level: Level,
  linked = true,
): McpInvocationContext.McpInvocationScope => ({
  environmentId,
  requestNamespace: `client:session-${level}`,
  thread: undefined,
  client: { sessionId: `session-${level}`, label: labelOf(level), access: level, linked },
  capabilities: new Set(["orchestration", "worktree", "pull-requests"]),
  threadGroups: true,
  agentFeedback: "auto",
  issuedAt: 1,
});

const pullRequest = "https://github.com/example/example/pull/1";
const issue = { url: "https://github.com/example/example/issues/1" };

/** Arguments that fit each tool's schema. Those of a tool without a thread are given once. */
const tools: Record<string, (threadId: string) => Record<string, unknown>> = {
  preview_dialog: () => ({ accept: true }),
  preview_status: () => ({}),
  preview_open: () => ({}),
  preview_navigate: () => ({}),
  preview_resize: () => ({ mode: "fill" }),
  preview_set_appearance: () => ({ colorScheme: "dark" }),
  preview_act: () => ({ action: "press", key: "a" }),
  preview_evaluate: () => ({ expression: "1" }),
  preview_wait_for: () => ({}),
  preview_recording_start: () => ({}),
  preview_recording_stop: () => ({}),
  preview_snapshot: () => ({}),
  orchestrator_capabilities: () => ({}),
  delegate_task: () => ({ task: "Look." }),
  task_status: () => ({ taskId: "node:none" }),
  task_cancel: () => ({ taskId: "node:none" }),
  t3_workflow_stop: (threadId) => ({ threadId, subagentId: "node:none" }),
  t3_background_wait: () => ({ taskIds: ["one"] }),
  schedule_task: () => ({
    title: "n",
    prompt: "p",
    projectId: "project:one",
    schedule: { type: "interval", everyMs: 3_600_000 },
  }),
  list_scheduled_tasks: () => ({}),
  delete_scheduled_task: () => ({ scheduledTaskId: "none" }),
  run_scheduled_task_now: () => ({ taskId: "none" }),
  request_secret: () => ({ label: "l", reason: "r" }),
  create_threads: () => ({ threads: [{ title: "t", message: "m" }] }),
  t3_thread_list: () => ({}),
  t3_thread_read: (threadId) => ({ threadId }),
  t3_thread_update: (threadId) => ({ threadId, action: "rename", title: "Renamed" }),
  t3_thread_send: (threadId) => ({ threadId, message: "Go on." }),
  t3_thread_wait: (threadId) => ({ threadId, timeoutMs: 1 }),
  t3_thread_interrupt: (threadId) => ({ threadId }),
  t3_thread_force_stop: (threadId) => ({ threadId, runId: "run:none" }),
  t3_environment_links: () => ({}),
  t3_environment_link: () => ({}),
  t3_environment_unlink: () => ({ environmentId: "none" }),
  t3_thread_handoff: () => ({ environmentId: "none" }),
  t3_thread_search: () => ({ query: "thread" }),
  t3_thread_configure: (threadId) => ({
    threadId,
    modelSelection: { instanceId: "codex", model: "gpt-5.4" },
  }),
  t3_thread_transfer: (threadId) => ({ threadId, action: "fork" }),
  t3_thread_organize: (threadId) => ({ threadId, action: "unpin" }),
  t3_thread_group: (threadId) => ({ threadId, action: "ungroup" }),
  t3_pending_request: (threadId) => ({
    threadId,
    action: "respond",
    requestId: "request:none",
    answers: { one: "yes" },
  }),
  t3_queue: (threadId) => ({ threadId, action: "cancel", queuedRunId: "run:none" }),
  t3_submit_output: () => ({ json: "1" }),
  t3_workflow: () => ({ action: "list" }),
  t3_attachment_prepare_upload: () => ({
    upload: { name: "a.png", mimeType: "image/png", sizeBytes: 4 },
  }),
  t3_attachment_discard: () => ({ attachmentId: "none" }),
  t3_thread_send_attachments: (threadId) => ({
    threadId,
    attachments: [
      { type: "image", id: "none", name: "a.png", mimeType: "image/png", sizeBytes: 4 },
    ],
  }),
  t3_thread_launch: () => ({ title: "New", projectId: "project:one" }),
  t3_thread_import: () => ({
    source: { environmentId: "e", threadId: "t", handoffId: "h" },
    title: "t",
    modelSelection: { instanceId: "codex", model: "gpt-5.4" },
    messages: [],
  }),
  t3_project_list: () => ({}),
  t3_project_read: () => ({ projectId: "project:one" }),
  t3_project_create: () => ({ title: "New" }),
  t3_project_update: () => ({ projectId: "project:one", title: "Renamed" }),
  t3_project_delete: () => ({ projectId: "project:none" }),
  t3_project_clone: () => ({ destinationPath: "/work/clone", remoteUrl: "https://example.com/a.git" }),
  t3_feedback: () => ({ kind: "bug", subject: "s", expected: "e", actual: "a", workaround: "w" }),
  t3_environment_read: () => ({}),
  t3_environment_preferences_update: () => ({}),
  t3_mcp_servers_read: () => ({}),
  t3_mcp_server_update: () => ({ name: "one", server: null }),
  t3_theme_read: () => ({}),
  t3_theme_set: () => ({}),
  t3_preview_list: () => ({}),
  t3_preview_close: () => ({ tabId: "none" }),
  t3_worktree_handoff: () => ({ branch: "b" }),
  t3_worktree_status: () => ({}),
  t3_worktree_list: () => ({}),
  link_pull_request: (threadId) => ({ threadId, url: pullRequest }),
  link_pull_requests: (threadId) => ({ threadId, urls: [pullRequest] }),
  unlink_pull_request: (threadId) => ({ threadId, url: pullRequest }),
  unlink_pull_requests: (threadId) => ({ threadId, states: ["merged"] }),
  list_thread_pull_requests: (threadId) => ({ threadId }),
  watch_pull_request: (threadId) => ({ threadId, url: pullRequest }),
  unwatch_pull_request: (threadId) => ({ threadId, url: pullRequest }),
  write_pull_request_guides: () => ({ pullRequests: [{ url: pullRequest }] }),
  read_pull_request_guide: () => ({ url: pullRequest }),
  pull_request_read: () => ({ number: 1 }),
  pull_request_list: () => ({}),
  pull_request_create: () => ({ title: "t", body: "b" }),
  pull_request_update: () => ({ number: 1, title: "t" }),
  pull_request_respond: () => ({ number: 1, body: "b" }),
  pull_request_review: () => ({ number: 1, verdict: "comment", body: "b" }),
  pull_request_merge: () => ({ number: 1, expectedHeadSha: "a".repeat(40) }),
  ci_logs: () => ({ number: 1 }),
  ci_rerun: () => ({ number: 1 }),
  list_issues: () => ({}),
  read_issue: () => ({ ...issue }),
  create_issue: () => ({ title: "t" }),
  comment_on_issue: () => ({ ...issue, body: "b" }),
  set_issue_state: () => ({ ...issue, state: "closed" }),
  link_issue: (threadId) => ({ threadId }),
  unlink_issue: (threadId) => ({ threadId }),
  list_thread_issues: (threadId) => ({ threadId }),
  device_list: () => ({}),
  device_open: () => ({}),
  device_close: () => ({}),
  device_screenshot: () => ({}),
  send_to_user: () => ({ message: "m" }),
  html_render: () => ({ title: "t", height: 100, html: "<p>a</p>" }),
  html_preview: () => ({ html: "<p>a</p>" }),
  tool_search: () => ({ query: "thread" }),
  tool_call: () => ({ name: "t3_thread_list" }),
};

const targets = (level: Level) =>
  ({
    "its own": `t-of-${level}`,
    "the user's": "t-users-narrow",
    "the user's, full access": "t-users-broad",
  }) as const;

const callsOf = (level: Level) =>
  Object.entries(tools).flatMap(([tool, argumentsFor]) => {
    // Only a call that names a thread can be about somebody else's.
    const named = JSON.stringify(argumentsFor("?")).includes('"?"');
    return Object.entries(targets(level))
      .filter(([target]) => named || target === "its own")
      .map(([target, threadId]) => ({
        as: level,
        tool,
        label: `${level}: ${tool}${named ? ` on ${target}` : ""}`,
        arguments: argumentsFor(threadId),
      }));
  });

const outsideLevels = ["read-only", "approval-required", "full-access"] as const;

export const linkedCalls = [
  ...levels.flatMap(callsOf),
  ...outsideLevels.flatMap((level) =>
    callsOf(level).map((call) => ({ ...call, outside: true, label: `no link, ${call.label}` })),
  ),
];
