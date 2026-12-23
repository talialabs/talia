// Writes expected/glance.json: what a row of the web app's thread list says of made-up threads (the
// word in its corner, what that counts, whether the row steps back and whether it rests on the
// "Working" shelf), run from the web app's own code. Needs `. scripts/upstream-env.sh`, then
// `node glance.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 26,
  });
const pick = (source, names) =>
  names
    .map((name) => {
      const found =
        source.match(new RegExp(`^(?:export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m")) ??
        source.match(new RegExp(`^(?:export )?const ${name}\\b[\\s\\S]*?;\\n(?=\\n|$)`, "m"));
      if (!found) throw new Error(`upstream has no ${name}`);
      return found[0].replace(/^export /, "");
    })
    .join("\n");

const state = "packages/client-runtime/src/state";
const program = `
const DateTime = { formatIso: (at) => at, toEpochMillis: (at) => Date.parse(at) };
const threadPullRequestsOf = () => [];
const isThreadPullRequestDismissed = () => false;
const formatSubagentDisplayTitle = (title) => title;
const parseTimestampDate = (value) => {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? null : date;
};
${pick(read("packages/shared/src/orchestrationV2PendingBackgroundWork.ts"), [
  "backgroundWorkHoldsCompletion",
  "backgroundWorkNeedsUserAction",
  "backgroundWorkKindHoldsCompletion",
])}
${pick(read(`${state}/models.ts`), [
  "iso",
  "nullableIso",
  "terminalRunStatus",
  "shellRuntime",
  "presentThreadShell",
  "threadRuntimeIsActive",
  "threadRunStatusIsActive",
  "threadFollowsConnection",
  "resolveThreadConnectionStatus",
  "resolveThreadWorkingStartedAt",
])}
${pick(read(`${state}/threadSettled.ts`), [
  "hasUnseenRunFailure",
  "pendingQuestionAt",
  "threadRaisedHandWhileSnoozed",
  "failureEdgeAt",
  "threadWokeAt",
])}
${pick(read(`${state}/threadStatus.ts`), [
  "hasUnseenCompletion",
  "waitsOnlyOnUserAction",
  "resolveThreadRequest",
  "resolveThreadListStatus",
  "resolveThreadListRowStatus",
  "shouldRecedeThreadListRow",
])}
${pick(read(`${state}/threadInbox.ts`), ["isThreadWorking", "isThreadRunWorking"])}
${pick(read("apps/web/src/components/sidebar/SidebarThreadRow.tsx"), [
  "resolveThreadStatusPresentation",
  "resolveSidebarThreadStatus",
])}

export const row = (raw, request, phase, now) => {
  let thread = presentThreadShell("here", raw, request);
  if (phase !== null && threadFollowsConnection(thread)) thread = { ...thread, connectionPhase: phase };
  const gt = (first) => (Array.isArray(first) ? first.join("") : (strings) => strings.join(""));
  const wokeAt = threadWokeAt(thread, { now });
  const lastVisitedAt = raw.lastVisitedAt ?? undefined;
  const found = resolveSidebarThreadStatus(thread, lastVisitedAt, wokeAt, gt);
  const since =
    found.status === "preparing" || found.status === "working"
      ? resolveThreadWorkingStartedAt(thread)
      : found.status === "waiting"
        ? (thread.latestRun?.completedAt ?? null)
        : null;
  return {
    word: found.topStatus?.label ?? null,
    since: found.topStatus === null ? null : since,
    atWork: isThreadWorking(thread),
    recedes: shouldRecedeThreadListRow({
      status: found.status,
      isUnread: found.isUnread,
      isWoke: found.isWoke,
      isActive: false,
      isSelected: false,
    }),
  };
};
`;

const NOW = "2026-03-01T10:30:00.000Z";
const T = (minute) => `2026-03-01T10:${String(minute).padStart(2, "0")}:00.000Z`;

let seed = 7;
const random = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const one = (...values) => values[Math.floor(random() * values.length)];
const chance = (share) => random() < share;

const running = {
  status: "running",
  latestRunId: "r1",
  activeRunId: "r1",
  latestRunRequestedAt: T(1),
  latestRunStartedAt: T(2),
  latestRunCompletedAt: null,
};
const ended = (status, extra = {}) => ({
  status,
  latestRunId: "r1",
  activeRunId: null,
  latestRunRequestedAt: T(1),
  latestRunStartedAt: T(2),
  latestRunCompletedAt: T(10),
  ...extra,
});
const ask = (kind) => ({ id: "q1", kind, createdAt: T(5) });
const task = (kind, extra = {}) => ({ taskId: "t1", kind, ...extra });

// Each word of the list, one thread that gets it.
const named = {
  working: running,
  goal: { ...running, goal: { objective: "ship", status: "active" } },
  "goal that is paused": { ...running, goal: { objective: "ship", status: "paused" } },
  "setting up": { status: "preparing", latestRunId: "r1", activeRunId: "r1", latestRunRequestedAt: T(1) },
  queued: { status: "queued", latestRunId: "r1", activeRunId: null, latestRunRequestedAt: T(1) },
  "an activity of its own": { ...ended("completed"), activityRunStatus: "running", activityRunStartedAt: T(20) },
  "an activity with no start": { ...running, activityRunStartedAt: null },
  approval: { ...running, pendingRuntimeRequest: ask("command") },
  input: { ...running, pendingRuntimeRequest: ask("user_input") },
  "an expired login": { ...running, pendingRuntimeRequest: ask("auth_refresh") },
  "needs you": {
    ...ended("completed"),
    pendingBackgroundTasks: [task("command", { awaited: true, needsUserAction: true, needsUserActionAt: T(9) })],
  },
  "guest request": { ...running, pendingGuestMessageCount: 1 },
  "blocked on a wait": { ...running, blockedOnThreadWait: true },
  "monitoring in the background": {
    ...ended("completed"),
    pendingBackgroundTasks: [task("monitor", { awaited: true })],
  },
  "a command left running": { ...ended("completed"), pendingBackgroundTasks: [task("command")] },
  "subagents running": { ...ended("completed"), pendingBackgroundTasks: [task("subagent")] },
  "usage limit": { ...ended("failed"), lastError: "limit", lastErrorClass: "usage_limit" },
  failed: { ...ended("failed"), lastError: "boom", lastErrorClass: "provider_error" },
  "failed and seen": { ...ended("failed"), lastVisitedAt: T(20) },
  "failed and seen before": { ...ended("failed"), lastVisitedAt: T(3) },
  done: { ...ended("completed"), lastVisitedAt: T(3) },
  "done and seen": { ...ended("completed"), lastVisitedAt: T(20) },
  "done and never seen": ended("completed"),
  "a quiet check": { ...ended("completed"), latestRunQuiet: true, lastVisitedAt: T(3) },
  interrupted: { ...ended("interrupted"), lastVisitedAt: T(3) },
  "woke from snooze": { ...ended("completed"), snoozedUntil: T(20), snoozedAt: T(12), lastVisitedAt: T(12) },
  "woke and seen": { ...ended("completed"), snoozedUntil: T(20), snoozedAt: T(12), lastVisitedAt: T(25) },
  "never run": { status: "idle", latestRunId: null, activeRunId: null },
  "plan ready": {
    ...ended("completed"),
    interactionMode: "plan",
    hasActionableProposedPlan: true,
    pendingBackgroundTasks: [task("subagent")],
  },
};

const shell = (fields) => ({
  id: "a",
  projectId: "p",
  title: "a",
  status: "idle",
  modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  lineage: { parentThreadId: null, relationshipToParent: null },
  pendingRuntimeRequest: null,
  pendingBackgroundTasks: [],
  hasActionableProposedPlan: false,
  latestRunId: null,
  activeRunId: null,
  latestUserMessageAt: T(1),
  createdAt: T(0),
  updatedAt: T(10),
  archivedAt: null,
  deletedAt: null,
  settledOverride: null,
  settledAt: null,
  snoozedUntil: null,
  snoozedAt: null,
  ...fields,
});

const random_shell = () => {
  const status = one("idle", "queued", "preparing", "starting", "running", "running", "waiting", "completed", "completed", "failed", "interrupted", "cancelled");
  const run = one("r1", "r1", "r1", null);
  const live = ["queued", "preparing", "starting", "running", "waiting"].includes(status);
  const fields = {
    status,
    latestRunId: run,
    activeRunId: live && run !== null ? run : null,
    latestRunRequestedAt: T(1),
    latestRunStartedAt: one(T(2), null),
    latestRunCompletedAt: live ? null : T(10),
  };
  if (chance(0.2)) fields.pendingRuntimeRequest = ask(one("command", "user_input", "file_change", "auth_refresh"));
  if (chance(0.35)) {
    const flags = {};
    if (chance(0.4)) flags.awaited = true;
    if (chance(0.3)) {
      flags.needsUserAction = true;
      flags.needsUserActionAt = T(9);
    }
    fields.pendingBackgroundTasks = [task(one("subagent", "background_task", "command", "monitor"), flags)];
  }
  if (chance(0.15)) fields.pendingGuestMessageCount = 1;
  if (chance(0.15)) fields.blockedOnThreadWait = true;
  if (status === "failed") fields.lastErrorClass = one("usage_limit", "provider_error", null);
  if (chance(0.2)) fields.goal = { objective: "ship", status: one("active", "complete") };
  if (chance(0.5)) fields.lastVisitedAt = one(T(0), T(5), T(15), T(29));
  if (chance(0.15)) fields.latestRunQuiet = true;
  if (chance(0.2)) {
    fields.snoozedUntil = one(T(15), T(25), "2026-03-02T10:00:00.000Z");
    fields.snoozedAt = one(T(3), T(12), null);
  }
  if (chance(0.15)) {
    fields.interactionMode = "plan";
    fields.hasActionableProposedPlan = chance(0.5);
  }
  if (chance(0.15)) {
    fields.activityRunStatus = one(null, "running", "waiting", "queued", "preparing");
    fields.activityRunStartedAt = one(null, T(20));
  }
  return shell(fields);
};

const dir = mkdtempSync(join(tmpdir(), "glance-"));
// expected/pulls.json: which of a thread's pull requests a row names and what its badge says of
// them all, run from `makeThreadPullRequests`. Every host is github.com, so the registry that
// knows the hosts has nothing to say.
async function pulls(dir) {
  const source = read("packages/source-control-core/src/shared/threadPullRequests.ts")
    .replace(/^import [\s\S]*?;\n/gm, "");
  writeFileSync(
    join(dir, "pulls.ts"),
    `const canonicalRepositoryPath = (path) => path;
const visibleThreadPullRequests = (links) => links.filter((l) => l.source !== "stack-dismissed");
${source}`,
  );
  const rules = (await import(join(dir, "pulls.ts"))).makeThreadPullRequests({
    parseChangeRequestUrl: () => null,
    canonicalRepositoryKey: (key) => key,
    findByRepositoryKey: () => undefined,
  });
  let seed = 20261223;
  const next = (n) => {
    seed = (seed * 48271) % 2147483647;
    return seed % n;
  };
  const day = (n) => `2026-12-${String(10 + n).padStart(2, "0")}T10:00:00Z`;
  const cases = [];
  for (let index = 0; index < 300; index += 1) {
    const links = [];
    const count = 1 + next(4);
    for (let number = 1; number <= count; number += 1) {
      const state = ["open", "open", "closed", "merged"][next(4)];
      const stack = next(5) === 0 ? { id: "s", layers: [{ number: 2 }, { number: 1 }] } : null;
      links.push({
        host: "github.com",
        repository: next(10) === 0 ? "keeper/other" : "keeper/lamp",
        number,
        url: `https://github.com/keeper/lamp/pull/${number}`,
        source: next(8) === 0 ? "stack-dismissed" : "agent",
        linkedAt: day(next(12)),
        stack,
        snapshot:
          next(8) === 0
            ? null
            : {
                title: `Number ${number}`,
                state,
                isDraft: next(4) === 0,
                headBranch: `b${next(4)}`,
                baseBranch: next(2) === 0 ? "main" : `b${next(4)}`,
                updatedAt: next(3) === 0 ? null : day(next(12)),
                mergedAt: state === "merged" ? day(next(12)) : null,
                closedAt: state === "closed" ? day(next(12)) : null,
              },
      });
    }
    cases.push({
      links,
      current: rules.resolveThreadCurrentPullRequestLink(links)?.number ?? null,
      badge: rules.resolveThreadPullRequestBadge(links),
    });
  }
  writeFileSync(new URL("expected/pulls.json", import.meta.url), `${JSON.stringify({ cases })}\n`);
  console.log(`${cases.length} cases of pull requests`);
}

/** Which sign stands beside a server's name (`resolveEnvironmentMachineKind`). */
async function machines(dir) {
  const kinds = ["server", "cloud", "linux", "desktop", "laptop", "mac-mini", "mac-studio"];
  writeFileSync(
    join(dir, "machines.ts"),
    `export ${pick(read("packages/contracts/src/server.ts"), ["resolveEnvironmentMachineKind"])}`,
  );
  const rules = await import(join(dir, "machines.ts"));
  const cases = [];
  for (const chosen of [undefined, ...kinds]) {
    for (const said of [undefined, ...kinds]) {
      const platform = said === undefined ? { os: "linux" } : { os: "linux", machine: said };
      const config = {
        environment: { platform },
        settings: chosen === undefined ? {} : { environmentIcon: chosen },
      };
      cases.push({ config, kind: rules.resolveEnvironmentMachineKind(config) });
    }
  }
  writeFileSync(new URL("expected/machines.json", import.meta.url), `${JSON.stringify({ cases })}\n`);
  console.log(`${cases.length} cases of machines`);
}

try {
  writeFileSync(join(dir, "upstream.ts"), program);
  const upstream = await import(join(dir, "upstream.ts"));
  const cases = [];
  const add = (name, raw, below, phase) =>
    cases.push({ name, thread: raw, below, phase, ...upstream.row(raw, below, phase, NOW) });
  for (const [name, fields] of Object.entries(named)) add(name, shell(fields), null, null);
  for (const phase of ["connecting", "reconnecting", "offline", "error"]) {
    add(`working, ${phase}`, shell(running), null, phase);
    add(`resting, ${phase}`, shell(ended("completed")), null, phase);
    add(`parked, ${phase}`, shell(named["monitoring in the background"]), null, phase);
    add(`approval, ${phase}`, shell(named.approval), null, phase);
  }
  for (const below of ["approval", "user_input"]) {
    for (const fields of [ended("completed"), running, named.input, named.approval, named["needs you"]]) {
      add(`a subagent asks for ${below}`, shell(fields), below, null);
    }
  }
  for (let index = 0; index < 160; index += 1) {
    const below = chance(0.08) ? one("approval", "user_input") : null;
    const phase = chance(0.12) ? one("connecting", "reconnecting", "offline") : null;
    add(`made up ${index}`, random_shell(), below, phase);
  }
  writeFileSync(
    new URL("expected/glance.json", import.meta.url),
    `${JSON.stringify({ now: NOW, cases })}\n`,
  );
  console.log(`${cases.length} cases`);
  await pulls(dir);
  await machines(dir);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
