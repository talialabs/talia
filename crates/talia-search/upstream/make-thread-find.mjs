// Fills a database with upstream's own stores, then records what its find in a
// thread answers from it. Everything in it is made up.
//
//   . scripts/upstream-env.sh
//   node crates/talia-search/upstream/make-thread-find.mjs
import {
  cleanUp,
  DateTime,
  Effect,
  Layer,
  load,
  run,
  SqlClient,
  write,
} from "./lib.mjs";

const SqlitePersistence = await load("src/persistence/Sqlite.ts");
const ProjectionStore = await load("src/orchestration-v2/ProjectionStore.ts");
const ProjectStore = await load("src/orchestration-v2/ProjectStore.ts");
const NodeCrypto = await load("node_modules/@effect/platform-node/dist/NodeCrypto.js");
const Stream = await load("node_modules/effect/dist/Stream.js");
const Option = await load("node_modules/effect/dist/Option.js");
const Ws = await load("src/ws.ts");
const ThreadManagement = await load("src/orchestration-v2/ThreadManagementService.ts");
const Projects = await load("src/project/ProjectService.ts");
const Providers = await load("src/provider/ProviderRegistry.ts");

const NOW = Date.UTC(2026, 8, 28);
const at = (minutes) => DateTime.makeUnsafe(NOW + minutes * 60_000);
const iso = new Date(NOW).toISOString();

const providerInstanceId = "codex";
let eventNumber = 0;
const eid = () => `event:${++eventNumber}`;

const projectEvent = (type, projectId, payload) => ({
  sequence: 0,
  eventId: eid(),
  aggregateKind: "project",
  aggregateId: projectId,
  occurredAt: iso,
  commandId: null,
  causationEventId: null,
  correlationId: null,
  metadata: {},
  type,
  payload: { projectId, ...payload },
});

const project = (projectId) =>
  projectEvent("project.created", projectId, {
    title: "Talia Server",
    workspaceRoot: "/work/talia",
    defaultModelSelection: null,
    scripts: [],
    createdAt: iso,
    updatedAt: iso,
  });

const threadEvent = (type, threadId, payload) => ({
  id: eid(),
  type,
  threadId,
  providerInstanceId,
  occurredAt: at(0),
  payload,
});

const thread = (threadId, more = {}) =>
  threadEvent("thread.created", threadId, {
    createdBy: "user",
    creationSource: "web",
    id: threadId,
    projectId: "project:talia",
    title: "A thread",
    providerInstanceId,
    modelSelection: { instanceId: providerInstanceId, model: "gpt-5" },
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    linkedPullRequest: null,
    branchPullRequest: null,
    activeProviderThreadId: null,
    lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: threadId },
    forkedFrom: null,
    createdAt: at(0),
    updatedAt: at(0),
    archivedAt: null,
    settledOverride: null,
    settledAt: null,
    lastVisitedAt: null,
    deletedAt: null,
    ...more,
  });

const runRecord = (threadId, id, ordinal) =>
  threadEvent("run.created", threadId, {
    id,
    threadId,
    ordinal,
    providerInstanceId,
    modelSelection: { instanceId: providerInstanceId, model: "gpt-5" },
    providerThreadId: null,
    userMessageId: `message:${id}`,
    rootNodeId: null,
    activeAttemptId: null,
    status: "completed",
    requestedAt: at(ordinal),
    startedAt: at(ordinal),
    completedAt: at(ordinal),
    checkpointId: null,
    contextHandoffId: null,
  });

let ordinal = 0;
const item = (threadId, runId, type, fields) => {
  const number = ++ordinal;
  return threadEvent("turn-item.updated", threadId, {
    id: `item:${number}`,
    threadId,
    runId,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: number,
    status: "completed",
    title: null,
    startedAt: at(number),
    completedAt: at(number),
    updatedAt: at(number),
    type,
    ...fields,
  });
};
const user = (threadId, runId, messageId, text) =>
  item(threadId, runId, "user_message", {
    createdBy: "user",
    creationSource: "web",
    messageId,
    inputIntent: "turn_start",
    text,
    attachments: [],
  });
let replies = 0;
const assistant = (threadId, runId, text) =>
  item(threadId, runId, "assistant_message", {
    messageId: `reply:${++replies}`,
    text,
    streaming: false,
  });
const tool = (threadId, runId, toolName, output) =>
  item(threadId, runId, "dynamic_tool", { toolName, input: {}, output });
const asked = (threadId, runId, requestId, questions, answer) =>
  item(threadId, runId, "user_input_request", {
    requestId,
    questions,
    ...(answer === undefined
      ? {}
      : { questionAnswer: { requestId, attachmentsByQuestionId: {}, ...answer } }),
  });

const A = "thread:auth";
const B = "thread:fork";
const events = [thread(A)];
const add = (...list) => events.push(...list);

add(
  runRecord(A, "run:1", 1),
  user(A, "run:1", "message:run:1", "please clean the **auth** token handling in $review"),
  assistant(
    A,
    "run:1",
    "I looked at the **auth** token code in `src/auth/token.rs:42`.\n\n- the token is rotated\n- auth again, auth\n\n```rs\nlet token = auth();\n```",
  ),
  item(A, "run:1", "reasoning", { text: "auth reasoning is not searched", streaming: false }),
  tool(A, "run:1", "mcp__t3-code__html_render", {
    structuredContent: { htmlRender: { attachmentId: "page", title: "Auth page", height: 200 } },
  }),
  assistant(A, "run:1", "  "),

  runRecord(A, "run:2", 2),
  user(A, "run:2", "message:run:2", "now rotate it"),
  tool(A, "run:2", "Bash", { structuredContent: { ok: true } }),
  assistant(A, "run:2", ""),
  item(A, "run:2", "proposed_plan", {
    planId: "plan:1",
    markdown: "# Rotate the auth token\n\n## Summary\n\nStore the token, then rotate it.\n\n1. store\n2. rotate",
    streaming: false,
  }),

  runRecord(A, "run:3", 3),
  user(A, "run:3", "message:run:3", "which store?"),
  asked(
    A,
    "run:3",
    "request:1",
    [
      {
        id: "store",
        header: "Store",
        question: "Which token store?",
        options: [{ label: "The auth table", description: "d", value: "table" }],
      },
      { id: "extra", header: "Extra", question: "Anything else for auth?", options: [], multiSelect: true },
    ],
    {
      questionTextById: { store: "Which token store?", extra: "Anything else for auth?" },
      answers: { store: "table", extra: [] },
    },
  ),
  user(A, "run:3", "async-answer:request:1", "Which token store? The auth table"),
  asked(A, "run:3", "request:2", [{ id: "q", header: "H", question: "Unanswered auth?", options: [] }]),
  assistant(A, "run:3", "(empty) is not what this says: token."),

  runRecord(A, "run:4", 4),
  item(A, "run:4", "compaction", { driver: "claudeAgent", summary: "auth summary" }),
  asked(A, "run:4", "request:3", [{ id: "resume", header: "Resume", question: "Compact?", options: [] }], {
    questionTextById: {
      resume: "This session is 1h 5m old and uses 210,000 tokens. Compact it before continuing?",
    },
    answers: { resume: "Compact and continue" },
  }),
  assistant(A, "run:4", ""),
);
for (let step = 5; step < 30; step++) {
  add(
    runRecord(A, `run:${step}`, step),
    user(A, `run:${step}`, `message:run:${step}`, `step ${step}: check the token${step % 3 === 0 ? " token" : ""}`),
    assistant(A, `run:${step}`, `Done with step ${step}.`),
  );
}
add(
  thread(B, {
    forkedFrom: { type: "run", threadId: A, runId: "run:2" },
    lineage: { parentThreadId: A, relationshipToParent: "fork", rootThreadId: A },
    worktreePath: "/work/fork",
  }),
  runRecord(B, "run:fork", 1),
  user(B, "run:fork", "message:run:fork", "another auth token question, see `/work/fork/src/a.rs`"),
  assistant(B, "run:fork", "The auth token stays."),
);

const skills = [{ name: "review", displayName: "Code Review" }];
const ask = (threadId, query, more = {}) => ({ threadId, query, skills, ...more });
const requests = [];
for (const query of [
  "auth",
  "token",
  "the",
  "AUTH",
  "store",
  "rotate",
  "none selected",
  "keine",
  "(empty",
  "code review",
  "token.rs · L42",
  "compact",
  "step 1",
  "nothing like this",
  "·",
]) {
  requests.push(ask(A, query));
  requests.push(ask(B, query));
}
requests.push(ask(A, "keine", { noneSelectedLabel: "Keine" }));
for (const index of [0, 1, 2, 5, 9, 17, 25, 40, 1000]) {
  requests.push(ask(A, "token", { index }));
}
for (const offset of [1, -1, 3, -40, 1000]) requests.push(ask(A, "token", { offset }));
requests.push(ask(A, "token", { index: 3, offset: 2 }));
for (const entryId of ["message:run:1", "reply:1", "item:9", "message:run:20", "message:nowhere"]) {
  for (const occurrence of [0, 1, 7]) {
    requests.push(ask(A, "token", { start: { entryId, occurrence } }));
  }
  requests.push(ask(A, "token", { offset: 1, start: { entryId, occurrence: 0 } }));
  requests.push(ask(A, "token", { index: 2, start: { entryId, occurrence: 0 } }));
}
const near = (query, entryId, before, after) =>
  ask(A, query, { start: { entryId, occurrence: 0, near: { before, after } } });
requests.push(near("auth", "reply:1", "- auth again, ", ""));
requests.push(near("auth", "reply:1", "the token is rotated\n- ", " again"));
requests.push(near("auth", "reply:1", "let token = ", "();"));
requests.push(near("auth", "reply:1", "looked at the **", "** token code"));
requests.push(near("token", "reply:1", "the **auth** ", " code in `src/auth/"));
requests.push(near("token", "item:9", "Store the ", ", then rotate it"));
requests.push(near("·", "reply:1", "token.rs ", " L42"));
requests.push(near("token", "message:run:9", "check the ", " token"));
requests.push({ ...near("auth", "reply:1", "- auth again, ", ""), index: 1 });
requests.push(ask("thread:absent", "auth"));

// The provider a client that sends no skills gets them from.
const skillsOf = (...names) => names.map(([name, displayName]) => ({
  name,
  ...(displayName === undefined ? {} : { displayName }),
  path: `/skills/${name}`,
  enabled: true,
}));
const provider = {
  instanceId: providerInstanceId,
  driver: "codex",
  enabled: true,
  installed: true,
  version: "1.0.0",
  status: "ready",
  auth: { status: "authenticated" },
  checkedAt: iso,
  models: [],
  slashCommands: [],
  skills: skillsOf(["review", "General Review"], ["plain"]),
  workspaceSnapshots: [
    {
      cwd: "/work/talia",
      checkedAt: iso,
      slashCommands: [],
      skills: skillsOf(["review", "Workspace Review"]),
    },
  ],
};
// The threads the lookup reads, as their records hold them.
const records = {
  [A]: { projectId: "project:talia", providerInstanceId, worktreePath: null },
  [B]: { projectId: "project:talia", providerInstanceId, worktreePath: "/work/fork" },
};
const lookup = Layer.mergeAll(
  Layer.succeed(ThreadManagement.ThreadManagementService, {
    getThreadRecords: (threadId) =>
      records[threadId] === undefined
        ? Effect.fail("no thread")
        : Effect.succeed({ thread: records[threadId] }),
  }),
  Layer.succeed(Projects.ProjectService, {
    getById: () => Effect.succeed(Option.some({ workspaceRoot: "/work/talia" })),
  }),
  Layer.succeed(Providers.ProviderRegistry, { getProviders: Effect.succeed([provider]) }),
);
for (const query of ["workspace review", "general review", "code review"]) {
  for (const threadId of [A, B]) {
    requests.push({ threadId, query });
    requests.push({ threadId, query, providerInstanceId: "other" });
  }
}
// Upstream answers a query it has counted in one frame, until eight others were.
for (const more of [{}, {}, { theme: "dark" }, { offset: 1 }, { theme: "dark" }]) {
  requests.push(ask(A, "the", more));
}
for (const query of ["a", "e", "i", "o", "u", "s", "t"]) requests.push(ask(A, query));
requests.push(ask(A, "the", { theme: "dark" }));
requests.push(ask(A, "the"));

const TABLES = [
  "projection_projects",
  "orchestration_v2_projection_threads",
  "orchestration_v2_projection_runs",
  "orchestration_v2_projection_turn_items",
  "orchestration_events",
];

const dump = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const tables = [];
  for (const table of TABLES) {
    const info = yield* sql.unsafe(`PRAGMA table_info(${table})`);
    const columns = info.map((column) => column.name);
    const rows = yield* sql.unsafe(`SELECT ${columns.join(", ")} FROM ${table} ORDER BY rowid`);
    tables.push({ table, columns, rows: rows.map((row) => columns.map((column) => row[column])) });
  }
  return tables;
});

const program = Effect.gen(function* () {
  const sql = yield* SqlClient.SqlClient;
  const projections = yield* ProjectionStore.ProjectionStoreV2;
  const projects = yield* ProjectStore.ProjectStoreV2;

  yield* projects.apply(project("project:talia"));
  for (const event of events) yield* projections.apply(event);
  // The stores write no events; find reads only their sequence numbers.
  let version = 0;
  for (const event of events) {
    version += 1;
    yield* sql`INSERT INTO orchestration_events (event_id, aggregate_kind, stream_id,
      stream_version, event_type, occurred_at, actor_kind, payload_json, metadata_json,
      application_event_version)
      VALUES (${event.id}, 'thread', ${event.threadId}, ${version}, ${event.type}, ${iso},
        'server', '{}', '{}', 2)`;
  }
  const tables = yield* dump;

  const cases = [];
  for (const request of requests) {
    const resolved = yield* Ws.resolveSearchThreadInput(request).pipe(Effect.provide(lookup));
    const frames = yield* projections.searchThreadStream(resolved).pipe(
      Stream.runCollect,
      Effect.map((results) => ({ frames: Array.from(results) })),
      Effect.catch((error) => Effect.succeed({ error: error._tag })),
    );
    cases.push({ request, ...frames });
  }
  return { tables, provider, cases };
});

const layer = Layer.mergeAll(
  ProjectionStore.layer.pipe(Layer.provide(NodeCrypto.layerDigest)),
  ProjectStore.layer,
).pipe(Layer.provideMerge(SqlitePersistence.layerMemory));

try {
  write("thread-find.json", await run(program.pipe(Effect.provide(layer))));
} finally {
  cleanUp();
}
