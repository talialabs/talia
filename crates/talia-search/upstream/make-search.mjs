// Fills a database with upstream's own stores, then records what its thread
// search answers from it. Everything in it is made up.
//
//   . scripts/upstream-env.sh
//   node crates/talia-search/upstream/make-search.mjs
import {
  cleanUp,
  Contracts,
  DateTime,
  Effect,
  Layer,
  load,
  run,
  Schema,
  SqlClient,
  TestClock,
  write,
} from "./lib.mjs";

const SqlitePersistence = await load("src/persistence/Sqlite.ts");
const ProjectionStore = await load("src/orchestration-v2/ProjectionStore.ts");
const ProjectStore = await load("src/orchestration-v2/ProjectStore.ts");
const ThreadSearch = await load("src/orchestration-v2/ThreadSearch.ts");
const NodeCrypto = await load("node_modules/@effect/platform-node/dist/NodeCrypto.js");

const NOW = Date.UTC(2026, 8, 28);
const DAY = 86_400_000;
const MINUTE = 60_000;
const ago = (days, minutes = 0) => DateTime.makeUnsafe(NOW - days * DAY + minutes * MINUTE);
const iso = (days) => new Date(NOW - days * DAY).toISOString();

const providerInstanceId = "codex";
let eventNumber = 0;
const eid = () => `event:${++eventNumber}`;

const projectEvent = (type, projectId, payload) => ({
  sequence: 0,
  eventId: eid(),
  aggregateKind: "project",
  aggregateId: projectId,
  occurredAt: iso(100),
  commandId: null,
  causationEventId: null,
  correlationId: null,
  metadata: {},
  type,
  payload: { projectId, ...payload },
});

const project = (projectId, title) =>
  projectEvent("project.created", projectId, {
    title,
    workspaceRoot: `/work/${projectId.slice("project:".length)}`,
    defaultModelSelection: null,
    scripts: [],
    createdAt: iso(100),
    updatedAt: iso(100),
  });

const thread = (threadId, projectId, title, days, more = {}) => ({
  id: eid(),
  type: "thread.created",
  threadId,
  providerInstanceId,
  occurredAt: ago(days),
  payload: {
    createdBy: "user",
    creationSource: more.createdBy === "agent" ? "mcp" : "web",
    id: threadId,
    projectId,
    title,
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
    createdAt: ago(days),
    updatedAt: ago(days),
    archivedAt: null,
    settledOverride: null,
    settledAt: null,
    lastVisitedAt: null,
    deletedAt: null,
    ...more,
  },
});

let messageNumber = 0;
const message = (threadId, role, text, days, more = {}) => {
  const id = `message:${++messageNumber}`;
  return {
    id: eid(),
    type: "message.updated",
    threadId,
    providerInstanceId,
    occurredAt: ago(days, messageNumber),
    payload: {
      createdBy: role === "user" ? "user" : "agent",
      creationSource: role === "user" ? "web" : "provider",
      id,
      threadId,
      runId: null,
      nodeId: null,
      role,
      text,
      attachments: [],
      streaming: false,
      createdAt: ago(days, messageNumber),
      updatedAt: ago(days, messageNumber),
      ...more,
    },
  };
};

const A = "project:talia";
const B = "project:docs";
const GONE = "project:gone";

const link = (number, title, repository = "acme/widgets", more = {}) => ({
  host: "github.com",
  repository,
  number,
  url: `https://github.com/${repository}/pull/${number}`,
  source: "manual",
  linkedAt: iso(9),
  snapshot:
    title === null
      ? null
      : {
          state: "open",
          title,
          headBranch: `pr-${number}`,
          baseBranch: "main",
          isDraft: false,
          updatedAt: iso(20 - (number % 7)),
          syncedAt: iso(1),
        },
  stack: null,
  ...more,
});

const issue = (key, projectId = A) => ({
  tracker: "linear",
  host: "linear.app",
  scope: "ENG",
  key,
  projectId,
  url: `https://linear.app/acme/issue/${key}`,
  source: "manual",
  linkedAt: iso(5),
  displayKey: key,
  title: "Cannot sign in",
});

const linked = (number) => ({
  projectId: A,
  repository: "acme/widgets",
  number,
  url: `https://github.com/acme/widgets/pull/${number}`,
});

const settled = (days) => ({ settledOverride: "settled", settledAt: ago(days) });

const events = [];
const add = (...list) => events.push(...list);

add(
  thread("thread:auth", A, "Clean up auth tokens", 3),
  message("thread:auth", "user", "please clean the auth token handling", 3),
  message("thread:auth", "assistant", "I looked at the **auth** token code in `auth.rs`.", 3),
  message("thread:auth", "user", "also the token refresh", 2),

  thread("thread:oauth", A, "Fix oauth redirect", 8, { pinnedAt: ago(1) }),
  message("thread:oauth", "assistant", "The OAuth redirect URL is wrong. Auth then token.", 8),

  thread("thread:rotate", A, "Rotate auth token store", 60, {
    ...settled(40),
    pullRequests: [link(31, "Rotate the token store")],
  }),
  message("thread:rotate", "user", "rotate the token store every week", 60),

  thread("thread:deps", A, "Upgrade dependencies", 1, {
    branch: "deps/upgrade-2026",
    branchPullRequest: linked(12),
    pullRequests: [
      link(12, "Bump serde"),
      link(13, "Bump tokio"),
      link(14, "Bump axum"),
      link(15, "Bump rusqlite"),
      link(16, "Hidden layer", "acme/widgets", { source: "stack-dismissed" }),
      link(17, null),
      link(12, "Same number elsewhere", "other/widgets"),
    ],
  }),
  message("thread:deps", "user", "upgrade everything that is safe", 1),

  thread("thread:issue", A, "Investigate flake", 4, {
    issues: [issue("ENG-42")],
    linkedPullRequest: linked(77),
  }),
  message("thread:issue", "user", "the test is flaky on CI, see ENG-42", 4),

  thread("thread:cjk", B, "日本語の検索テスト", 5),
  message("thread:cjk", "user", "日本語の検索テストを直してください。", 5),
  message("thread:cjk", "assistant", "검색 테스트도 확인했습니다. カタカナの検索も。", 5),

  thread("thread:accent", B, "Réparer la fermeture", 6, { branch: "réparer-fermeture" }),
  message("thread:accent", "user", "La fermeture est fermée; il faut réparer la porte.", 6),
  message("thread:accent", "assistant", "La porte FERMÉE s'ouvre; decompose: fe\u0301rme\u0301e.", 6),

  thread("thread:hook", B, "Webhook intake", 2),
  message("thread:hook", "user", "POST https://talia.example/hooks/task-1/sesame9secret please", 2),
  message("thread:hook", "assistant", "See [the docs](https://docs.example.com/guide) and docs.", 2),
  message("thread:hook", "user", "getUserById returns snake_case_name at 100% ne%le [x] a_b", 2),
  message("thread:hook", "assistant", "don’t use İstanbul or Straße; σοφός ΣΟΦΟΣ 🎉 party", 2),
  message("thread:hook", "user", "trust the rust compiler, commit 1a2b3c4d5e", 2),
  message("thread:hook", "assistant", "partial words: preauth authxx xauth", 2, { streaming: false }),
  message("thread:hook", "user", "still streaming auth token", 1, { streaming: true }),
  message("thread:hook", "system", "system prompt about auth token", 1),

  thread("thread:agent-made", A, "Agent spawned auth helper", 1, { createdBy: "agent" }),
  message("thread:agent-made", "assistant", "auth token work, done by an agent", 1),

  thread("thread:notices", A, "Scheduled auth report", 2),
  message("thread:notices", "user", "auth token nightly report", 2, {
    createdBy: "agent",
    creationSource: "provider",
  }),
  message("thread:notices", "user", "run the auth report", 2, { scheduledTaskId: "task:1" }),

  thread("thread:release", A, "Alpha release notes", 30, {
    opens: {
      openedAt: NOW - 2 * DAY,
      score: 3,
      scoredAt: NOW - DAY,
      picks: [
        { query: "alp", at: NOW - DAY },
        { query: "auth", at: NOW - 3 * DAY },
      ],
    },
  }),
  message("thread:release", "user", "write the release notes; auth changed", 30),

  thread("thread:alphabet", A, "Alphabetize imports", 2, {
    opens: { openedAt: NOW - 20 * DAY, score: 9, picks: [{ query: "alpha", at: NOW - 5 * DAY }] },
  }),

  thread("thread:archived", A, "auth token archived", 1, { archivedAt: ago(1) }),
  message("thread:archived", "user", "auth token archived", 1),
  thread("thread:deleted", A, "auth token deleted", 1, { deletedAt: ago(1) }),
  message("thread:deleted", "user", "auth token deleted", 1),
  thread("thread:subagent", A, "auth token subagent", 1, {
    lineage: { parentThreadId: "thread:auth", relationshipToParent: "subagent", rootThreadId: "thread:auth" },
  }),
  message("thread:subagent", "user", "auth token subagent", 1),
  thread("thread:side", A, "auth token side chat", 1, {
    lineage: { parentThreadId: "thread:auth", relationshipToParent: "fork", rootThreadId: "thread:auth", sideChat: true },
  }),
  message("thread:side", "user", "auth token side chat", 1),
  thread("thread:fork", A, "auth token fork", 1, {
    lineage: { parentThreadId: "thread:auth", relationshipToParent: "fork", rootThreadId: "thread:auth" },
  }),
  message("thread:fork", "user", "auth token fork", 1),
  thread("thread:workflow", A, "auth token workflow step", 1, {
    lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: "thread:workflow", workflowStep: true },
  }),
  message("thread:workflow", "user", "auth token workflow", 1),
  thread("thread:delegated", A, "auth token delegated", 1, {
    delegatedFrom: { environmentId: "environment:other", threadId: "thread:there", title: "There" },
  }),
  message("thread:delegated", "user", "auth token delegated", 1),
  thread("thread:departed", A, "auth token departed", 1, {
    handoff: { handoffId: "handoff:1", state: "departed", environmentId: "environment:other", label: "Other", threadId: "thread:moved" },
  }),
  message("thread:departed", "user", "auth token departed", 1),
  thread("thread:orphan", GONE, "auth token orphan", 1),
  message("thread:orphan", "user", "auth token orphan", 1),
);

// Older settled threads: more titles than a search sends rows for.
for (let n = 0; n < 24; n += 1) {
  const id = `thread:old-${String(n).padStart(2, "0")}`;
  const more = { ...settled(10 + n), ...(n % 9 === 0 ? { pinnedAt: ago(9) } : {}) };
  if (n % 7 === 0) {
    more.opens = {
      openedAt: NOW - n * DAY,
      score: 1 + (n % 3),
      picks: n === 14 ? [{ query: "train", at: NOW - 2 * DAY }] : [],
    };
  }
  add(thread(id, n % 3 === 0 ? B : A, n % 2 === 0 ? `Release train ${n}` : `Old chore ${n}`, 20 + n, more));
  add(message(id, n % 4 === 0 ? "assistant" : "user", `release step ${n} of the train`, 20 + n));
}
// Settled, but not before the cursor.
add(
  thread("thread:settled-new", A, "Release train just settled", 2, settled(1)),
  message("thread:settled-new", "user", "release the newest train", 2),
  thread("thread:settled-elsewhere", B, "Studio cleanup", 50, settled(30)),
  message("thread:settled-elsewhere", "user", "auth token in the studio", 50),
);
// Many messages in one thread, which outweighs a passing mention.
add(thread("thread:chatty", A, "Chatter", 12));
for (let n = 0; n < 6; n += 1) {
  add(message("thread:chatty", n % 2 === 0 ? "user" : "assistant", `lakebed perf note ${n}`, 12));
}
add(
  thread("thread:passing", A, "Passing", 1),
  message("thread:passing", "user", "lakebed, and far later " + "word ".repeat(30) + "perf", 1),
  message("thread:passing", "assistant", "perf of the lakebed", 1),
);

const queries = [
  "auth", "AUTH", "auth token", "token auth", "\"auth token\"", "oauth", "tok", "tokens",
  "rust", "trust", "fermee", "fermée", "FERMÉE", "porte fermee", "日本", "検索", "テスト",
  "日本語の検索", "검색", "getuser", "get user", "snake_case", "snake", "ne%le", "100%", "[x]",
  "a_b", "hooks", "sesame9secret", "docs", "docs.example.com", "guide", "don't", "istanbul",
  "strasse", "straße", "σοφ", "🎉 party", "1a2b3c4", "alp", "alpha", "release", "train",
  "release train", "lakebed perf", "\"lakebed perf\"", "eng-42", "ENG 42", "#12", "12", "77",
  "acme/widgets#13", "https://github.com/acme/widgets/pull/12", "bump", "bump serde",
  "rusqlite", "hidden layer", "deps/upgrade", "talia", "docs chore", "studio", "tokne",
  "relaese", "flaky ci", "clean up", "zzzz", "au", "ab", "%%", "__", "**",
];

const searchRequests = [];
for (const query of queries) searchRequests.push({ query });
for (const query of ["auth", "release", "lakebed perf"]) {
  searchRequests.push({ query, limit: 1 }, { query, limit: 3 });
  searchRequests.push({ query, projectIds: [A] }, { query, projectIds: [B, GONE] });
  searchRequests.push({ query, projectIds: [] });
}
const before = iso(5);
const clientRequests = [];
for (const query of ["auth", "release", "train", "release train", "studio", "chore", "talia", "relaese", "#31", "zzzz"]) {
  clientRequests.push({ query, olderSettledBefore: before });
  clientRequests.push({ query, olderSettledBefore: before, projectIds: [B] });
  clientRequests.push({ query, olderSettledBefore: before, environmentLabel: "Studio Mac" });
  clientRequests.push({ query, olderSettledBefore: before, titlesOnly: true });
}
clientRequests.push({ query: "release", olderSettledBefore: iso(20), limit: 2 });
clientRequests.push({ query: "release", olderSettledBefore: before, projectIds: [] });

const agentRequests = [];
for (const query of queries) agentRequests.push({ query });
for (const query of ["auth", "release", "token", "talia", "bump"]) {
  agentRequests.push({ query, projectId: A }, { query, projectId: B });
  agentRequests.push({ query, limit: 1 }, { query, limit: 3 }, { query, limit: 10, projectId: A });
}

const TABLES = [
  "projection_projects",
  "orchestration_v2_projection_threads",
  "orchestration_v2_projection_messages",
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

const encodeMatches = Schema.encodeSync(Schema.Array(Contracts.OrchestrationThreadSearchMatch));

const program = Effect.gen(function* () {
  yield* TestClock.setTime(NOW);
  const sql = yield* SqlClient.SqlClient;
  const projections = yield* ProjectionStore.ProjectionStoreV2;
  const projects = yield* ProjectStore.ProjectStoreV2;
  const search = yield* ThreadSearch.ThreadSearch;

  yield* projects.apply(project(A, "Talia Server"));
  yield* projects.apply(project(B, "Docs Site"));
  yield* projects.apply(project(GONE, "Gone Talia"));
  yield* projects.apply(projectEvent("project.deleted", GONE, { deletedAt: iso(1) }));
  for (const event of events) yield* projections.apply(event);
  const tables = yield* dump;

  const answer = (request) =>
    ThreadSearch.searchThreadsWithOlderSettledRows({
      request,
      search: search.search,
      searchOlderSettled: search.searchOlderSettled,
      sql,
      // The rows are the shell's to make: only which threads, and their order.
      readThreads: (threadIds) =>
        Effect.succeed(Effect.succeed({ threads: threadIds.map((id) => ({ id })) })),
      latestSequence: Effect.succeed(7),
    }).pipe(
      Effect.map(({ matches, snapshotSequence, threads }) => ({
        matches: encodeMatches(matches),
        ...(threads === undefined
          ? {}
          : { snapshotSequence, threads: threads.map((row) => row.id) }),
      })),
    );

  const client = [];
  for (const request of [...searchRequests, ...clientRequests]) {
    client.push({ request, expected: yield* answer(request) });
  }
  const agent = [];
  for (const request of agentRequests) {
    const { matches } = yield* search.searchThreads(request);
    agent.push({ request, expected: matches });
  }
  return { now: NOW, tables, client, agent };
});

const layer = Layer.mergeAll(
  ThreadSearch.layer,
  ProjectionStore.layer.pipe(Layer.provide(NodeCrypto.layerDigest)),
  ProjectStore.layer,
  TestClock.layer(),
).pipe(Layer.provideMerge(SqlitePersistence.layerMemory));

try {
  write("search.json", await run(program.pipe(Effect.provide(layer))));
} finally {
  cleanUp();
}
