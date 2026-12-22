// Made-up rows for databases stopped before the migrations that change data.
import { upstreamModule } from "./lib.mjs";

const citations = await upstreamModule("node_modules/@t3tools/shared/src/assistantCitations.ts");

const literal = (value) => {
  if (value === null) return "NULL";
  if (typeof value === "number") return String(value);
  return `'${value.replaceAll("'", "''")}'`;
};
const insert = (table, given) => {
  const row = Object.fromEntries(Object.entries(given).filter(([, value]) => value !== undefined));
  return `INSERT INTO ${table} (${Object.keys(row).join(", ")}) VALUES (${Object.values(row).map(literal).join(", ")});`;
};

const at = (day) => `2026-10-${String(day).padStart(2, "0")}T12:00:00.000Z`;
const json = JSON.stringify;

export const quote = citations.serializeAssistantCitation({
  version: 1,
  environmentId: "environment:local",
  threadId: "thread:quoted",
  messageId: "quoted-answer",
  text: "The lighthouse's résumé, 東京の灯台.",
  comment: "why [this](one)?",
  start: 0,
  end: 33,
  prefix: "before it ",
  suffix: " and after",
});

export const png = Buffer.alloc(96, 7).toString("base64");

// Migration 16 turns model names into model selections.
const beforeModelSelections = () => {
  const event = (sequence, kind, stream, version, type, payload) =>
    insert("orchestration_events", {
      event_id: `event-${sequence}`,
      aggregate_kind: kind,
      stream_id: stream,
      stream_version: version,
      event_type: type,
      occurred_at: at(1),
      command_id: `command-${sequence}`,
      actor_kind: "client",
      payload_json: json(payload),
      metadata_json: "{}",
    });
  return [
    ...["claude-sonnet", "gpt-5", null].map((model, index) =>
      insert("projection_projects", {
        project_id: `project-${index}`,
        title: `Project ${index}`,
        workspace_root: `/work/${index}`,
        default_model: model,
        scripts_json: "[]",
        created_at: at(index + 1),
        updated_at: at(index + 1),
        deleted_at: index === 2 ? at(4) : null,
      }),
    ),
    ...["claude-opus", "gpt-5"].map((model, index) =>
      insert("projection_threads", {
        thread_id: `thread-${index}`,
        project_id: "project-0",
        title: `Thread ${index}`,
        model,
        branch: null,
        worktree_path: null,
        latest_turn_id: null,
        created_at: at(2),
        updated_at: at(2),
      }),
    ),
    event(1, "project", "project-0", 0, "project.created", {
      projectId: "project-0",
      defaultModel: "claude-sonnet",
    }),
    event(2, "project", "project-1", 0, "project.created", {
      projectId: "project-1",
      defaultModel: null,
    }),
    event(3, "thread", "thread-0", 0, "thread.created", {
      threadId: "thread-0",
      model: "claude-opus",
    }),
  ];
};

// A V1 database: migration 55 turns its projects into events.
const legacyDatabase = () => {
  const event = (id, kind, stream, version, type, payload, actor = "client") =>
    insert("orchestration_events", {
      event_id: id,
      aggregate_kind: kind,
      stream_id: stream,
      stream_version: version,
      event_type: type,
      occurred_at: at(2),
      command_id: `command-${id}`,
      actor_kind: actor,
      payload_json: json(payload),
      metadata_json: json({ origin: { appVersion: "0.0.45" } }),
    });
  const project = (id, row) =>
    insert("projection_projects", {
      project_id: id,
      title: `Project ${id}`,
      workspace_root: `/work/${id}`,
      scripts_json: "[]",
      created_at: at(1),
      updated_at: at(3),
      deleted_at: null,
      default_model_selection_json: null,
      ...row,
    });
  return [
    project("alpha", {
      title: 'Alpha "quoted" \\ 東京\u0001',
      scripts_json: json([{ id: "test", name: "Test", command: "npm test" }]),
      default_model_selection_json: json({ instanceId: "codex", model: "gpt-5.4" }),
    }),
    project("beta", { created_at: at(2), deleted_at: at(5) }),
    event("p0", "project", "alpha", 0, "project.created", { projectId: "alpha" }),
    event("p1", "project", "alpha", 1, "project.meta-updated", { projectId: "alpha" }),
    insert("projection_threads", {
      thread_id: "old-thread",
      project_id: "alpha",
      title: "Old thread",
      created_at: at(1),
      updated_at: at(2),
      model_selection_json: json({ instanceId: "codex", model: "gpt-5.4" }),
      settled_override: "settled",
      settled_at: at(2),
    }),
    insert("projection_thread_messages", {
      message_id: "old-message",
      thread_id: "old-thread",
      role: "user",
      text: "An old question",
      is_streaming: 0,
      created_at: at(1),
      updated_at: at(1),
    }),
    event("t0", "thread", "old-thread", 0, "thread.settled", {
      threadId: "old-thread",
      settledAt: at(2),
    }),
    insert("orchestration_command_receipts", {
      command_id: "command-p0",
      aggregate_kind: "project",
      aggregate_id: "alpha",
      accepted_at: at(1),
      result_sequence: 1,
      status: "accepted",
      error: null,
    }),
  ];
};

const thread = (id, payload = {}, row = {}) =>
  insert("orchestration_v2_projection_threads", {
    thread_id: id,
    project_id: "alpha",
    title: `Thread ${id}`,
    default_provider: "codex",
    runtime_mode: "full-access",
    interaction_mode: "default",
    created_at: at(6),
    updated_at: at(6),
    payload_json: json({ id, title: `Thread ${id}`, ...payload }),
    ...row,
  });

const message = (id, text, row = {}, payload = {}) =>
  insert("orchestration_v2_projection_messages", {
    message_id: id,
    thread_id: "thread:chat",
    role: "user",
    streaming: 0,
    created_at: at(7),
    updated_at: at(7),
    payload_json: json({ text, ...payload }),
    ...row,
  });

const item = (id, output, extra = {}) => ({
  id,
  threadId: "thread:chat",
  type: "dynamic_tool",
  toolName: "Read",
  input: {},
  output,
  ...extra,
});

const turnItem = (ordinal, value) =>
  insert("orchestration_v2_projection_turn_items", {
    turn_item_id: value.id,
    thread_id: "thread:chat",
    ordinal,
    type: value.type,
    status: "completed",
    updated_at: at(8),
    payload_json: json(value),
  });

const turnItemEvent = (version, value) =>
  insert("orchestration_events", {
    event_id: `event:${value.id}`,
    aggregate_kind: "thread",
    stream_id: "thread:images",
    stream_version: version,
    event_type: "turn-item.updated",
    occurred_at: at(8),
    actor_kind: "provider",
    payload_json: json(value),
    metadata_json: "{}",
    application_event_version: 2,
  });

// The shapes image bytes are stored in, and ones that only look like them.
export const imageItems = () => {
  const image = { type: "image", data: png, mimeType: "image/png" };
  const source = { type: "image", source: { type: "base64", media_type: "image/jpeg", data: png } };
  return [
    item("read", { type: "image", file: { base64: png, type: "image/png" } }),
    item("served", [image, { type: "text", text: "ok" }]),
    item("source", { content: [source] }),
    item("ninth", Array.from({ length: 10 }, () => image)),
    item("vector", [{ type: "image", data: png, mimeType: "image/svg+xml" }]),
    item("typed", { mime_type: "IMAGE/PNG", data: png, sizeBytes: 1, note: "kept" }),
    item("keyed", { image: { blob: png, mediaType: "x" } }),
    item("short", { mimeType: "image/png", data: "abc" }),
    item("other", { mimeType: "text/plain", data: png }),
    item("url", { a: [`data:image/png;base64,${png}`], b: `data:image/png;base64,${png}` }),
    item(
      "previewed",
      { b: `DATA:image/x.y+z;BASE64,${png}`, content: [image] },
      { viewedImagePath: " /tmp/shot.PNG " },
    ),
    item("remote", { content: [image] }, { viewedImagePath: "https://example.test/a.png" }),
    item(
      "app",
      {
        content: [{ type: "image", data: png, mimeType: "image/gif" }],
        result: { content: [image] },
        t3McpApp: { attachmentId: "a", server: "s", tool: "t", resourceUri: "ui://view" },
      },
    ),
    item("deep", Array.from({ length: 36 }).reduce((value) => ({ value }), image)),
    item("scalar", "data:image/png;base64,abc"),
    { ...item("command", { mimeType: "image/png", data: png }), type: "command_execution" },
  ];
};

const citationMessages = () => [
  thread("thread:chat"),
  thread("thread:child", { lineage: { relationshipToParent: "subagent" } }),
  thread("thread:archived", {}, { archived_at: at(9) }),
  message("quoted", `${quote} quiet silver lantern`),
  message("answer", `${quote}\n${quote}`, { role: "assistant" }),
  message("invalid", "[Assistant quote](t3-citation://v1/not-a-citation)"),
  message("streaming", quote, { streaming: 1 }),
  message("generated", "a generated notice", {}, { createdBy: "agent" }),
  message("child", quote, { thread_id: "thread:child" }),
  message("archived", "kept out", { thread_id: "thread:archived" }),
  message("number", 5),
  message("apostrophe", "it\u2019s the kittiwake's nest"),
  message("placeholder", "Ultrathink: "),
  ...imageItems()
    .slice(0, 3)
    .map((value, index) => turnItem(index + 100, value)),
];

const imageRows = () => [
  thread("thread:chat"),
  ...imageItems().map((value, index) => turnItem(index, value)),
  ...imageItems().map((value, index) => turnItemEvent(index, value)),
];

const linkMessages = () => [
  thread("thread:chat"),
  message("escaped", String.raw`See [v1\.2 \#3](https://release.dev/n)`),
  message(
    "partly",
    String.raw`Updated [posts.\$postId\_x.tsx](https://example.test/source)`,
    {},
  ),
  message("plain", "See [notes](https://example.test/notes)"),
  message("code", "Use `[a](b)` and ![image [nested]](<a file.png> \"title\")"),
  message("streaming", String.raw`[v1\.2](x)`, { streaming: 1 }),
];

const cjkMessages = () => [
  thread("thread:chat"),
  message("han", "明天部署到生产环境"),
  message("kana", "がんばって検索します", { role: "assistant" }),
  message("hangul", "\u1112\u1161\u11ab\u1100\u1173\u11af 검색"),
  message("latin", "plain résumé text"),
  message("linked", "[灯台\\.md](x)", { search_text: "灯台.md" }),
  message("streaming", "検索中", { streaming: 1 }),
];

const row = (table, key, value, columns) =>
  insert(`orchestration_v2_projection_${table}`, {
    [key]: value.id,
    thread_id: "thread:chat",
    ...columns,
    payload_json: json(value),
  });

const run = (ordinal, status, payload = {}, columns = {}) =>
  row("runs", "run_id", { id: `run:${ordinal}`, ordinal, status, ...payload }, {
    ordinal,
    provider: "claudeAgent",
    status,
    requested_at: at(10),
    completed_at: status === "running" || status === "queued" ? null : at(10 + (ordinal % 9)),
    ...columns,
  });

const prompt = (ordinal, text, payload = {}, columns = {}) => {
  const id = `item:prompt:${ordinal}`;
  const value = { id, type: "user_message", messageId: `message:${ordinal}`, text, ...payload };
  return row("turn_items", "turn_item_id", value, {
    run_id: `run:${ordinal}`,
    ordinal: ordinal * 10,
    type: "user_message",
    status: "completed",
    updated_at: at(10),
    ...columns,
  });
};

const providerTurn = (ordinal, status, payload = {}) =>
  row("provider_turns", "provider_turn_id", { id: `provider-turn:${ordinal}`, ...payload }, {
    provider_thread_id: "provider-thread:one",
    node_id: `node:${ordinal}`,
    run_attempt_id: `attempt:${ordinal}`,
    ordinal,
    status,
  });

const subagent = (name, payload, columns = {}) =>
  row("subagents", "subagent_id", { id: `node:${name}`, ...payload }, {
    provider: "claudeAgent",
    parent_node_id: "node:1",
    origin: "app_owned",
    status: payload.status,
    updated_at: at(11),
    ...columns,
  });

const checkpoint = (ordinal, status, columns = {}) =>
  row("checkpoints", "checkpoint_id", { id: `checkpoint:${ordinal}`, status }, {
    scope_id: "scope:root",
    run_id: ordinal === 0 ? null : `run:${ordinal}`,
    node_id: `node:${ordinal}`,
    ordinal_within_scope: ordinal,
    app_run_ordinal: ordinal === 0 ? null : ordinal,
    status,
    captured_at: at(11),
    ...columns,
  });

const transfer = (name, type, status) =>
  row("context_transfers", "context_transfer_id", { id: `context-transfer:${name}` }, {
    thread_id: undefined,
    source_thread_id: "thread:child",
    target_thread_id: "thread:chat",
    type,
    status,
    updated_at: at(11),
  });

// Migrations 164 to 173 index these tables, and 168 also counts from their rows
// which runs a model change can be seen at.
const liveWork = () => [
  thread("thread:chat", {
    pullRequests: [{ number: 7, watch: { startedAt: at(9), wakes: 0 } }],
  }),
  thread("thread:child", { lineage: { relationshipToParent: "subagent" } }),
  thread("thread:deleted", { worktreePath: "/work/tree" }, { deleted_at: at(12) }),
  thread("thread:broken", {}, { deleted_at: at(12), payload_json: "{not json" }),
  prompt(1, "Look at the lighthouse"),
  prompt(2, " /compact\u00a0"),
  prompt(3, "/COMPACT", { attachments: [{ id: "a" }] }),
  prompt(4, "Answer", { messageId: "async-answer:4" }),
  prompt(5, "Later", { inputIntent: "queued_turn" }, { status: "pending" }),
  prompt(6, "Now", { inputIntent: "queued_turn" }),
  ...[1, 2, 3, 5, 6, 7].map((ordinal) =>
    run(ordinal, "completed", {
      userMessageId: `message:${ordinal}`,
      startedAt: at(10),
      ...(ordinal === 6 ? { freshContext: true } : {}),
    }),
  ),
  run(4, "completed", { userMessageId: "async-answer:4" }),
  run(8, "completed", { contextHandoffId: "context-handoff:8" }),
  run(9, "completed", { restartCancelledBackgroundWork: [{ kind: "command" }] }),
  run(10, "completed", { delegatedCompletion: { disposition: "stopped" } }),
  run(11, "completed", { delegatedCompletion: { disposition: "open", reopenedAfterStop: true } }),
  run(12, "completed", {}, { payload_json: "{not json" }),
  run(13, "failed", { userMessageId: "message:1" }),
  run(14, "running", { userMessageId: "message:1" }),
  run(15, "queued"),
  // Its prompt arrives after it.
  run(16, "completed", { userMessageId: "message:16" }),
  prompt(16, "Late"),
  providerTurn(1, "completed", { tokenUsage: { updatedAt: at(10), totalTokens: 5 } }),
  providerTurn(2, "completed", { tokenUsage: { updatedAt: "now" } }),
  providerTurn(3, "running", { tokenUsage: null }),
  providerTurn(4, "waiting"),
  ...["pending", "running", "waiting", "completed"].map((status, index) =>
    row("run_attempts", "attempt_id", { id: `attempt:${index}`, status }, {
      run_id: `run:${index}`,
      attempt_ordinal: 1,
      root_node_id: `node:${index}`,
      provider: "claudeAgent",
      provider_thread_id: "provider-thread:one",
      status,
    }),
  ),
  checkpoint(0, "ready"),
  checkpoint(1, "ready"),
  checkpoint(2, "pending"),
  checkpoint(3, "missing"),
  transfer("one", "merge_back", "pending"),
  transfer("two", "merge_back", "consumed"),
  transfer("three", "fork", "pending"),
  subagent("local", { status: "running", result: null }, { child_thread_id: "thread:child" }),
  subagent("there", { status: "running", result: null, remoteChild: { environmentId: "e" } }),
  subagent("stopped", { status: "cancelled", result: "x", remoteChild: { stoppedThere: false } }),
  subagent("done", {
    status: "completed",
    result: "x",
    remoteChild: { stoppedThere: true },
    remoteResultRunId: "run:2",
    completionDelivery: { state: "delivered", sharedRemoteResult: true },
  }),
  row("provider_threads", "provider_thread_id", {
    id: "provider-thread:one",
    nativeThreadRef: { driver: "claudeAgent", nativeId: "native-one", strength: "strong" },
  }, { provider: "claudeAgent", driver: "claudeAgent", provider_instance_id: "claudeAgent",
    status: "active", updated_at: at(11) }),
  insert("task_folders", {
    root: "/work/tasks/one",
    real_root: "/work/tasks/one",
    project_id: "alpha",
    project_root: "/work/alpha",
    anchor: "/work/alpha",
    project_path: "alpha",
    project_is_worktree: 0,
    repositories_json: "[]",
    created_at: at(11),
  }),
];

/** Each database to stop at, and the rows put in it there. */
export const stops = [
  [0, null],
  [15, beforeModelSelections],
  [31, null],
  [54, legacyDatabase],
  [62, null],
  [67, citationMessages],
  [80, citationMessages],
  [129, citationMessages],
  [132, imageRows],
  [133, linkMessages],
  [162, cjkMessages],
  [164, liveWork],
  [168, liveWork],
  [172, null],
].map(([stop, rows]) => ({ at: stop, seed: rows ? rows().join("\n") : "" }));
