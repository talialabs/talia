// Writes expected/inbox.json: the list of threads by what they need, as the `refurnish` fork of the
// web app makes it of made-up threads of two servers: the sections and their order, why a thread is
// lifted and since when, the mark of its row and its second line. Run from the fork's own code at
// the commit below, with the packages of a built copy of it. Needs `. scripts/upstream-env.sh`, then
// `REFURNISH=<its git repository> REFURNISH_BUILT=<the built copy> node inbox.mjs`.
//
// What cannot be imported (hooks and pieces of components) is cut out of its source by name, and a
// change of the source that it does not survive is an error here. Written by hand after it are: the
// order in which `Sidebar.tsx` draws the sections (`sidebarListItemsFresh`), the walk of
// `childThreadInputsAtom` to the threads below one, and that a mark's dot goes before its ring
// (`InboxRowMark`).
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";

const COMMIT = "121103fdb09f1065995f0f7fc9e53e7369c20656";
const REPOSITORY = process.env.REFURNISH ?? join(homedir(), "code/refurnish");
const BUILT = process.env.REFURNISH_BUILT ?? join(homedir(), "code/t3code-wt/refurnish-build");

const git = (...args) => execFileSync("git", ["-C", REPOSITORY, ...args], { maxBuffer: 1 << 29 });
const read = (path) => git("show", `${COMMIT}:${path}`).toString("utf8");
const pick = (source, names) =>
  names
    .map((name) => {
      const found =
        source.match(new RegExp(`^(?:export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m")) ??
        source.match(new RegExp(`^(?:export )?const ${name}\\b[\\s\\S]*?;\\n`, "m"));
      if (!found) throw new Error(`the source has no ${name}`);
      return found[0].replace(/^export /, "");
    })
    .join("\n");
/** The one stretch from `start` up to `end`. */
const cut = (source, start, end) => {
  const from = source.indexOf(start);
  const to = source.indexOf(end, from);
  if (from < 0 || to < 0 || source.indexOf(start, from + 1) >= 0) throw new Error(`the source has no one ${start}`);
  return source.slice(from, to);
};

const web = "apps/web/src/components";
const rowSource = read(`${web}/sidebar/SidebarThreadRow.tsx`);
const program = `
import * as DateTime from "effect/DateTime";
import * as Schema from "effect/Schema";
import { OrchestrationV2ThreadShell } from "@t3tools/contracts";
import { createInboxReturnTracker } from "./src/state/threadInbox.ts";
import { partitionThreadList } from "./src/state/threadList.ts";
import { presentThreadShell, threadFollowsConnection } from "./src/state/models.ts";
import { asksParent, pendingSubagentRequestsByThread } from "./src/state/threadShell.ts";
import { threadGroups } from "./src/state/threadGroups.ts";
import { effectiveSnoozed, threadWokeAt } from "./src/state/threadSettled.ts";
import { sortPinnedThreadsByOrderKey } from "./src/state/threadSort.ts";
import { hasUnseenCompletion, resolveThreadListRowStatus } from "./src/state/threadStatus.ts";
export { createInboxReturnTracker };

// What the picked code calls around it.
let world;
const keyOf = (thread) => thread.environmentId + " " + (thread.threadId ?? thread.id);
const scopeThreadRef = (environmentId, threadId) => ({ environmentId, threadId });
const threadShellKey = keyOf;
const useUiStateStore = () => ({});
const useUnreadExpiredBefore = () => world.expiredBefore;
const useSidebarPinnedGroups = () => ({ pinnedGroupIds: world.pinnedGroups, setPinnedGroupIds: null });
const readChildThreadInputs = (ref) => {
  const seen = new Set([keyOf(ref)]);
  const found = [];
  const pending = [ref];
  for (const parent of pending) {
    for (const thread of world.threads) {
      const { parentThreadId, relationshipToParent, sideChat } = thread.lineage;
      if (thread.environmentId !== parent.environmentId || parentThreadId !== parent.threadId) continue;
      if (relationshipToParent !== "subagent" && sideChat !== true) continue;
      if (seen.has(keyOf(thread))) continue;
      seen.add(keyOf(thread));
      pending.push(scopeThreadRef(thread.environmentId, thread.id));
      if (asksParent(thread.source)) found.push(thread);
    }
  }
  return found;
};
const useChildThreadInputs = (ref) => (ref === null ? [] : readChildThreadInputs(ref));
const useQuietThreadProjection = () => ({ projection: world.asked });
const pendingAskText = (asked) => asked;
const parseTimestampDate = (value) => {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? null : date;
};
const n = Symbol("n");
const fill = (strings, values) => strings.reduce((all, part, at) => all + String(values[at - 1]) + part);
const part = (strings, ...values) => (count) => fill(strings, values.map((one) => (one === n ? count : one)));
const plural = ({ count }, { one, other }) => (count === 1 ? one : other)(count);
const gt = (first, ...values) => (Array.isArray(first) ? fill(first, values) : gt);

${pick(read(`${web}/sidebar/unreadExpiry.ts`), [
  "STORAGE_KEY",
  "UNREAD_EXPIRY_GAP_MS",
  "ACTIVITY_WRITE_INTERVAL_MS",
  "readStored",
  "writeStored",
  "current",
  "noteUnreadExpiryActivity",
  "isMarkedUnread",
  "isListedUnread",
])}
let state = null;
const listeners = new Set();
${pick(read(`${web}/Sidebar.logic.ts`), [
  "listsOwnSidebarRow",
  "resolveSidebarLift",
  "sortSidebarRowsByActivity",
  "arrangeSidebarGroups",
  "initialPinnedGroupIds",
  "sortSidebarNeeds",
  "resolveThreadLastVisitedAt",
])}
${pick(read(`${web}/Sidebar.tsx`), ["newestChildAskAt", "useSidebarInbox"])}
${pick(read(`${web}/sidebar/useThreadAsk.ts`), ["ASK_LINE_MAX_LENGTH", "firstTextLine", "useThreadAsk"])}
${pick(rowSource, [
  "resolveThreadStatusPresentation",
  "resolveSidebarThreadStatus",
  "INBOX_ATTENTION_STATUSES",
  "resolveInboxReason",
  "latestReplyLine",
])}

const decode = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationV2ThreadShell));
const present = (servers) =>
  Object.entries(servers).flatMap(([server, { phase, threads }]) => {
    const decoded = threads.map((one) => decode(one));
    const asked = pendingSubagentRequestsByThread(decoded);
    return decoded.map((one) => {
      const request = asked.get(one.id) ?? null;
      const thread = presentThreadShell(server, one, request === "user_only_input" ? "user_input" : request);
      return phase !== null && threadFollowsConnection(thread) ? { ...thread, connectionPhase: phase } : thread;
    });
  });

/** One row, with the words of a request known or not. */
const rowOf = (thread, now, pendingSync, asked) => {
  world.asked = asked;
  const props = { project: null, projectDisplayName: "The project", wokeAt: threadWokeAt(thread, { now }) };
  const lastVisitedAt = resolveThreadLastVisitedAt(thread.lastVisitedAt, undefined);
  const { isUnread, status, isWoke, topStatus } = resolveSidebarThreadStatus(thread, lastVisitedAt, props.wokeAt, gt);
  const unreadExpiredBefore = useUnreadExpiredBefore();
  ${cut(rowSource, "const listedUnread =", "const branchMismatch")}
  const threadRef = scopeThreadRef(thread.environmentId, thread.id);
  const inboxStyle = true;
  const leaseLiveStatus = true;
  ${cut(rowSource, "const ask = useThreadAsk(", "const rowSurfaceClassName")}
  ${cut(rowSource, 'const planReady =\n      status === "ready"', "const inboxTitle =")}
  ${cut(rowSource, "const disconnected =", "const stillSince =")}
  ${cut(rowSource, "const projectLine =", "const machineLabel =")}
  const activity = ${cut(rowSource, "activity={\n                  pendingSync", "label={topStatus?.label}")
    .replace("activity={", "(")
    .replace(/}\s*$/, ")")};
  return { mark: kind === "quiet" ? activity : kind, line: detail };
};

export const list = ({ servers, mode, pinnedGroups, expiredBefore, at }, tracker) => {
  const now = new Date(at).toISOString();
  const threads = present(servers);
  world = { threads, pinnedGroups, expiredBefore, asked: null };
  const folders = mode === "folders";
  const working = mode === "working";
  const observed = tracker.observe(working ? threads : null);
  const partition = partitionThreadList({
    threads,
    now,
    scopedProjectKeys: null,
    workingShelfEnabled: working,
    sortActiveBySend: folders,
    isWorking: observed.isWorking,
    inboxReturnAt: observed.returnedAt,
  });
  const inbox = useSidebarInbox({
    threads,
    pinnedThreads: partition.pinnedThreads,
    activeThreads: partition.activeThreads,
    listsGroups: !folders,
    now,
  });
  const keys = (list) => list.map(keyOf);
  const own = (list) => keys(list.filter(listsOwnSidebarRow));
  const grouped = (list) => list.map(({ group, members }) => ({ name: group.name, rows: keys(members) }));
  const sections = [
    { kind: "Pinned", groups: grouped(inbox.pinnedGroups), rows: keys(inbox.pinnedThreads) },
    ...grouped(inbox.groups).map((one) => ({ kind: "Group", groups: [one], rows: [] })),
    { kind: "NeedsYou", groups: [], rows: keys(inbox.needsThreads) },
    { kind: folders ? "Folders" : "Idle", groups: [], rows: keys(inbox.activeThreads) },
    { kind: "Working", groups: [], rows: own(partition.workingThreads) },
    { kind: "Snoozed", groups: [], rows: own(partition.snoozedThreads) },
    { kind: "Settled", groups: [], rows: own(partition.settledThreads) },
  ].filter(({ groups, rows }) => groups.length + rows.length > 0);
  const rows = {};
  for (const thread of partition.visibleThreads) {
    const lift = resolveSidebarLift(thread, {
      lastVisitedAt: resolveThreadLastVisitedAt(thread.lastVisitedAt, undefined),
      now,
      childAskedAt: thread.pendingSubagentRequest == null ? undefined : newestChildAskAt(thread),
      unreadExpiredBefore: expiredBefore,
    });
    const pending = servers[thread.environmentId].pending.includes(thread.id);
    const bare = rowOf(thread, now, pending, null);
    rows[keyOf(thread)] = [
      lift === null ? null : [lift.lift, lift.at],
      bare.mark,
      bare.line,
      rowOf(thread, now, pending, "The words").line,
    ];
  }
  return { sections, rows, firstPinned: initialPinnedGroupIds(partition.visibleThreads, now) };
};

export const line = firstTextLine;

/** What is kept after the app is used at each of these times. */
export const used = (times) => {
  const kept = new Map();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: { getItem: (key) => kept.get(key) ?? null, setItem: (key, value) => kept.set(key, value) },
  });
  const real = Date.now;
  state = null;
  try {
    return times.map((at) => {
      Date.now = () => at;
      noteUnreadExpiryActivity(at);
      return { at, ...JSON.parse(kept.get(STORAGE_KEY)) };
    });
  } finally {
    Date.now = real;
  }
};
`;

const NOW = Date.parse("2026-12-23T12:00:00.000Z");
/** Minutes and seconds before the start of the stories. */
const ago = (minutes, ms = 0) => new Date(NOW - minutes * 60_000 + ms).toISOString();
/** Seconds after it. */
const at = (seconds) => new Date(NOW + seconds * 1000).toISOString();

const base = {
  projectId: "p",
  createdBy: "user",
  creationSource: "web",
  status: "completed",
  providerInstanceId: "claudeAgent",
  modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: "root" },
  forkedFrom: null,
  activeProviderThreadId: null,
  latestRunId: "r",
  activeRunId: null,
  latestRunRequestedAt: ago(100),
  latestRunStartedAt: ago(99),
  latestRunCompletedAt: ago(90),
  pendingRuntimeRequest: null,
  latestVisibleMessage: null,
  latestUserMessageAt: ago(100),
  hasActionableProposedPlan: false,
  itemCount: 1,
  visibleItemCount: 1,
  settledOverride: null,
  settledAt: null,
  createdAt: ago(200),
  updatedAt: ago(90),
  lastVisitedAt: ago(1),
  archivedAt: null,
  deletedAt: null,
};
const thread = (id, ...rest) => Object.assign({ id, title: id }, ...rest);
const request = (kind, asked, rest = {}) => ({
  pendingRuntimeRequest: { id: "q", kind, createdAt: asked, responseCapability: { type: "live" }, ...rest },
});
const runs = (asked = ago(20)) => ({
  status: "running",
  activeRunId: "r",
  latestRunRequestedAt: asked,
  latestRunStartedAt: asked,
  latestRunCompletedAt: null,
  latestUserMessageAt: asked,
  latestUserAuthoredMessageAt: asked,
});
const done = (ended, rest = {}) => ({ latestRunCompletedAt: ended, updatedAt: ended, ...rest });
const failed = (ended, rest = {}) => done(ended, { status: "failed", lastError: "## It **broke** in `main`\nmore", ...rest });
const tasks = (...list) => ({
  pendingBackgroundTasks: list.map((one, index) => ({ taskId: `t${index}`, ...one })),
});
const step = (asked, rest = {}) => ({ kind: "command", awaited: true, needsUserAction: true, needsUserActionAt: asked, ...rest });
const below = (parent, rest = {}) => ({
  lineage: { parentThreadId: parent, relationshipToParent: "subagent", rootThreadId: parent },
  creationSource: "mcp",
  ...rest,
});
const aside = (parent) => ({
  lineage: { parentThreadId: parent, relationshipToParent: null, rootThreadId: parent, sideChat: true },
});
const unseen = { lastVisitedAt: ago(95) };
const group = (id, name = id) => ({ group: { id, name } });
const pinned = (key) => ({ pinnedAt: ago(50), ...(key === undefined ? {} : { pinOrderKey: key }) });
const snoozed = (until, since = ago(60)) => ({ snoozedUntil: until, snoozedAt: since });
const settled = (when) => ({ settledOverride: "settled", settledAt: when });

// Every state there is, one thread each.
const states = () => [
  thread("read"),
  thread("unread", done(ago(40)), unseen),
  thread("unread-newer", done(ago(30)), unseen),
  thread("by-hand", done(ago(45)), { lastVisitedAt: ago(45, -1) }),
  thread("never-visited", done(ago(44)), { lastVisitedAt: null }),
  thread("quiet-check", done(ago(43)), unseen, { latestRunQuiet: true }),
  thread("stopped", done(ago(42), { status: "interrupted" }), unseen),
  thread("no-run", { latestRunId: null, latestRunRequestedAt: null, latestRunStartedAt: null, latestRunCompletedAt: null, latestUserMessageAt: null }),
  thread("unsettled", { settledOverride: "active", unsettledAt: ago(12) }),
  thread("settled-by-date-only", done(ago(88)), { settledAt: ago(12) }),
  ...["command", "file-change", "file-read", "permission", "mcp-elicitation", "dynamic_tool_call"].map((kind, index) =>
    thread(`asks-${kind}`, runs(), request(kind, ago(19 - index)))),
  thread("question", runs(), request("user_input", ago(12))),
  thread("question-over", done(ago(13)), request("user_input", ago(14))),
  thread("question-with-plan", runs(), request("user_input", ago(11)), { hasActionableProposedPlan: true }),
  thread("sign-in", runs(), request("auth_refresh", ago(10))),
  thread("step", done(ago(9)), tasks(step(ago(8), { description: "  Turn the key  " }))),
  thread("step-unnamed", done(ago(9)), tasks(step(ago(7)))),
  thread("step-and-question", runs(), request("user_input", ago(6)), tasks(step(ago(5)))),
  thread("one-guest", { pendingGuestMessageCount: 1 }),
  thread("guests", done(ago(70)), { pendingGuestMessageCount: 3 }),
  thread("guest-while-working", runs(ago(26)), { pendingGuestMessageCount: 1 }),
  thread("failed", failed(ago(35)), unseen),
  thread("failed-wordless", failed(ago(34), { lastError: "``` \n```" }), unseen),
  thread("failed-seen", failed(ago(33)), { lastVisitedAt: ago(33) }),
  thread("failed-without-a-run", failed(ago(32)), {
    latestRunId: null,
    latestRunRequestedAt: null,
    latestRunStartedAt: null,
    latestRunCompletedAt: null,
  }),
  thread("limited", failed(ago(31), { lastErrorClass: "usage_limit" })),
  thread("plan", done(ago(29)), { interactionMode: "plan", hasActionableProposedPlan: true }),
  thread("plan-left", done(ago(28)), { hasActionableProposedPlan: true }),
  thread("plan-left-unread", done(ago(27)), unseen, { hasActionableProposedPlan: true }),
  thread("working", runs()),
  thread("working-newer", runs(ago(15))),
  thread("working-an-agent-wrote", runs(ago(14)), { latestUserAuthoredMessageAt: ago(80) }),
  thread("working-on-a-goal", runs(ago(18)), { goal: { objective: "ship", status: "active" } }),
  thread("starting", runs(ago(17)), { status: "preparing" }),
  thread("blocked", runs(ago(16)), { blockedOnThreadWait: true }),
  thread("waits-for-a-task", done(ago(21)), tasks({ kind: "command", awaited: true, description: "The build" })),
  thread("waits-for-a-subagent", done(ago(22)), tasks({ kind: "subagent" })),
  thread("left-running", done(ago(23)), tasks({ kind: "command", description: "A server" })),
  thread("asleep", snoozed(at(7200))),
  thread("asleep-sooner", snoozed(at(3600))),
  thread("asleep-and-settled", snoozed(at(5400)), settled(ago(61))),
  thread("asleep-asked-before", runs(), request("user_input", ago(65)), snoozed(at(9000))),
  thread("raised", runs(), request("user_input", ago(4)), snoozed(at(9000))),
  thread("raised-by-failing", failed(ago(3, 5)), snoozed(at(9000)), { lastVisitedAt: ago(50) }),
  thread("raised-and-seen", failed(ago(3)), snoozed(at(9000))),
  thread("woke", snoozed(ago(24)), { lastVisitedAt: ago(70) }),
  thread("woke-seen", snoozed(ago(24)), { lastVisitedAt: ago(2) }),
  thread("woke-working", runs(ago(13)), snoozed(ago(25)), { lastVisitedAt: ago(70) }),
  thread("woke-waiting", done(ago(75)), tasks({ kind: "command", awaited: true, description: "The tests" }), snoozed(ago(25)), { lastVisitedAt: ago(70) }),
  thread("settled", settled(ago(80))),
  thread("settled-newer", settled(ago(70))),
  thread("settled-unread", done(ago(40)), unseen, settled(ago(39))),
  thread("settled-undated", { settledOverride: "settled" }, done(ago(75))),
  thread("pinned-b", pinned("b")),
  thread("pinned-a-asks", pinned("a"), runs(), request("command", ago(2))),
  thread("pinned-working", pinned("c"), runs()),
  thread("pinned-loose", pinned()),
  thread("pinned-loose-newer", pinned(), { createdAt: ago(150) }),
  thread("archived", { archivedAt: ago(5) }),
  // Asked by what is below it.
  thread("parent", runs()),
  thread("child-early", below("parent"), runs(), request("command", ago(18)), { title: "Look it up" }),
  thread("child-late", below("parent"), runs(), request("user_input", ago(9)), { title: "Ask about it" }),
  thread("parent-of-aside"),
  thread("aside", aside("parent-of-aside"), request("user_input", ago(8)), { title: "On the side" }),
  thread("parent-of-step"),
  thread("child-step", below("parent-of-step"), tasks(step(ago(8)))),
  thread("both-ask", runs(), request("command", ago(20))),
  thread("child-too", below("both-ask"), runs(), request("command", ago(1))),
  thread("parent-that-can-answer", runs(ago(19))),
  thread("child-asks-it", below("parent-that-can-answer"), runs(), request("user_input", ago(10))),
  thread("grandparent", runs()),
  thread("middle", below("grandparent"), runs()),
  thread("deep", below("middle"), runs(), request("permission", ago(3)), { title: "Deep down" }),
  // Handed over by another machine: a row only while it asks.
  thread("delegated", { delegatedFrom: { environmentId: "env-z", threadId: "far", title: "Far" } }, runs()),
  thread("delegated-asks", { delegatedFrom: { environmentId: "env-z", threadId: "far", title: "Far" } }, runs(), request("command", ago(17))),
];

// Groups of both servers.
const groupsOf = (server) =>
  server === "env-a"
    ? [
        thread("g10-old", group("ten", "Batch 10"), done(ago(60))),
        thread("g10-works", group("ten", "Batch 10"), runs()),
        thread("g2-asks", group("two", "batch 2"), runs(), request("command", ago(7))),
        thread("g2-pinned", group("two", "batch 2"), pinned("m")),
        thread("g2-unread", group("two", "batch 2"), done(ago(4)), unseen),
        thread("g2-asleep", group("two", "batch 2"), snoozed(at(900000))),
        thread("held-1", group("held", "Zebra"), pinned("d")),
        thread("held-2", group("held", "Zebra"), pinned("c")),
        thread("held-3", group("both", "Alpha"), pinned("k")),
        thread("done-1", group("held", "Zebra"), settled(ago(10))),
        thread("done-2", settled(ago(11))),
        thread("single", done(ago(50))),
        thread("single-asleep", snoozed(at(800000))),
        thread("single-pinned", pinned("e")),
      ]
    : [
        thread("g10-old", group("ten", "Batch 10"), done(ago(59))),
        thread("g2-asks", group("two", "batch 2"), request("user_input", ago(6))),
        thread("g2-failed", group("two", "batch 2"), failed(ago(65)), unseen),
        thread("g2-pinned", group("two", "batch 2"), pinned("b")),
        thread("held-3", group("both", "Alpha"), pinned("j")),
        thread("twin", group("twin-b", "Same"), done(ago(5))),
        thread("twin-too", group("twin-a", "Same"), done(ago(6))),
        thread("single", done(ago(49))),
      ];

let seed = 11;
const random = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const chance = (share) => random() < share;
const one = (...values) => values[Math.floor(random() * values.length)];
const some = () => new Date(NOW - Math.floor(random() * 6_000_000)).toISOString();
const soon = () => new Date(NOW + Math.floor((random() - 0.3) * 6_000_000)).toISOString();
const mixed = (server, count) => {
  const ids = Array.from({ length: count }, (_, index) => `${server === "env-a" ? "x" : "y"}${String(index).padStart(2, "0")}`);
  return ids.map((id, index) => {
    const state = one("ended", "ended", "running", "failed", "other");
    const kind = one("command", "user_input", "permission", "auth_refresh", "file-change");
    const roll = random();
    return thread(
      id,
      state === "running" ? runs(some()) : state === "failed" ? failed(some()) : done(some()),
      state === "other" ? { status: one("interrupted", "cancelled", "completed") } : {},
      { createdAt: some(), latestUserMessageAt: some(), lastVisitedAt: chance(0.8) ? some() : null },
      chance(0.2) ? { unsettledAt: some(), settledOverride: "active" } : {},
      chance(0.3) ? request(kind, some()) : {},
      chance(0.15) ? tasks({ kind: one("command", "subagent"), ...(chance(0.6) ? { awaited: true } : {}), ...(chance(0.4) ? step(some()) : {}), ...(chance(0.5) ? { description: `Task ${id}` } : {}) }) : {},
      chance(0.1) ? { pendingGuestMessageCount: one(1, 2) } : {},
      chance(0.15) ? { interactionMode: "plan" } : {},
      chance(0.15) ? { hasActionableProposedPlan: true } : {},
      chance(0.1) ? { blockedOnThreadWait: true } : {},
      chance(0.1) ? { lastErrorClass: "usage_limit" } : {},
      chance(0.2) ? snoozed(soon(), some()) : {},
      chance(0.1) ? settled(some()) : {},
      chance(0.2) ? pinned(chance(0.7) ? `k${id}` : undefined) : {},
      chance(0.3) ? group(one("g1", "g2", "g3"), "A group") : {},
      index > 0 && roll < 0.25 ? below(ids[Math.floor(random() * index)]) : {},
      index > 0 && roll > 0.93 ? aside(ids[Math.floor(random() * index)]) : {},
    );
  });
};

const server = (threads, phase = null, pending = []) => ({ phase, pending, threads });
const both = (of) => ({ "env-a": server(of("env-a")), "env-b": server(of("env-b")) });
const ways = ["working", "mixed", "folders"];
const story = (name, mode, servers, rest = {}) => ({
  name,
  mode,
  pinnedGroups: [],
  expiredBefore: 0,
  steps: [{ at: 0, servers }],
  ...rest,
});
const stories = () => [
  ...ways.map((mode) => story(`every state, ${mode}`, mode, { "env-a": server(states()) })),
  // The same on a second server, which cannot be reached.
  ...["connecting", "reconnecting", "offline"].map((phase) =>
    story(`a server that is ${phase}`, "working", {
      "env-a": server(states().filter(({ id }) => /^(working|unread|woke)/.test(id))),
      "env-b": server(states(), phase),
    })),
  story("a change that waits for its server", "working", {
    "env-a": server(states(), null, ["working", "unread", "asks-command", "failed", "read"]),
  }),
  story("after six hours away", "working", { "env-a": server(states()) }, { expiredBefore: NOW - 35 * 60_000 }),
  ...ways.map((mode) => story(`groups, ${mode}`, mode, both(groupsOf), { pinnedGroups: ["two", "held", "gone"] })),
  story("groups, none pinned", "working", both(groupsOf)),
  story("nothing", "working", both(() => [])),
  ...ways.flatMap((mode) =>
    [0, 1, 2].map((index) =>
      story(`mixed ${index}, ${mode}`, mode, both((name) => mixed(name, 28)), {
        pinnedGroups: index === 0 ? [] : ["g3", "g1"],
        expiredBefore: index === 2 ? NOW - 3_000_000 : 0,
      }))),
  // The two seconds a thread that stopped stays where it was.
  story("one that stops", "working", null, {
    steps: [
      { at: 0, servers: { "env-a": server([thread("stops", runs()), thread("goes-on", runs()), thread("asks", runs()), thread("fails", runs()), thread("grouped", group("g"), runs())]) } },
      {
        at: 10,
        servers: {
          "env-a": server([
            thread("stops", runs(), done(at(10), { status: "completed", activeRunId: null })),
            thread("goes-on", runs(), done(at(10), { status: "completed", activeRunId: null })),
            thread("asks", runs(), request("command", at(10))),
            thread("fails", runs(), failed(at(10), { activeRunId: null })),
            thread("grouped", group("g"), runs(), done(at(10), { status: "completed", activeRunId: null })),
          ]),
        },
      },
      {
        at: 11,
        servers: {
          "env-a": server([
            thread("stops", runs(), done(at(10), { status: "completed", activeRunId: null })),
            thread("goes-on", runs(at(11))),
            thread("asks", runs()),
            thread("fails", runs(), failed(at(10), { activeRunId: null }), { lastVisitedAt: at(11) }),
            thread("grouped", group("g"), runs(), done(at(10), { status: "completed", activeRunId: null })),
          ]),
        },
      },
      { at: 11.999 },
      { at: 12 },
    ],
  }),
];

const dir = mkdtempSync(join(tmpdir(), "refurnish-"));
try {
  execFileSync("tar", ["-x", "-C", dir], { input: git("archive", COMMIT, "packages") });
  mkdirSync(join(dir, "node_modules/@t3tools"), { recursive: true });
  for (const name of readdirSync(join(dir, "packages"))) {
    symlinkSync(join(dir, "packages", name), join(dir, "node_modules/@t3tools", name));
    const installed = join(BUILT, "packages", name, "node_modules");
    if (!existsSync(installed)) continue;
    mkdirSync(join(dir, "packages", name, "node_modules"));
    for (const dependency of readdirSync(installed)) {
      if (dependency === "@t3tools") continue;
      symlinkSync(join(installed, dependency), join(dir, "packages", name, "node_modules", dependency));
    }
  }
  const state = join(dir, "packages/client-runtime/src/state/threadShell.ts");
  writeFileSync(state, `${read("packages/client-runtime/src/state/threadShell.ts")}\nexport { asksParent };\n`);
  const file = join(dir, "packages/client-runtime/program.ts");
  writeFileSync(file, program);
  const { createInboxReturnTracker, list, line, used } = await import(file);

  const run = ({ steps, ...rest }) => {
    let clock = NOW;
    let timer = null;
    const real = { now: Date.now, set: globalThis.setTimeout, clear: globalThis.clearTimeout };
    Date.now = () => clock;
    globalThis.setTimeout = (task, delay) => (timer = { task, at: clock + delay });
    globalThis.clearTimeout = (one) => {
      if (one === timer) timer = null;
    };
    try {
      const tracker = createInboxReturnTracker();
      let servers = {};
      return steps.map((step) => {
        const until = NOW + step.at * 1000;
        while (timer !== null && timer.at <= until) {
          const due = timer;
          timer = null;
          clock = due.at;
          due.task();
        }
        clock = until;
        servers = step.servers ?? servers;
        const whole = Object.fromEntries(
          Object.entries(servers).map(([name, one]) => [
            name,
            { ...one, threads: one.threads.map((thread) => ({ ...base, ...thread })) },
          ]),
        );
        return { at: until, servers: step.servers ?? null, ...list({ ...rest, servers: whole, at: until }, tracker) };
      });
    } finally {
      Date.now = real.now;
      globalThis.setTimeout = real.set;
      globalThis.clearTimeout = real.clear;
    }
  };

  const HOUR = 3_600_000;
  const lines = [
    "", "\n\n", "plain", "  ## A **bold** `name`\nsecond", "```sh\ncargo test\n```", "- > * | + item", "**\n`x`", "---\n# After a rule",
    "\u00a0\ufeffspaces \t", "a".repeat(200), `${"é".repeat(159)}😀tail`.replace("😀", "zz"), "keeps ``` inside", "   ```\nafter an indented fence", "\r\ncarriage\r\nreturn",
  ];
  const answers = {
    base,
    stories: stories().map(({ steps, ...rest }) => ({ ...rest, steps: run({ steps, ...rest }) })),
    lines: lines.map((text) => [text, line(text)]),
    used: used([0, 30_000, 59_999, 60_000, HOUR, 7 * HOUR - 1, 13 * HOUR - 1, 13 * HOUR + 5, 20 * HOUR].map((after) => NOW + after)),
  };
  // One line for each thread and each step's answer.
  const text = JSON.stringify(answers).replace(/\{"id":/g, '\n{"id":').replace(/,"(sections|rows|firstPinned|servers|name|lines|used)":/g, ',\n"$1":');
  JSON.parse(text);
  writeFileSync(new URL("expected/inbox.json", import.meta.url), `${text}\n`);
  for (const { name, steps } of answers.stories) {
    for (const { sections } of steps) {
      console.log(name, sections.map(({ kind, groups, rows }) => `${kind} ${groups.reduce((sum, one) => sum + one.rows.length, rows.length)}`).join(", "));
    }
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
