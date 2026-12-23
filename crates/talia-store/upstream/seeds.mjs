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

// Migrations 50, 64 and 66 rewrite rows in JavaScript.

/** Links as each host writes them, and ones that are read in another way. */
const links = [
  { repository: "Owner/Repo", number: 1, url: "https://github.com/Owner/Repo/pull/1" },
  { repository: "Owner/Repo", number: 2, url: "https://GitHub.example.com/Owner/Repo/pull/2/files?x=1#y" },
  { repository: "Group/Sub/Project", number: 3, url: "https://gitlab.com/Group/Sub/Project/-/merge_requests/3" },
  { repository: "Team/Repo", number: 4, url: "https://codeberg.org:8443/Team/Repo/pulls/4" },
  { repository: "Team/Repo", number: 5, url: "http://forge.example.com/Team/Repo/pulls/5" },
  { repository: "Work/Repo", number: 6, url: "https://bitbucket.org/Work/Repo/pull-requests/6" },
  { repository: "project/Repo", number: 7, url: "https://dev.azure.com/Org/project/_git/Repo/pullrequest/7" },
  { repository: "project/Repo", number: 8, url: "https://Org.visualstudio.com/DefaultCollection/project/_git/Repo/pullrequest/8" },
  { repository: "project/Repo", number: 9, url: "https://tfs.example.com:8080/tfs/_git/Repo/pullrequest/9" },
  { repository: "Owner/Repo", number: 10, url: "https://git.cafe/Owner/Repo/pull/10" },
  { repository: "Owner/Repo", number: 11, url: "https://staging.git.cafe/Owner/Repo/pulls/11" },
  { repository: "Owner/Repo", number: 12, url: "https://user:word@github.com:443/Owner/Repo/pull/12" },
  { repository: "Owner/Repo", number: 13, url: "https://example.com/Ünïcode Path/Repo/pulls/13" },
  // The number of the link is another one.
  { repository: "Other/Repo", number: 14, url: "https://codeberg.org/Team/Repo/pulls/99" },
  { repository: "Other/Repo", number: 15, url: "not a url" },
  { repository: "Other/Repo", number: 16, url: "mailto:someone@example.com" },
  { repository: "  Spaced/Repo ", number: 17, url: "  https://github.com/Spaced/Repo/pull/17 " },
  { repository: "Owner/Repo", number: 18, url: "ssh://git@github.com/Owner/Repo/pull/18" },
  { repository: "Owner/Repo", number: 19, url: "https://[::1]:3000/Owner/Repo/pulls/19" },
];

const oldThread = (id, row = {}) =>
  insert("projection_threads", {
    thread_id: id,
    project_id: "alpha",
    title: `Thread ${id}`,
    created_at: "2026-07-01T00:00:00.000Z",
    updated_at: at(3),
    model_selection_json: json({ instanceId: "codex", model: "gpt-5.4" }),
    ...row,
  });

/** Threads of the first generation with a linked pull request (migration 50). */
const linkedThreadsOfOld = () => [
  ...links.map((link, index) =>
    oldThread(`linked-${index}`, { linked_pull_request_json: json({ projectId: "alpha", ...link }) }),
  ),
  // None of these makes a row.
  ...[
    "not json",
    "null",
    "[]",
    json({ repository: "a/b", number: 1.5, url: "https://github.com/a/b/pull/1" }),
    json({ repository: "a/b", number: 0, url: "https://github.com/a/b/pull/0" }),
    json({ repository: " ", number: 1, url: "https://github.com/a/b/pull/1" }),
    json({ repository: "a/b", number: "1", url: "https://github.com/a/b/pull/1" }),
    json({ repository: "a/b", number: 1 }),
  ].map((value, index) => oldThread(`unlinked-${index}`, { linked_pull_request_json: value })),
];

/** Threads and events of the second generation with a linked pull request (migration 64). */
const linkedThreads = () => {
  const payload = (link) => ({ linkedPullRequest: { projectId: "alpha", ...link }, updatedAt: at(7) });
  const event = (id, type, version, value) =>
    insert("orchestration_events", {
      event_id: id,
      aggregate_kind: "thread",
      stream_id: id,
      stream_version: 0,
      event_type: type,
      occurred_at: at(7),
      actor_kind: "server",
      payload_json: json(value),
      metadata_json: "{}",
      application_event_version: version,
    });
  return [
    ...links.map((link, index) => thread(`linked-${index}`, payload(link))),
    ...links.map((link, index) => event(`linked-${index}`, "thread.metadata-updated", 2, payload(link))),
    thread("has-links", { pullRequests: [], ...payload(links[0]) }),
    thread("no-object", { linkedPullRequest: null }),
    event("first-generation", "thread.meta-updated", 1, payload(links[0])),
    event("not-a-thread-event", "run.updated", 2, payload(links[0])),
  ];
};

/**
 * Threads that one client settled all at once (migration 66), each with another
 * history of what was last done in it, beside settlements that stay.
 */
const sweptThreads = () => {
  const stamp = (time) => `2026-08-${time}.000Z`;
  const rows = [];
  let events = 0;
  const event = (thread, type, when, payload, more = {}) => {
    events += 1;
    rows.push(
      insert("orchestration_events", {
        event_id: `swept-${events}`,
        aggregate_kind: "thread",
        stream_id: thread,
        stream_version: events,
        event_type: type,
        occurred_at: when,
        actor_kind: "server",
        payload_json: json({ threadId: thread, ...payload }),
        metadata_json: "{}",
        application_event_version: 1,
        ...more,
      }),
    );
  };
  const session = (thread, when, status, activeTurnId, updatedAt) =>
    event(thread, "thread.session-set", stamp(when), { session: { status, activeTurnId, updatedAt } });
  const said = (thread, when, turnId, streaming, updated, role = "assistant") =>
    event(thread, "thread.message-sent", stamp(when), {
      turnId,
      role,
      streaming,
      createdAt: stamp(when),
      updatedAt: stamp(updated ?? when),
    });
  const asked = (thread, when) =>
    event(thread, "thread.turn-start-requested", stamp(when), { createdAt: stamp(when) });
  const diff = (thread, when, turnId, checkpointTurnCount) =>
    event(thread, "thread.turn-diff-completed", stamp(when), { turnId, checkpointTurnCount, completedAt: stamp(when) });
  const message = (thread, when, role = "user") =>
    rows.push(
      insert("projection_thread_messages", {
        message_id: `${thread}-${when}-${role}`,
        thread_id: thread,
        role,
        text: "A question",
        is_streaming: 0,
        created_at: stamp(when),
        updated_at: stamp(when),
      }),
    );
  const histories = [
    (id) => {
      message(id, "01T09:00:00");
      message(id, "02T09:00:00");
      message(id, "03T09:00:00", "assistant");
      message(id, "20T09:00:00");
    },
    (id) => {
      asked(id, "02T10:00:00");
      asked(id, "25T10:00:00");
    },
    (id) => {
      session(id, "02T10:00:00", "running", "t1", stamp("02T10:00:00"));
      session(id, "02T11:00:00", "idle", null, stamp("02T10:59:00"));
    },
    (id) => {
      session(id, "02T10:00:00", "running", "t1", stamp("02T10:00:00"));
      session(id, "02T11:00:00", "error", null, "soon");
    },
    (id) => {
      said(id, "03T10:00:00", "t1", false, "03T10:05:00");
      said(id, "03T11:00:00", "t1", false, "04T11:00:00");
      said(id, "03T12:00:00", null, false);
      said(id, "03T13:00:00", "t2", false, undefined, "user");
    },
    (id) => {
      said(id, "02T10:00:00", "t1", true);
      session(id, "05T10:00:00", "running", "t2", stamp("05T09:00:00"));
    },
    (id) => {
      session(id, "02T10:00:00", "running", "t1", stamp("02T10:00:00"));
      event(id, "thread.turn-interrupt-requested", stamp("02T10:30:00"), { turnId: "t1", createdAt: stamp("02T10:30:00") });
      session(id, "02T11:00:00", "running", "t1", stamp("02T11:00:00"));
      session(id, "02T12:00:00", "ready", null, stamp("02T12:00:00"));
    },
    (id) => {
      session(id, "02T10:00:00", "running", "t1", stamp("02T10:00:00"));
      diff(id, "02T10:30:00", "t1", 1);
      diff(id, "02T10:40:00", "t2", 2);
      diff(id, "02T10:45:00", "t3", null);
      session(id, "02T10:50:00", "running", "t4", stamp("02T10:50:00"));
      event(id, "thread.reverted", stamp("02T10:55:00"), { turnCount: 1 });
      session(id, "06T10:00:00", "stopped", null, stamp("06T10:00:00"));
    },
    (id) => {
      session(id, "02T10:00:00", "running", "t1", stamp("02T10:00:00"));
      event(id, "thread.created", stamp("02T11:00:00"), {});
      session(id, "07T10:00:00", "idle", null, stamp("07T10:00:00"));
    },
    // Nothing was done: the thread's own creation.
    () => {},
    (id) => session(id, "08T10:00:00", "stopped", null, stamp("08T10:00:00")),
    (id) => {
      message(id, "04T09:00:00");
      asked(id, "03T10:00:00");
    },
  ];
  // Who is settled when: a sweep of twelve, one client of another version in
  // it, nine that are too few, and twelve after the fix.
  const settle = (id, when, appVersion = "0.0.36", history = () => {}) => {
    history(id);
    event(id, "thread.settled", when, { settledAt: when }, { actor_kind: "client", metadata_json: json({ origin: { appVersion } }) });
    rows.push(oldThread(id, { settled_override: "settled", settled_at: when }));
    const settled = { settledOverride: "settled", settledAt: when };
    rows.push(thread(id, { ...settled, createdAt: "2026-07-01T00:00:00.000Z" }));
    event(id, "thread.settled", when, { ...settled, createdAt: "2026-07-02T00:00:00.000Z" }, { application_event_version: 2 });
    event(id, "thread.metadata-updated", when, settled, { application_event_version: 2 });
  };
  const two = (number) => String(number).padStart(2, "0");
  histories.forEach((history, index) => settle(`swept-${two(index)}`, stamp(`15T10:00:${two(index * 4)}`), "0.0.36", history));
  settle("another-version", stamp("15T10:00:50"), "0.0.39");
  for (let index = 0; index < 9; index++) settle(`few-${index}`, stamp(`15T12:00:${two(index)}`));
  for (let index = 0; index < 12; index++) settle(`fixed-${two(index)}`, `2026-09-06T10:00:${two(index)}.000Z`);
  return rows;
};

/** Each database to stop at, and the rows put in it there. */
export const stops = [
  [0, null],
  [15, beforeModelSelections],
  [31, null],
  [49, linkedThreadsOfOld],
  [54, legacyDatabase],
  [62, null],
  [63, linkedThreads],
  [65, sweptThreads],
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
