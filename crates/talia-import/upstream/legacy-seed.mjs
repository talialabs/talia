// The old rows that legacy.mjs gives both importers: threads as T3 Code kept
// them before its second generation, with what can be odd about them. All made
// up.

const quote = (value) =>
  value === null || value === undefined
    ? "NULL"
    : typeof value === "number"
      ? String(value)
      : `'${String(value).replaceAll("'", "''")}'`;

const insert = (table, row) =>
  `INSERT INTO ${table} (${Object.keys(row).join(", ")}) VALUES (${Object.values(row)
    .map(quote)
    .join(", ")});`;

const at = (minute) => new Date(Date.UTC(2026, 0, 2, 0, minute)).toISOString();

const statements = [];

statements.push(
  insert("projection_projects", {
    project_id: "project:old",
    title: "Old project",
    workspace_root: "/nowhere/old-project",
    scripts_json: "[]",
    created_at: at(0),
    updated_at: at(0),
  }),
);

const thread = (id, extra = {}) =>
  statements.push(
    insert("projection_threads", {
      thread_id: id,
      project_id: "project:old",
      title: `Thread ${id}`,
      model_selection_json: '{"instanceId":"codex","model":"gpt-5.4"}',
      runtime_mode: "full-access",
      interaction_mode: "default",
      created_at: at(1),
      updated_at: at(2),
      ...extra,
    }),
  );

const message = (threadId, id, role, text, minute, extra = {}) =>
  statements.push(
    insert("projection_thread_messages", {
      message_id: id,
      thread_id: threadId,
      role,
      text,
      is_streaming: 0,
      created_at: at(minute),
      updated_at: at(minute + 1),
      ...extra,
    }),
  );

// Three batches and a half. Some share a time, so their ids order them.
thread("thread:long", { created_at: at(1), updated_at: at(400) });
for (let index = 0; index < 120; index += 1) {
  const id = `long:${String(index).padStart(3, "0")}`;
  const role = index % 2 === 0 ? "user" : "assistant";
  message("thread:long", id, role, `Message ${index} ünïcode 漢字 🦀 "quoted"`, 10 + (index >> 2));
}
message("thread:long", "long:system", "system", "A system message is not converted", 12);

thread("thread:files", { created_at: at(3), branch: " feature ", worktree_path: " /nowhere/wt " });
const image = {
  type: "image",
  id: "att-1",
  name: "shot.png",
  mimeType: "image/png",
  sizeBytes: 1234,
};
const context = {
  version: 1,
  records: [{ id: "ctx-1", kind: "mention", label: "a.ts", path: "src/a.ts" }],
};
message("thread:files", "files:1", "user", "Look at this", 3, {
  attachments_json: JSON.stringify([image]),
  context_json: JSON.stringify(context),
});
message("thread:files", "files:2", "assistant", "Half an ans", 4, {
  is_streaming: 1,
  context_json: JSON.stringify(context),
});
// One bad attachment loses the list, not the message.
message("thread:files", "files:3", "user", "Bad extras", 5, {
  attachments_json: JSON.stringify([image, { type: "image" }]),
  context_json: "{not json",
});
message("thread:files", "files:4", "assistant", "", 6, {
  attachments_json: "not json",
  context_json: JSON.stringify({ version: 2, records: [] }),
});

thread("thread:odd", {
  title: "  ",
  model_selection_json: "{broken",
  runtime_mode: "something-else",
  interaction_mode: "plan",
  branch: "  ",
  created_at: "not a time",
  updated_at: "2026-01-03 10:00:00",
  archived_at: "also not a time",
  settled_override: "maybe",
});
message("thread:odd", "odd:1", "user", "Times that do not parse", 0, {
  created_at: "yesterday",
  updated_at: "nonsense",
});
message("thread:odd", "odd:2", "assistant", "Only one of them", 0, {
  created_at: "zzz",
  updated_at: "2026-01-04",
});

const linked = {
  repository: "example/repo",
  number: 12,
  url: "https://github.com/example/repo/pull/12",
};
thread("thread:state", {
  created_at: at(5),
  archived_at: at(6),
  settled_override: "settled",
  settled_at: at(7),
  unsettled_at: at(8),
  snoozed_until: at(9),
  snoozed_at: at(10),
  pinned_at: at(11),
  pin_order_key: " a0 ",
  auto_settle_disabled_at: at(12),
  active_order_key: "b1",
  linked_pull_request_json: JSON.stringify(linked),
  branch_pull_request_json: JSON.stringify({ ...linked, number: 13 }),
});
message("thread:state", "state:1", "assistant", "Nobody asked", 5);
statements.push(
  insert("projection_thread_pull_requests", {
    thread_id: "thread:state",
    host: "github.com",
    repository: "example/repo",
    number: 14,
    url: "https://github.com/example/repo/pull/14",
    source: "manual",
    linked_at: at(13),
    snapshot_json: null,
    stack_json: null,
  }),
);

thread("thread:deleted", { created_at: at(14), deleted_at: at(15) });
message("thread:deleted", "deleted:1", "user", "Deleted question", 14);
message("thread:deleted", "deleted:2", "assistant", "Deleted answer", 15);

thread("thread:empty", { created_at: at(16) });

export const seed = statements.join("\n");
