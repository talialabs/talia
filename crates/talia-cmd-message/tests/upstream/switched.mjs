// Messages that take a thread to another provider instance, and the first
// message of an imported thread.
import {
  agent, auto, codex, context, finished, image, message, other, restarts, run, running,
  sonnet, thread, threadId,
} from "./cases.mjs";

const home = { instanceId: "claude_home", model: "claude-opus-5-5" };
const work = { instanceId: "claudeAgent", model: "claude-opus-5-5" };
/** Two accounts of one agent, each with a home of its own. */
const accounts = (over = {}) => ({
  claudeAgent: { ...over },
  claude_home: { driver: "claudeAgent", ...over },
});
/** The same, but both read one home. */
const sharing = (over) => accounts({ continuationKey: "claude:home:/shared", ...over });
const onHome = { modelSelection: home };
const onWork = { modelSelection: work };

const item = (id, type, over) => ({ emit: ["turnItem", threadId, { id, type, status: "completed", ...over }] });
/** A turn with one of everything the next agent is told of, and more. */
const busyTurn = (n, over) => [
  ...running(n, { attachments: [image], context, ...over }),
  item("turn-item:read", "reasoning", { text: "Thinking about it.", streaming: false }),
  item("turn-item:test", "command_execution", { input: "cargo test", output: `${"x".repeat(3000)}\nok`, exitCode: 0 }),
  item("turn-item:change", "file_change", {
    fileName: "src/main.rs",
    changes: [{ path: "src/main.rs", operation: "update" }, { path: "src/lib.rs", operation: "add" }],
    diffStr: "@@ -1 +1 @@",
  }),
  item("turn-item:tool", "dynamic_tool", { toolName: "mcp__tracker__find", input: { id: 7 }, output: "secret" }),
  item("turn-item:search", "web_search", { patterns: ["rust async"], results: [{ url: "https://example.com/a", title: "A" }] }),
  item("turn-item:plan", "proposed_plan", { planId: "plan:1", markdown: "# Plan\n\n- One", streaming: false }),
  { emit: ["assistantMessage", threadId, `Done with ${n}`] },
  { emit: ["turnCompleted", threadId] },
  { work: true },
  { advance: 1000 },
];
const failed = (n, over) => [
  ...running(n, over),
  { emit: ["turnFailed", threadId, { message: "It broke", class: "unknown" }] },
  { work: true },
  { advance: 1000 },
];
const interrupted = (n, over) => [
  ...running(n, over),
  other("run.interrupt", { runId: run(n) }),
  { emit: ["turnInterrupted", threadId] },
  { work: true },
  { advance: 1000 },
];
const compacted = (n, over) => [
  ...running(n, over),
  item(`turn-item:compaction:${n}`, "compaction", { driver: "claudeAgent", summary: "Short." }),
  { emit: ["turnCompleted", threadId] },
  { work: true },
  { advance: 1000 },
];
/** What an import leaves in a thread. */
const imported = [
  {
    sql: "UPDATE orchestration_v2_projection_threads SET payload_json = json_set(payload_json, '$.historyOrigin', 'v1_import')",
  },
  {
    events: [
      ["user_message", 1, "Old question"],
      ["assistant_message", 2, "Old answer"],
      ["user_message", 3, "Old thanks"],
    ].map(([type, ordinal, text]) => ({
      type: "turn-item.updated",
      threadId,
      payload: {
        id: `turn-item:imported:${ordinal}`, threadId, runId: null, nodeId: null, providerThreadId: null,
        providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal, status: "completed",
        title: null, startedAt: null, completedAt: null, updatedAt: "1970-01-01T00:00:00.000Z", type, text,
        messageId: `message:imported:${ordinal}`,
        ...(type === "user_message"
          ? { createdBy: "user", creationSource: "web", inputIntent: "turn_start", attachments: [] }
          : { streaming: false }),
      },
    })),
  },
];

export { accounts, busyTurn, home, imported, sharing, work };
export default [
  {
    name: "switch-account",
    providers: accounts(),
    prepare: [...thread, ...busyTurn(1)],
    command: message(2, { ...auto, ...onHome }),
  },
  {
    // The first account saw its own turn, and is told only of the other's.
    name: "switch-account-back",
    providers: accounts(),
    prepare: [...thread, ...finished(1), ...busyTurn(2, onHome)],
    command: message(3, { ...auto, ...onWork }),
  },
  {
    name: "switch-account-back-later",
    providers: accounts(),
    prepare: [...thread, ...finished(1), ...finished(2, onHome), ...finished(3, onHome), ...finished(4, onWork)],
    command: message(5, { ...auto, ...onHome }),
  },
  {
    name: "switch-shared-home",
    providers: sharing(),
    prepare: [...thread, ...finished(1)],
    command: message(2, { ...auto, ...onHome }),
  },
  {
    name: "switch-shared-home-busy",
    providers: sharing({ backgroundWork: true }),
    prepare: [...thread, ...finished(1)],
    command: message(2, { ...auto, ...onHome }),
  },
  {
    name: "switch-account-busy",
    providers: accounts({ backgroundWork: true }),
    prepare: [...thread, ...finished(1)],
    command: message(2, { ...auto, ...onHome }),
  },
  {
    // The picker moved first; the message names no model.
    name: "switch-picked-before",
    providers: accounts(),
    prepare: [...thread, ...finished(1), other("thread.model-selection.set", { modelSelection: home })],
    command: message(2, auto),
  },
  {
    name: "switch-other-agent",
    providers: { claudeAgent: {}, codex: {} },
    prepare: [...thread, ...busyTurn(1)],
    command: message(2, { ...auto, ...agent, modelSelection: codex }),
  },
  {
    name: "switch-after-trouble",
    providers: accounts(),
    prepare: [...thread, ...finished(1), ...failed(2), ...interrupted(3, { modelSelection: sonnet })],
    command: message(4, { ...auto, ...onHome }),
  },
  {
    // The first account's conversation holds what the other one compacted away.
    name: "switch-after-compaction",
    providers: accounts(),
    prepare: [...thread, ...finished(1), ...finished(2, onHome), ...compacted(3, onHome)],
    command: message(4, { ...auto, ...onWork }),
  },
  {
    name: "switch-after-fresh",
    providers: accounts(),
    prepare: [...thread, ...finished(1), ...finished(2, { freshContext: true }), ...finished(3)],
    command: message(4, { ...auto, ...onHome }),
  },
  {
    name: "switch-fresh",
    providers: accounts(),
    prepare: [...thread, ...finished(1)],
    command: message(2, { ...onHome, freshContext: true }),
  },
  {
    name: "switch-long",
    providers: accounts(),
    prepare: [
      ...thread,
      ...finished(1, { text: `First ${"a".repeat(30_000)}` }),
      ...finished(2, { text: `Second ${"é".repeat(30_000)}` }),
      ...finished(3, { text: `Third ${"c".repeat(20_000)}` }),
    ],
    command: message(4, { ...auto, ...onHome }),
  },
  {
    name: "switch-not-told",
    providers: accounts({ capabilities: { context: { canConsumeHandoffSummaries: false } } }),
    prepare: [...thread, ...finished(1)],
    command: message(2, { ...auto, ...onHome }),
  },
  {
    name: "switch-unknown",
    prepare: [...thread, ...finished(1)],
    command: message(2, { ...auto, modelSelection: { instanceId: "gone", model: "x" } }),
  },
  {
    name: "switch-restart",
    providers: accounts({ capabilities: { turns: restarts } }),
    prepare: [...thread, ...finished(1), ...running(2)],
    command: message(3, { ...onHome, dispatchMode: { type: "restart_active", targetRunId: run(2) } }),
  },
  {
    name: "switch-restart-back",
    providers: accounts({ capabilities: { turns: restarts } }),
    prepare: [...thread, ...finished(1, { freshContext: true }), ...running(2, onHome)],
    command: message(3, { ...onWork, dispatchMode: { type: "restart_active", targetRunId: run(2) } }),
  },
  {
    name: "switch-restart-shared-home",
    providers: sharing({ capabilities: { turns: restarts } }),
    prepare: [...thread, ...running(1)],
    command: message(2, { ...onHome, dispatchMode: { type: "restart_active", targetRunId: run(1) } }),
  },
  { name: "imported", prepare: [...thread, ...imported], command: message(1, auto) },
  {
    name: "imported-second",
    prepare: [...thread, ...imported, ...finished(1)],
    command: message(2, auto),
  },
  {
    name: "imported-switch",
    providers: accounts(),
    prepare: [...thread, ...imported, ...finished(1)],
    command: message(2, { ...auto, ...onHome }),
  },
  {
    name: "imported-switch-after-failure",
    providers: accounts(),
    prepare: [...thread, ...imported, ...failed(1)],
    command: message(2, { ...auto, ...onHome }),
  },
];
