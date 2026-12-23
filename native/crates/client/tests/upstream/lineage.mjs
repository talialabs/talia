// Writes expected/lineage.json: what the redesigned web app's own code makes of a thread's relatives,
// of the run it merges back, and of the words of a status.
// Needs `. scripts/upstream-env.sh`, then `node lineage.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });
const read = (path) => git("show", `${WEB}:${path}`).toString("utf8");

// A function or a constant of a file, from its first line to the brace or bracket that closes it.
const piece = (source, start) => {
  const from = source.indexOf(start);
  if (from < 0) throw new Error(`no ${start}`);
  const rest = source.slice(from);
  const end = rest.match(/\n(\}|\]\);|\);)\n/);
  return rest.slice(0, end.index + end[0].length);
};

const display = read("packages/client-runtime/src/state/subagentDisplay.ts");
const relationships = read("packages/client-runtime/src/state/threadRelationships.ts").replace(
  /import \{[^}]*\} from "@t3tools\/contracts";/,
  "const isOrchestrationV2WorkActive = () => false;\nconst orchestrationV2SubagentDisplayStatus = (it) => it.status;",
);
const workflows = read("packages/client-runtime/src/state/threadWorkflows.ts");
const control = read("apps/web/src/components/chat/ThreadRelationshipsControl.tsx");
const icon = read("apps/web/src/components/chat/ThreadRelationshipIcon.tsx");
const words = [
  "const msg = (it) => (typeof it === 'string' ? it : (parts) => parts[0]);",
  "const mSource = (it) => it;",
  "export " + piece(control, "function relationshipLabel("),
  "export " + piece(control, "function relationshipHint("),
  piece(icon, "export function threadRelationshipStatusLabel("),
  piece(display, "export function formatSubagentDisplayTitle("),
].join("\n");
const runs = [
  // The three sets of statuses, which end with the last one's bracket.
  piece(workflows, "const ACTIVE_RUN_STATUSES"),
  piece(workflows, "export function resolveActiveThreadRun("),
  piece(workflows, "export function resolveLatestMergeBackRun("),
  piece(workflows, "function resolveThreadProviderSession("),
  piece(workflows, "export function canDetachThreadProviderSession("),
].join("\n");

// [id, parent, relation, created minute, status, activity status, side chat, forked from a run of]
const thread = (id, parent, relation, minute, more = {}) => ({
  id,
  parent,
  relation,
  minute,
  status: "idle",
  activity: null,
  sideChat: false,
  forkedFrom: null,
  ...more,
});
const transfer = (type, source, target, status) => ({ type, source, target, status });
const LIST = [
  thread("root", null, null, 1, { status: "completed" }),
  thread("old-fork", "root", "fork", 2, { forkedFrom: "root" }),
  thread("new-fork", "root", "fork", 5, { status: "completed", activity: "running" }),
  thread("twin-b", "root", "fork", 3, { status: "failed" }),
  thread("twin-a", "root", "fork", 3),
  thread("agent", "root", "subagent", 4, { status: "running" }),
  thread("side", "root", "fork", 6, { sideChat: true }),
  thread("grandchild", "old-fork", "fork", 7, { forkedFrom: "old-fork" }),
  thread("moved", "root", "fork", 8, { forkedFrom: "new-fork" }),
  thread("orphan", "gone", "fork", 9),
  thread("other", null, null, 10),
];
const TRANSFERS = [
  [],
  [transfer("fork", "root", "old-fork", "pending")],
  [transfer("merge_back", "old-fork", "root", "resolved_portable")],
  [transfer("fork", "root", "other", "pending"), transfer("merge_back", "other", "root", "consumed")],
  [transfer("provider_handoff", "root", "root", "pending")],
  [transfer("subagent_spawn", "root", "gone-agent", "consumed")],
  [
    transfer("merge_back", "other", "root", "pending"),
    transfer("merge_back", "other", "root", "failed"),
    transfer("merge_back", "grandchild", "root", "superseded"),
  ],
];
const STATUSES = [
  "preparing", "starting", "running", "in_progress", "pending", "queued", "waiting", "blocked",
  "completed", "failed", "error", "cancelled", "interrupted", "rolled_back", "resolved_native",
  "resolved_portable", "consumed", "superseded", "idle", "anything",
];
const TITLES = [
  "Fix the signal", "Subagent: Fix the signal", "SUBAGENT:   two  words", "subagent:", "",
  "/root/check_the_tests", "Subagent: /root/a/b/read  the__log/", "/root/", "/root/a//b", "/root/___",
  "/other/check_the_tests", "Subagents: no", "線性代數", "/root/über_alles",
];
const RUNS = [
  [],
  [["completed", 1]],
  [["waiting", 1]],
  [["completed", 1], ["running", 2]],
  [["completed", 1], ["queued", 2]],
  [["completed", 1], ["failed", 2]],
  [["completed", 2], ["waiting", 3], ["interrupted", 4]],
  [["running", 1], ["completed", 2]],
  [["completed", 1], ["starting", 2], ["completed", 3]],
  [["preparing", 1]],
];
// Threads of the agent: [id, the app's thread, session]; sessions: [id, status].
const SESSIONS = [
  { agents: [], sessions: [], active: null },
  { agents: [], sessions: [["s1", "ready"]], active: null },
  { agents: [], sessions: [["s1", "ready"], ["s2", "stopped"]], active: null },
  { agents: [], sessions: [["s1", "error"]], active: null },
  { agents: [["p1", "t", "s1"]], sessions: [["s1", "stopped"], ["s2", "ready"]], active: null },
  { agents: [["p1", "t", "s1"], ["p2", "t", "s2"]], sessions: [["s1", "stopped"], ["s2", "ready"]], active: "p2" },
  { agents: [["p1", "x", "s1"]], sessions: [["s1", "stopped"], ["s2", "ready"]], active: "p1" },
  { agents: [["p1", "t", null]], sessions: [["s1", "running"]], active: "p1" },
  { agents: [["p1", "t", "gone"]], sessions: [["s1", "ready"]], active: null },
];

const dir = mkdtempSync(join(tmpdir(), "lineage-"));
try {
  symlinkSync(join(upstream, "packages/client-runtime/node_modules"), join(dir, "node_modules"));
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  writeFileSync(join(dir, "relationships.ts"), relationships);
  writeFileSync(join(dir, "words.ts"), words);
  writeFileSync(join(dir, "runs.ts"), runs);
  const graphs = await import(join(dir, "relationships.ts"));
  const say = await import(join(dir, "words.ts"));
  const flow = await import(join(dir, "runs.ts"));
  const DateTime = await import(join(dir, "node_modules/effect/dist/DateTime.js"));

  const shells = LIST.map((it) => ({
    id: it.id,
    status: it.status,
    activityRunStatus: it.activity,
    createdAt: DateTime.makeUnsafe(it.minute * 60_000),
    forkedFrom: it.forkedFrom === null ? null : { type: "run", threadId: it.forkedFrom },
    lineage: {
      parentThreadId: it.parent,
      relationshipToParent: it.relation,
      sideChat: it.sideChat,
    },
  }));
  const views = [];
  for (const transfers of TRANSFERS) {
    for (const current of LIST.map((it) => it.id)) {
      const own = shells.find((it) => it.id === current);
      const projection = {
        thread: own,
        subagents: [],
        contextTransfers: transfers.map((it) => ({
          type: it.type,
          sourceThreadId: it.source,
          targetThreadId: it.target,
          status: it.status,
        })),
      };
      const graph = graphs.deriveThreadRelationshipGraph({ threads: shells, projection });
      const rows = graphs
        .orderWebThreadLineageRows({
          graph,
          rows: graphs.immediateThreadRelationships(graph, current),
          currentThreadId: current,
          mergeTargetThreadId: graphs.resolveMergeBackTargetThreadId(projection),
        })
        // As `groupBy` of `useThreadLineage`: what is listed apart from the subagents and side chats.
        .filter(({ threadId, edge }) => {
          const parent = graphs.isParentThreadRelationship(edge, current);
          if (!parent && graph.nodes.get(threadId)?.thread?.lineage.sideChat === true) return false;
          return edge.kind !== "subagent" || parent;
        })
        .map(({ threadId, edge }) => ({
          thread: threadId,
          label: say.relationshipLabel(edge, current, (it) => it),
          hint: say.relationshipHint(edge, current, false, (it) => it),
          status: graphs.threadRelationshipRowStatus(graph, { threadId, edge }) ?? "",
        }));
      views.push({ current, transfers, target: graphs.resolveMergeBackTargetThreadId(projection), rows });
    }
  }
  const statuses = STATUSES.map((status) => [status, say.threadRelationshipStatusLabel(status)]);
  const titles = TITLES.map((title) => [title, say.formatSubagentDisplayTitle(title)]);
  const merges = RUNS.map((list) => {
    const projection = { runs: list.map(([status, ordinal]) => ({ id: `r${ordinal}`, status, ordinal })) };
    return { runs: list, run: flow.resolveLatestMergeBackRun(projection)?.id ?? null };
  });
  const detaches = SESSIONS.map((it) => ({
    ...it,
    offered: flow.canDetachThreadProviderSession({
      thread: { id: "t", activeProviderThreadId: it.active },
      runs: [],
      providerThreads: it.agents.map(([id, appThreadId, providerSessionId]) => ({ id, appThreadId, providerSessionId })),
      providerSessions: it.sessions.map(([id, status]) => ({ id, status })),
    }),
  }));
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(
    new URL("expected/lineage.json", import.meta.url),
    `${JSON.stringify({ threads: LIST, views, statuses, titles, merges, detaches }, null, 1)}\n`,
  );
  console.log(`${views.length} views, ${statuses.length} statuses, ${merges.length} merges, ${detaches.length} sessions`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
